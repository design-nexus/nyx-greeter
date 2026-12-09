//! GNOME `[sx-aes-1]` Diffie-Hellman + HKDF-SHA256 + AES-128-CBC secret exchange.
//! Matches `gcr-secret-exchange` and `oo7-server` so `nyx-prompt` can act as
//! `org.gnome.keyring.SystemPrompter` without `pkgs.gcr`.

use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::prelude::*;
use hkdf::Hkdf;
use num_bigint_dig::BigUint;
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::LazyLock;
use zeroize::Zeroizing;

const PROTOCOL: &str = "[sx-aes-1]\n";
const PUBLIC: &str = "public";
const SECRET: &str = "secret";
const IV: &str = "iv";

type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

static DH_GENERATOR: LazyLock<BigUint> = LazyLock::new(|| BigUint::from(2u32));
static DH_PRIME: LazyLock<BigUint> = LazyLock::new(|| {
    BigUint::from_bytes_be(&[
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xC9, 0x0F, 0xDA, 0xA2, 0x21, 0x68,
        0xC2, 0x34, 0xC4, 0xC6, 0x62, 0x8B, 0x80, 0xDC, 0x1C, 0xD1, 0x29, 0x02, 0x4E, 0x08,
        0x8A, 0x67, 0xCC, 0x74, 0x02, 0x0B, 0xBE, 0xA6, 0x3B, 0x13, 0x9B, 0x22, 0x51, 0x4A,
        0x08, 0x79, 0x8E, 0x34, 0x04, 0xDD, 0xEF, 0x95, 0x19, 0xB3, 0xCD, 0x3A, 0x43, 0x1B,
        0x30, 0x2B, 0x0A, 0x6D, 0xF2, 0x5F, 0x14, 0x37, 0x4F, 0xE1, 0x35, 0x6D, 0x6D, 0x51,
        0xC2, 0x45, 0xE4, 0x85, 0xB5, 0x76, 0x62, 0x5E, 0x7E, 0xC6, 0xF4, 0x4C, 0x42, 0xE9,
        0xA6, 0x37, 0xED, 0x6B, 0x0B, 0xFF, 0x5C, 0xB6, 0xF4, 0x06, 0xB7, 0xED, 0xEE, 0x38,
        0x6B, 0xFB, 0x5A, 0x89, 0x9F, 0xA5, 0xAE, 0x9F, 0x24, 0x11, 0x7C, 0x4B, 0x1F, 0xE6,
        0x49, 0x28, 0x66, 0x51, 0xEC, 0xE4, 0x5B, 0x3D, 0xC2, 0x00, 0x7C, 0xB8, 0xA1, 0x63,
        0xBF, 0x05, 0x98, 0xDA, 0x48, 0x36, 0x1C, 0x55, 0xD3, 0x9A, 0x69, 0x16, 0x3F, 0xA8,
        0xFD, 0x24, 0xCF, 0x5F, 0x83, 0x65, 0x5D, 0x23, 0xDC, 0xA3, 0xAD, 0x96, 0x1C, 0x62,
        0xF3, 0x56, 0x20, 0x85, 0x52, 0xBB, 0x9E, 0xD5, 0x29, 0x07, 0x70, 0x96, 0x96, 0x6D,
        0x67, 0x0C, 0x35, 0x4E, 0x4A, 0xBC, 0x98, 0x04, 0xF1, 0x74, 0x6C, 0x08, 0xCA, 0x23,
        0x73, 0x27, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    ])
});

pub struct Exchange {
    private_key: Zeroizing<Vec<u8>>,
    public_key: Vec<u8>,
}

impl Exchange {
    pub fn new() -> Result<Self, String> {
        let mut private_key = Zeroizing::new(vec![0u8; 192]);
        getrandom::getrandom(&mut private_key).map_err(|e| format!("rng failed: {e}"))?;
        let priv_uint = BigUint::from_bytes_be(&private_key);
        let public_key = DH_GENERATOR.modpow(&priv_uint, &DH_PRIME).to_bytes_be();
        Ok(Self { private_key, public_key })
    }

