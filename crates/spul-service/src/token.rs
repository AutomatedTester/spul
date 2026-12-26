//! The tokens that admit service probes (`SPUL_PROBE_TOKEN`): an
//! HMAC-SHA256, under a key the daemon makes when it starts, of the session,
//! the service and which of its commands was started, so a token admits only
//! the probes of what it was made for, and says which that is.

use sha2::{Digest, Sha256};

use crate::plan::Member;

const BLOCK: usize = 64;

/// The daemon's key for probe tokens.
#[derive(Clone)]
pub struct TokenKey([u8; 32]);

impl std::fmt::Debug for TokenKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenKey(..)")
    }
}

impl TokenKey {
    /// A new random key.
    pub fn generate() -> Self {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).expect("the operating system's random numbers");
        TokenKey(key)
    }

    /// A key from known bytes, for tests.
    pub fn from_bytes(key: [u8; 32]) -> Self {
        TokenKey(key)
    }

    /// The token for `member`'s probe in `session`, as lower-case hex.
    pub fn sign(&self, session: &str, member: &Member) -> String {
        hex(&self.mac(session, member))
    }

    /// Whether `token` is the one this key signs for `session` and
    /// `member`, compared in constant time.
    pub fn verify(&self, token: &str, session: &str, member: &Member) -> bool {
        let expected = self.sign(session, member);
        expected.len() == token.len()
            && expected
                .bytes()
                .zip(token.bytes())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    }

    fn mac(&self, session: &str, member: &Member) -> [u8; 32] {
        let Member { service, worker } = member;
        let message = match worker {
            None => format!("spul.probe.v1\n{session}\n{service}"),
            Some(worker) => format!("spul.probe.worker.v1\n{worker}\n{session}\n{service}"),
        };
        hmac(&self.0, message.as_bytes())
    }
}

/// HMAC-SHA256 (RFC 2104) with a key of 32 bytes or fewer, zero-padded.
fn hmac(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; BLOCK];
    block[..32].copy_from_slice(key);
    let pad = |byte: u8| block.map(|k| k ^ byte);
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231_test_case_2() {
        // Key "Jefe": a key shorter than the block is zero-padded, as here.
        let mut key = [0u8; 32];
        key[..4].copy_from_slice(b"Jefe");
        assert_eq!(
            hex(&hmac(&key, b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
