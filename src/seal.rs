//! Secrets: sealed tokens, passwords, fingerprints, randomness.
//!
//! One idea does double duty. A *sealed token* is a few claims, an expiry, and
//! a MAC over both made with the server's secret:
//!
//! ```text
//! claim.claim.expires.mac
//! ```
//!
//! A session cookie is a sealed token naming a user. A signing link is a sealed
//! token naming a document. Neither needs a table: holding a valid token *is*
//! the permission, and the server can check it without remembering it.

use std::num::NonZeroU32;
use std::time::{SystemTime, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};
use ring::{digest, hmac, pbkdf2};

pub struct Seal(hmac::Key);

impl Seal {
    pub fn new(secret: &[u8]) -> Seal {
        Seal(hmac::Key::new(hmac::HMAC_SHA256, secret))
    }

    /// Seal claims for a purpose, valid for `ttl` seconds. Claims must not contain a dot.
    pub fn seal(&self, purpose: &str, claims: &[&str], ttl: u64) -> String {
        let body = format!("{}.{}", claims.join("."), now() + ttl);
        format!("{body}.{}", self.mac(purpose, &body))
    }

    /// The claims of a token, if it was sealed by us, for this purpose, and has not expired.
    pub fn open(&self, purpose: &str, token: &str) -> Option<Vec<String>> {
        let (body, mac) = token.rsplit_once('.')?;
        if !same(mac.as_bytes(), self.mac(purpose, body).as_bytes()) {
            return None;
        }
        let (claims, expires) = body.rsplit_once('.')?;
        (expires.parse::<u64>().ok()? > now()).then(|| claims.split('.').map(str::to_owned).collect())
    }

    /// The purpose is part of what is signed, so a link can never pass as a session.
    fn mac(&self, purpose: &str, body: &str) -> String {
        let tag = hmac::sign(&self.0, format!("{purpose}\n{body}").as_bytes());
        hex(&tag.as_ref()[..16])
    }
}

/// Compare without revealing, through timing, where two strings first differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn random(bytes: usize) -> Vec<u8> {
    let mut out = vec![0; bytes];
    SystemRandom::new().fill(&mut out).expect("the system should provide randomness");
    out
}

/// A random identifier, safe to put in a URL.
pub fn id(bytes: usize) -> String {
    hex(&random(bytes))
}

pub fn sha256(data: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, data).as_ref())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

/// A fresh salt and the password stretched with it.
pub fn hash_password(password: &str) -> (Vec<u8>, Vec<u8>) {
    let (salt, mut hash) = (random(16), vec![0; 32]);
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, ROUNDS, &salt, password.as_bytes(), &mut hash);
    (salt, hash)
}

pub fn check_password(password: &str, salt: &[u8], hash: &[u8]) -> bool {
    pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, ROUNDS, salt, password.as_bytes(), hash).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_opens_only_for_its_own_seal_and_purpose() {
        let seal = Seal::new(b"secret");
        let token = seal.seal("link", &["doc", "nonce"], 60);
        assert_eq!(seal.open("link", &token).unwrap(), ["doc", "nonce"]);
        assert!(seal.open("session", &token).is_none());
        assert!(Seal::new(b"other").open("link", &token).is_none());
    }

    #[test]
    fn a_token_cannot_be_altered_or_outlive_its_expiry() {
        let seal = Seal::new(b"secret");
        let token = seal.seal("link", &["doc"], 60);
        assert!(seal.open("link", &token.replacen("doc", "dog", 1)).is_none());
        assert!(seal.open("link", &seal.seal("link", &["doc"], 0)).is_none());
        assert!(seal.open("link", "").is_none());
        assert!(seal.open("link", "doc.99999999999").is_none());
    }

    #[test]
    fn passwords_verify() {
        let (salt, hash) = hash_password("correct horse");
        assert!(check_password("correct horse", &salt, &hash));
        assert!(!check_password("battery staple", &salt, &hash));
    }
}