    pub fn encrypt_reply(&self, peer_exchange: &str, secret: &str) -> Result<String, String> {
        let decoded = decode(peer_exchange).ok_or_else(|| "invalid peer SecretExchange payload".to_string())?;
        let peer_pub = decoded.get(PUBLIC).ok_or_else(|| "missing peer public key".to_string())?;
        let aes_key = derive_aes_key(&self.private_key, peer_pub)?;

        let mut iv = [0u8; 16];
        getrandom::getrandom(&mut iv).map_err(|e| format!("rng failed: {e}"))?;

        let enc = Aes128CbcEnc::new_from_slices(&aes_key, &iv)
            .map_err(|e| format!("cipher init failed: {e}"))?;
        let ciphertext = enc.encrypt_padded_vec_mut::<Pkcs7>(secret.as_bytes());

        Ok(encode(&[
            (PUBLIC, self.public_key.as_slice()),
            (SECRET, ciphertext.as_slice()),
            (IV, iv.as_slice()),
        ]))
    }
}

pub fn derive_aes_key(private_key: &[u8], peer_public_key: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    let peer_pub_uint = BigUint::from_bytes_be(peer_public_key);
    let priv_uint = BigUint::from_bytes_be(private_key);
    let common_bytes = peer_pub_uint.modpow(&priv_uint, &DH_PRIME).to_bytes_be();
    if common_bytes.len() > 192 {
        return Err("DH shared secret exceeded prime length".into());
    }
    let mut ikm = Zeroizing::new(vec![0u8; 192]);
    let offset = 192 - common_bytes.len();
    ikm[offset..].copy_from_slice(&common_bytes);

    let mut okm = Zeroizing::new(vec![0u8; 16]);
    let (_, hk) = Hkdf::<Sha256>::extract(None, &ikm);
    hk.expand(&[], &mut okm).map_err(|e| format!("hkdf expand failed: {e}"))?;
    Ok(okm)
}

fn encode(pairs: &[(&str, &[u8])]) -> String {
    let mut out = String::from(PROTOCOL);
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(k);
        out.push('=');
        out.push_str(&BASE64_STANDARD.encode(v));
    }
    out
}

fn decode(exchange: &str) -> Option<HashMap<&str, Vec<u8>>> {
    let (_, rest) = exchange.split_once(PROTOCOL)?;
    let mut map = HashMap::new();
    for line in rest.split('\n') {
        if line.is_empty() {
            break;
        }
        let (k, v) = line.split_once('=')?;
        let bytes = BASE64_STANDARD.decode(v).ok()?;
        if bytes.is_empty() {
            return None;
        }
        map.insert(k, bytes);
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::{BlockDecryptMut, block_padding::Pkcs7};

    type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

    #[test]
    fn roundtrip_exchange() {
        let server_priv = vec![0x42u8; 192];
        let server_pub = DH_GENERATOR.modpow(&BigUint::from_bytes_be(&server_priv), &DH_PRIME).to_bytes_be();
        let server_begin = encode(&[(PUBLIC, server_pub.as_slice())]);

        let client = Exchange::new().unwrap();
        for pw in ["", "nyx", "16-byte-password", "a much longer passphrase with symbols !@#"] {
            let reply = client.encrypt_reply(&server_begin, pw).unwrap();
            let decoded = decode(&reply).unwrap();
            let aes_key = derive_aes_key(&server_priv, decoded.get(PUBLIC).unwrap()).unwrap();
            let ct = decoded.get(SECRET).unwrap();
            assert_eq!(ct.len() % 16, 0);
            let iv = decoded.get(IV).unwrap();
            let pt = Aes128CbcDec::new_from_slices(&aes_key, iv)
                .unwrap()
                .decrypt_padded_vec_mut::<Pkcs7>(ct)
                .unwrap();
            assert_eq!(String::from_utf8(pt).unwrap(), pw);
        }
    }
}
