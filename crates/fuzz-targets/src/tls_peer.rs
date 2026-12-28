// SPDX-License-Identifier: GPL-3.0-only
//! The other end of a TLS 1.3 handshake, for `tls_flight`: a server that
//! answers a ClientHello with a real key exchange and then sends whatever
//! records it is told to, encrypted under the right keys. It has no
//! certificate key, so nothing it sends can prove who it is.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::Aes128Gcm;
use embedded_tls::blocking::TlsConnection;
use embedded_tls::{TlsConfig, TlsContext, UnsecureProvider};
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use pd_tls::embedded_io::{self, ErrorKind, Read, Write};
use pd_tls::rng::HmacDrbg;
use pd_tls::{Aes128GcmSha256, READ_RECORD_BYTES, WRITE_RECORD_BYTES};
use sha2::{Digest, Sha256};

pub const HANDSHAKE: u8 = 22;
pub const APPLICATION_DATA: u8 = 23;

/// One record of the server's flight.
pub enum Record {
    /// `bytes` as content type `kind`; in the clear when not `encrypted`.
    Raw {
        encrypted: bool,
        kind: u8,
        bytes: Vec<u8>,
    },
    /// The `Finished` that is right for everything sent so far, after which
    /// the application keys apply.
    Finished,
    /// An encrypted record with nothing in it, not even a content type.
    Empty,
}

type Secret = [u8; 32];

fn mac(key: &[u8], data: &[u8]) -> Secret {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap();
    m.update(data);
    m.finalize().into_bytes().into()
}

/// HKDF-Expand-Label (RFC 8446 §7.1), up to one hash of output.
fn expand(secret: &Secret, label: &str, context: &[u8], len: usize) -> Vec<u8> {
    let mut info = (len as u16).to_be_bytes().to_vec();
    info.push(6 + label.len() as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label.as_bytes());
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    info.push(1);
    mac(secret, &info)[..len].to_vec()
}

fn derive(secret: &Secret, label: &str, transcript: &[u8]) -> Secret {
    expand(secret, label, &Sha256::digest(transcript), 32)
        .try_into()
        .unwrap()
}

/// One direction's record protection.
struct Seal {
    cipher: Aes128Gcm,
    iv: Vec<u8>,
    seq: u64,
}

impl Seal {
    fn new(secret: &Secret) -> Self {
        Self {
            cipher: Aes128Gcm::new_from_slice(&expand(secret, "key", &[], 16)).unwrap(),
            iv: expand(secret, "iv", &[], 12),
            seq: 0,
        }
    }

    fn record(&mut self, inner: &[u8]) -> Vec<u8> {
        let mut nonce = self.iv.clone();
        for (n, s) in nonce[4..].iter_mut().zip(self.seq.to_be_bytes()) {
            *n ^= s;
        }
        self.seq += 1;
        let mut out = header(APPLICATION_DATA, inner.len() + 16);
        let sealed = self.cipher.encrypt(
            nonce.as_slice().into(),
            Payload {
                msg: inner,
                aad: &out,
            },
        );
        out.extend_from_slice(&sealed.unwrap());
        out
    }
}

fn header(kind: u8, len: usize) -> Vec<u8> {
    let mut h = vec![kind, 3, 3];
    h.extend_from_slice(&(len as u16).to_be_bytes());
    h
}

/// A socket with the server behind it. The flight is computed when the
/// ClientHello has been written; the end of it is an error, since a test
/// socket that reads as empty would spin.
pub struct Peer {
    flight: Vec<Record>,
    tx: Vec<u8>,
    rx: Vec<u8>,
    pos: usize,
    answered: bool,
}

impl Peer {
    pub fn new(flight: Vec<Record>) -> Self {
        Self {
            flight,
            tx: Vec::new(),
            rx: Vec::new(),
            pos: 0,
            answered: false,
        }
    }

