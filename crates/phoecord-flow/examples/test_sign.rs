//! Signs a checksum list the way `minisign` does, with a key that is no secret. For tests and the
//! "Flow" workflow: only a build with the feature `test-key` accepts it.
//!
//! `cargo run -p phoecord-flow --example test_sign -- <SHA256SUMS> <version>` writes `<file>.minisig`.

use base64::Engine as _;
use blake2::Digest as _;
use ed25519_dalek::{Signer as _, SigningKey};

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `minisign.pub` of the key made from `seed`.
pub fn public(seed: u8) -> String {
    let key = SigningKey::from_bytes(&[seed; 32]);
    let bin = [&b"Ed"[..], &[seed; 8], key.verifying_key().as_bytes()].concat();
    format!(
        "untrusted comment: PhoeCord Flow test key, not a secret\n{}\n",
        b64(&bin)
    )
}

/// `minisign -S -m <data> -t <comment>`.
pub fn sign(seed: u8, data: &[u8], comment: &str) -> Vec<u8> {
    let key = SigningKey::from_bytes(&[seed; 32]);
    let sig = key.sign(&blake2::Blake2b512::digest(data)).to_bytes();
    let bin = [&b"ED"[..], &[seed; 8], &sig].concat();
    let global = key
        .sign(&[&sig[..], comment.as_bytes()].concat())
        .to_bytes();
    format!(
        "untrusted comment: test signature\n{}\ntrusted comment: {comment}\n{}\n",
        b64(&bin),
        b64(&global)
    )
    .into_bytes()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match &args[..] {
        [flag] if flag == "--public" => print!("{}", public(7)),
        [file, version] => {
            let data = std::fs::read(file).expect("reading the list");
            let sig = sign(7, &data, &format!("phoecord {version}"));
            std::fs::write(format!("{file}.minisig"), sig).expect("writing the signature");
        }
        _ => panic!("usage: test_sign <SHA256SUMS> <version>"),
    }
}
