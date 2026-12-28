// SPDX-License-Identifier: GPL-3.0-only
//! Which certificates may stand where in a chain. The fixtures are made by
//! `fixtures/chain/make.sh`; every signature in them is valid, so what these
//! tests see refused is refused for its place in the chain alone.

use pd_tls::anchors::Anchor;
use pd_tls::der_lite::cert_names;
use pd_tls::{
    Aes128GcmSha256, CertificateEntryRef, CertificateRef, Failure, PdVerifier, TlsCipherSuite,
    TlsClock, TlsVerifier,
};

macro_rules! der {
    ($name:literal) => {
        include_bytes!(concat!("fixtures/chain/", $name, ".der"))
    };
}

const ROOT: &[u8] = der!("root");
const INTER: &[u8] = der!("inter");
const LEAF: &[u8] = der!("leaf");

/// 2030-01-01, inside every fixture's hundred years.
struct Clock;
impl TlsClock for Clock {
    fn now() -> Option<u64> {
        Some(1_893_456_000)
    }
}

fn anchors() -> &'static [Anchor] {
    let subject = &ROOT[cert_names(ROOT).unwrap().subject];
    Box::leak(Box::new([Anchor {
        name: "test_root",
        subject,
        der: ROOT,
    }]))
}

/// Verify `chain`, leaf first, for `host`.
fn verify(host: &str, chain: &[&[u8]]) -> Result<(), Failure> {
    let mut cert = CertificateRef::with_context(&[]);
    for der in chain {
        cert.add(CertificateEntryRef::X509(der)).unwrap();
    }
    let mut v = Box::new(PdVerifier::<Clock>::new(anchors()));
    v.set_hostname_verification(host).unwrap();
    let transcript = <Aes128GcmSha256 as TlsCipherSuite>::Hash::default();
    v.verify_certificate(&transcript, cert)
        .map_err(|_| v.failure())
}

#[test]
fn a_leaf_under_an_intermediate_verifies() {
    assert_eq!(verify("good.test", &[LEAF, INTER]), Ok(()));
    assert_eq!(verify("other.test", &[LEAF, INTER]), Err(Failure::Rejected));
}

/// The holder of a real certificate for `good.test` signs one for
/// `victim.test` with it. Accepted until 2026-12-27.
#[test]
fn a_leaf_cannot_issue_a_certificate() {
    assert_eq!(
        verify("victim.test", &[der!("forged"), LEAF, INTER]),
        Err(Failure::Rejected)
    );
    assert_eq!(
        verify("victim.test", &[der!("forged_plain"), der!("plain"), INTER]),
        Err(Failure::Rejected)
    );
}

#[test]
fn a_path_length_is_kept() {
    assert_eq!(
        verify("victim.test", &[der!("leaf_deep"), der!("deep"), INTER]),
        Err(Failure::Rejected)
    );
}

#[test]
fn a_ca_that_may_not_sign_certificates_does_not() {
    assert_eq!(
        verify("victim.test", &[der!("leaf_nosign"), der!("nosign")]),
        Err(Failure::Rejected)
    );
}

#[test]
fn an_unknown_critical_extension_is_refused() {
    assert_eq!(
        verify("good.test", &[der!("critical"), INTER]),
        Err(Failure::Rejected)
    );
}
