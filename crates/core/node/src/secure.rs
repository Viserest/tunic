//! Sealing of payloads between nodes.
//!
//! Every packet body is `mode u8 | bytes`:
//!
//! * `1` sealed with the session key of the two identities (X25519 between the local secret key and
//!   the peer's public key, HKDF-SHA256, ChaCha20-Poly1305; both identity ids are authenticated).
//!   Only the holder of a secret key can produce a packet that opens with *its* public key, so a
//!   sealed packet proves who sent it. The first sealed packet of an id pins its key; a later packet
//!   that claims the id with another key is refused.
//! * `2` the first contact ([`Payload::Hello`]) sealed with a key derived from the mesh token
//!   (`node.token`): nodes without the token cannot even say hello.
//! * `0` the first contact in the clear, only when no token is set and only for `Hello`: the
//!   sender does not know the other node's key yet.
//!
//! This is the TLS-style scheme of libnoders (no forward secrecy, unaudited primitives); see its
//! documentation. It replaces the old "plain TCP with an optional shared secret".

use std::collections::HashMap;
use std::sync::Mutex;

use libnoders::NodeError;
use libnoders::crypto::{aead_open, aead_seal, hkdf, random_bytes, sha256, x25519};
use utils::lock;

use crate::{Identity, NodeId, Payload};

pub struct Secure {
    session_keys: Mutex<HashMap<([u8; 32], [u8; 32]), [u8; 32]>>,
    pinned: Mutex<HashMap<NodeId, [u8; 32]>>,
    psk: Option<[u8; 32]>,
}

impl Secure {
    pub fn new(token: Option<&str>) -> Secure {
        Secure {
            session_keys: Mutex::new(HashMap::new()),
            pinned: Mutex::new(HashMap::new()),
            psk: token.map(|t| {
                let mut input = b"tunic-node-token-v1".to_vec();
                input.extend_from_slice(t.as_bytes());
                sha256(&input)
            }),
        }
    }

    pub fn has_token(&self) -> bool {
        self.psk.is_some()
    }

    fn session_key(&self, me_secret: &[u8; 32], me_pub: [u8; 32], peer_pub: [u8; 32]) -> Option<[u8; 32]> {
        let mut cache = lock(&self.session_keys);
        if let Some(k) = cache.get(&(me_pub, peer_pub)) {
            return Some(*k);
        }
        let dh = x25519(me_secret, &peer_pub);
        if dh == [0u8; 32] {
            return None;
        }
        let (lo, hi) = if me_pub <= peer_pub {
            (me_pub, peer_pub)
        } else {
            (peer_pub, me_pub)
        };
        let mut info = lo.to_vec();
        info.extend_from_slice(&hi);
        let mut key = [0u8; 32];
        key.copy_from_slice(&hkdf(b"tunic-node-v1", &dh, &info, 32));
        cache.insert((me_pub, peer_pub), key);
        Some(key)
    }

    /// The key a peer must have; `None` if the id was never pinned.
    pub fn pinned(&self, id: &NodeId) -> Option<[u8; 32]> {
        lock(&self.pinned).get(id).copied()
    }

    /// Is `public` acceptable for `id` (not pinned, or pinned to the same key)?
    pub fn key_ok(&self, id: &NodeId, public: &[u8; 32]) -> bool {
        self.pinned(id).map(|p| p == *public).unwrap_or(true)
    }

    fn pin(&self, id: &NodeId, public: [u8; 32]) {
        lock(&self.pinned).entry(*id).or_insert(public);
    }

    fn aad(from: &Identity, to: &Identity) -> Vec<u8> {
        let mut a = from.id.0.to_vec();
        a.extend_from_slice(&to.id.0);
        a
    }

    pub fn encrypt(&self, from: &Identity, to: &Identity, payload: Payload) -> Result<Vec<u8>, NodeError> {
        let plain = payload.encode();
        let nonce = || -> Result<[u8; 12], NodeError> {
            random_bytes(12)?.try_into().map_err(|_| NodeError::Crypto)
        };
        if payload.is_handshake() {
            if let Some(psk) = &self.psk {
                let n = nonce()?;
                let mut out = vec![2u8];
                out.extend_from_slice(&n);
                out.extend(aead_seal(psk, &n, b"hello", &plain));
                return Ok(out);
            }
            if to.is_wildcard() {
                let mut out = vec![0u8];
                out.extend(plain);
                return Ok(out);
            }
        }
        if to.is_wildcard() {
            return Err(NodeError::NoSession);
        }
        let secret = from.secret().ok_or(NodeError::NoSession)?;
        let key = self
            .session_key(&secret, from.public, to.public)
            .ok_or(NodeError::EncryptionTls)?;
        let n = nonce()?;
        let mut out = vec![1u8];
        out.extend_from_slice(&n);
        out.extend(aead_seal(&key, &n, &Self::aad(from, to), &plain));
        Ok(out)
    }

