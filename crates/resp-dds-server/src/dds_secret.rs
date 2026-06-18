//! AEAD-Secret-Verschluesselung (Feature `dds`) — der Produktions-Ersatz fuer
//! ioBrokers AES-192-**CBC** mit geteiltem Master-Secret. AES-256-**GCM** (AEAD)
//! liefert Vertraulichkeit UND Integritaet (Manipulation faellt auf), pro
//! Verschluesselung frischer Zufalls-Nonce.
//!
//! Format: `$gcm$<nonce-hex>$<ciphertext+tag-hex>`. Die `getEncryptedConfig`-API
//! bleibt unveraendert; nur das Backend wird getauscht (CBC -> GCM). Der Schluessel
//! ist per-Installation/per-Teilnehmer (nicht laenger ein geteiltes Klartext-Secret).

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Key, Nonce};

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}
fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// Verschluesselt `plaintext` mit dem 32-Byte-Schluessel -> `$gcm$<nonce>$<ct>`.
pub fn encrypt(key: &[u8; 32], plaintext: &[u8]) -> String {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng); // 96-bit, frisch je Aufruf
    let ct = cipher.encrypt(&nonce, plaintext).expect("aes-gcm encrypt");
    format!("$gcm${}${}", hex(&nonce), hex(&ct))
}

/// Entschluesselt einen `$gcm$…`-String. `None` bei falschem Schluessel ODER
/// Manipulation (AEAD-Integritaetspruefung) — kein stilles Falschergebnis.
pub fn decrypt(key: &[u8; 32], encoded: &str) -> Option<Vec<u8>> {
    let rest = encoded.strip_prefix("$gcm$")?;
    let (nonce_hex, ct_hex) = rest.split_once('$')?;
    let nonce = unhex(nonce_hex)?;
    let ct = unhex(ct_hex)?;
    if nonce.len() != 12 {
        return None;
    }
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    cipher.decrypt(Nonce::from_slice(&nonce), ct.as_ref()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7u8; 32];

    #[test]
    fn roundtrip() {
        let enc = encrypt(&KEY, b"super-secret-password");
        assert!(enc.starts_with("$gcm$"));
        assert_eq!(decrypt(&KEY, &enc).unwrap(), b"super-secret-password");
    }

    #[test]
    fn fresh_nonce_each_time() {
        // Gleicher Klartext -> unterschiedliche Chiffrate (Zufalls-Nonce).
        assert_ne!(encrypt(&KEY, b"x"), encrypt(&KEY, b"x"));
    }

    #[test]
    fn wrong_key_fails() {
        let enc = encrypt(&KEY, b"geheim");
        assert!(decrypt(&[9u8; 32], &enc).is_none());
    }

    #[test]
    fn tamper_detected() {
        let enc = encrypt(&KEY, b"geheim");
        // letztes Hex-Zeichen kippen -> AEAD-Tag schlaegt fehl
        let mut chars: Vec<char> = enc.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'a' { 'b' } else { 'a' };
        let tampered: String = chars.into_iter().collect();
        assert!(decrypt(&KEY, &tampered).is_none());
    }
}