    /// `client_hello` is the handshake message, without its record header.
    fn answer(&mut self, client_hello: &[u8]) {
        let ours = SecretKey::from_slice(&[0x42; 32]).unwrap();
        let theirs = PublicKey::from_sec1_bytes(client_key_share(client_hello)).unwrap();
        let shared = p256::ecdh::diffie_hellman(ours.to_nonzero_scalar(), theirs.as_affine());

        let point = ours.public_key().to_encoded_point(false);
        let mut hello = vec![3, 3];
        hello.extend_from_slice(&[0x55; 32]); // random
        hello.push(0); // session id
        hello.extend_from_slice(&[0x13, 0x01, 0]); // TLS_AES_128_GCM_SHA256
        let mut ext = vec![0, 43, 0, 2, 3, 4, 0, 51, 0, 69, 0, 23, 0, 65];
        ext.extend_from_slice(point.as_bytes());
        hello.extend_from_slice(&(ext.len() as u16).to_be_bytes());
        hello.extend_from_slice(&ext);
        let mut server_hello = vec![2, 0, 0, hello.len() as u8];
        server_hello.extend_from_slice(&hello);
        self.rx = header(HANDSHAKE, server_hello.len());
        self.rx.extend_from_slice(&server_hello);

        let mut transcript = client_hello.to_vec();
        transcript.extend_from_slice(&server_hello);
        let zero = [0u8; 32];
        let early = mac(&zero, &zero);
        let handshake = mac(&derive(&early, "derived", &[]), shared.raw_secret_bytes());
        let traffic = derive(&handshake, "s hs traffic", &transcript);
        let mut seal = Seal::new(&traffic);

        for record in core::mem::take(&mut self.flight) {
            match record {
                Record::Raw {
                    encrypted,
                    kind,
                    mut bytes,
                } => {
                    if kind == HANDSHAKE {
                        transcript.extend_from_slice(&bytes);
                    }
                    if encrypted {
                        bytes.push(kind);
                        self.rx.extend_from_slice(&seal.record(&bytes));
                    } else {
                        self.rx.extend_from_slice(&header(kind, bytes.len()));
                        self.rx.extend_from_slice(&bytes);
                    }
                }
                Record::Empty => self.rx.extend_from_slice(&seal.record(&[])),
                Record::Finished => {
                    let key = expand(&traffic, "finished", &[], 32);
                    let mut finished = vec![20, 0, 0, 32];
                    finished.extend_from_slice(&mac(&key, &Sha256::digest(&transcript)));
                    transcript.extend_from_slice(&finished);
                    finished.push(HANDSHAKE);
                    self.rx.extend_from_slice(&seal.record(&finished));
                    let master = mac(&derive(&handshake, "derived", &[]), &zero);
                    seal = Seal::new(&derive(&master, "s ap traffic", &transcript));
                }
            }
        }
    }
}

/// The P-256 point in a ClientHello's key_share extension.
fn client_key_share(hello: &[u8]) -> &[u8] {
    let u16_at = |at: usize| u16::from_be_bytes([hello[at], hello[at + 1]]) as usize;
    let mut at = 4 + 2 + 32;
    at += 1 + hello[at] as usize; // session id
    at += 2 + u16_at(at); // cipher suites
    at += 1 + hello[at] as usize; // compression
    at += 2;
    while at < hello.len() {
        let (kind, len) = (u16_at(at), u16_at(at + 2));
        if kind == 51 {
            // list length, group, key length, key
            return &hello[at + 10..at + 4 + len];
        }
        at += 4 + len;
    }
    panic!("a ClientHello with no key share");
}

impl embedded_io::ErrorType for Peer {
    type Error = ErrorKind;
}

impl Read for Peer {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        let n = buf.len().min(self.rx.len() - self.pos);
        if n == 0 {
            return Err(ErrorKind::ConnectionReset);
        }
        buf[..n].copy_from_slice(&self.rx[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Write for Peer {
    fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        if !self.answered {
            self.tx.extend_from_slice(buf);
            if self.tx.len() >= 5 {
                let end = 5 + u16::from_be_bytes([self.tx[3], self.tx[4]]) as usize;
                if self.tx.len() >= end {
                    self.answered = true;
                    let hello = self.tx[5..end].to_vec();
                    self.answer(&hello);
                }
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// Run the flight against a client that checks no certificate and read to the
/// end of it: `None` when the handshake failed, else the application data.
pub fn read_unverified(flight: Vec<Record>) -> Option<Vec<u8>> {
    let mut read_buf = vec![0; READ_RECORD_BYTES];
    let mut write_buf = vec![0; WRITE_RECORD_BYTES];
    let mut conn: TlsConnection<'_, _, Aes128GcmSha256> =
        TlsConnection::new(Peer::new(flight), &mut read_buf, &mut write_buf);
    let config = TlsConfig::new().with_server_name("example.com");
    let provider = UnsecureProvider::new::<Aes128GcmSha256>(HmacDrbg::from_seed([7; 32]));
    conn.open(TlsContext::new(&config, provider)).ok()?;
    let mut data = Vec::new();
    let mut buf = [0u8; 256];
    // Each read consumes a record or fails, and the flight is finite.
    while let Ok(n) = conn.read(&mut buf) {
        data.extend_from_slice(&buf[..n]);
    }
    Some(data)
}