    pub fn decrypt(&self, from: &Identity, to: &Identity, bytes: Vec<u8>) -> Result<Payload, NodeError> {
        let (mode, rest) = bytes.split_first().ok_or(NodeError::DecryptionTls)?;
        let payload = match mode {
            0 => {
                if self.psk.is_some() {
                    return Err(NodeError::DecryptionTls);
                }
                Payload::decode(rest).map_err(|_| NodeError::Decryption)?
            }
            2 => {
                let psk = self.psk.as_ref().ok_or(NodeError::DecryptionTls)?;
                if rest.len() < 12 {
                    return Err(NodeError::DecryptionTls);
                }
                let (n, sealed) = rest.split_at(12);
                let plain = aead_open(psk, &n.try_into().unwrap(), b"hello", sealed)
                    .ok_or(NodeError::DecryptionTls)?;
                Payload::decode(&plain).map_err(|_| NodeError::Decryption)?
            }
            1 => {
                if rest.len() < 12 {
                    return Err(NodeError::DecryptionTls);
                }
                if !self.key_ok(&from.id, &from.public) {
                    return Err(NodeError::NoSession);
                }
                let secret = to.secret().ok_or(NodeError::NoSession)?;
                let key = self
                    .session_key(&secret, to.public, from.public)
                    .ok_or(NodeError::DecryptionTls)?;
                let (n, sealed) = rest.split_at(12);
                let plain = aead_open(&key, &n.try_into().unwrap(), &Self::aad(from, to), sealed)
                    .ok_or(NodeError::DecryptionTls)?;
                self.pin(&from.id, from.public);
                Payload::decode(&plain).map_err(|_| NodeError::Decryption)?
            }
            _ => return Err(NodeError::DecryptionTls),
        };
        if *mode != 1 && !payload.is_handshake() {
            return Err(NodeError::DecryptionTls);
        }
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Identity, Identity, Identity, Identity) {
        let (a_sk, _) = libnoders::crypto::x25519_keypair().unwrap();
        let (b_sk, _) = libnoders::crypto::x25519_keypair().unwrap();
        let a = Identity::local(NodeId::random(), "a", None, a_sk);
        let b = Identity::local(NodeId::random(), "b", None, b_sk);
        (a.clone(), b.clone(), a.public_part(), b.public_part())
    }

    #[test]
    fn sealed_roundtrip_and_pinning() {
        let (a, b, a_pub, b_pub) = pair();
        let sa = Secure::new(None);
        let sb = Secure::new(None);
        let bytes = sa.encrypt(&a, &b_pub, Payload::Ping).unwrap();
        assert!(matches!(sb.decrypt(&a_pub, &b, bytes.clone()).unwrap(), Payload::Ping));
        // another key claiming a's id is refused after the first packet pinned it
        let mut forged = a_pub.clone();
        forged.public = [9; 32];
        assert!(sb.decrypt(&forged, &b, bytes).is_err());
    }

    #[test]
    fn hello_in_the_clear_or_with_token_but_nothing_else() {
        let (a, b, a_pub, b_pub) = pair();
        let wild = Identity::wildcard("127.0.0.1:1");
        let hello = || Payload::Hello(crate::payload::Hello { identity: a.public_part(), capabilities: vec!["x".into()] });
        let open = Secure::new(None);
        let bytes = open.encrypt(&a, &wild, hello()).unwrap();
        assert!(matches!(Secure::new(None).decrypt(&a_pub, &b, bytes).unwrap(), Payload::Hello(_)));
        assert!(open.encrypt(&a, &wild, Payload::Ping).is_err());
        // with a token the same hello opens only for nodes with the token
        let t1 = Secure::new(Some("mesh"));
        let bytes = t1.encrypt(&a, &wild, hello()).unwrap();
        assert!(Secure::new(Some("mesh")).decrypt(&a_pub, &b, bytes.clone()).is_ok());
        assert!(Secure::new(Some("other")).decrypt(&a_pub, &b, bytes.clone()).is_err());
        assert!(Secure::new(None).decrypt(&a_pub, &b, bytes).is_err());
        let _ = b_pub;
    }
}
