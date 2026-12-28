#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Regenerates the certificates tests/chain.rs verifies. Everything here is
# made up for the test: no key is kept, only the DER files are committed.
set -euo pipefail
cd "$(dirname "$0")"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
key() { openssl ecparam -name prime256v1 -genkey -noout -out "$T/$1.key"; }
# issue <name> <subject CN> <issuer name> <extension lines>
issue() {
  key "$1"
  printf '%b' "$4" > "$T/$1.ext"
  openssl req -new -key "$T/$1.key" -subj "/CN=$2" -out "$T/$1.csr"
  openssl x509 -req -in "$T/$1.csr" -CA "$T/$3.pem" -CAkey "$T/$3.key" \
    -set_serial "0x$(openssl rand -hex 8)" -sha256 -days 36500 \
    -extfile "$T/$1.ext" -out "$T/$1.pem" 2> /dev/null
  openssl x509 -in "$T/$1.pem" -outform DER -out "$1.der"
}
CA='basicConstraints=critical,CA:TRUE'
KU='keyUsage=critical,keyCertSign,cRLSign'
key root
openssl req -x509 -new -key "$T/root.key" -subj "/CN=Test Root" -days 36500 -sha256 \
  -addext "$CA" -addext "$KU" -out "$T/root.pem"
openssl x509 -in "$T/root.pem" -outform DER -out root.der
issue inter "Test Intermediate" root "$CA,pathlen:0\n$KU\n"
issue leaf good.test inter "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:good.test\n"
# What the holder of an ordinary certificate can make: one for another host.
issue forged victim.test leaf "basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:victim.test\n"
# The same through an issuer that says nothing about being a CA.
issue plain plain.test inter "subjectAltName=DNS:plain.test\n"
issue forged_plain victim.test plain "subjectAltName=DNS:victim.test\n"
# A CA below an intermediate whose path length allows none.
issue deep "Too Deep" inter "$CA\n$KU\n"
issue leaf_deep victim.test deep "subjectAltName=DNS:victim.test\n"
# A CA whose key usage does not include signing certificates.
issue nosign "No Cert Sign" root "$CA\nkeyUsage=critical,digitalSignature\n"
issue leaf_nosign victim.test nosign "subjectAltName=DNS:victim.test\n"
# A critical extension no verifier knows.
issue critical good.test inter "subjectAltName=DNS:good.test\n1.2.3.4.5=critical,ASN1:NULL\n"
