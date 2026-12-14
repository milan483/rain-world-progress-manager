use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
use md5::{Digest, Md5};

const SALT_START: usize = 64;
const SALT_END: usize = 161;
const MIN_FULL_SALT_LEN: usize = SALT_END;

pub fn extract_checksum_salt(assembly: &[u8]) -> Result<String> {
    let mut candidates = BTreeSet::new();

    for parity in 0..2 {
        let mut offset = parity;
        while offset + 1 < assembly.len() {
            if assembly[offset + 1] == 0 && is_base64_byte(assembly[offset]) {
                let start = offset;
                let mut value = Vec::new();
                while offset + 1 < assembly.len()
                    && assembly[offset + 1] == 0
                    && is_base64_byte(assembly[offset])
                {
                    value.push(assembly[offset]);
                    offset += 2;
                }
                if value.len() >= MIN_FULL_SALT_LEN {
                    if let Ok(candidate) = String::from_utf8(value) {
                        candidates.insert(candidate);
                    }
                }
                if offset == start {
                    offset += 2;
                }
            } else {
                offset += 2;
            }
        }
    }

    if candidates.len() != 1 {
        bail!(
            "expected one long Base64-like UTF-16LE salt string in Assembly-CSharp.dll; found {} candidates",
            candidates.len()
        );
    }

    let full_salt = candidates
        .into_iter()
        .next()
        .expect("one candidate checked");
    let salt = full_salt
        .get(SALT_START..SALT_END)
        .context("embedded salt is too short or not ASCII")?;
    if salt.len() != SALT_END - SALT_START {
        bail!("embedded checksum salt has an unexpected length");
    }
    Ok(salt.to_owned())
}

fn is_base64_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
}

pub fn has_checksum_prefix(payload: &str) -> bool {
    payload
        .as_bytes()
        .get(..32)
        .is_some_and(|prefix| prefix.iter().all(u8::is_ascii_hexdigit))
}

pub fn calculate_checksum(payload: &str, salt: &str) -> String {
    let mut digest = Md5::new();
    digest.update(payload.as_bytes());
    digest.update(salt.as_bytes());
    let bytes = digest.finalize();
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn verify_payload(payload_with_checksum: &str, salt: &str) -> Result<bool> {
    if !has_checksum_prefix(payload_with_checksum) {
        bail!("payload has no 32-character hexadecimal checksum prefix");
    }
    let (expected, payload) = payload_with_checksum.split_at(32);
    Ok(expected.eq_ignore_ascii_case(&calculate_checksum(payload, salt)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16le(value: &str) -> Vec<u8> {
        value.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn extracts_checksum_salt_from_unique_long_utf16le_string() {
        let full = "A".repeat(200);
        let mut assembly = b"synthetic assembly".to_vec();
        assembly.extend(utf16le(&full));
        assembly.extend_from_slice(b"tail");
        assert_eq!(extract_checksum_salt(&assembly).unwrap(), "A".repeat(97));
    }

    #[test]
    fn refuses_ambiguous_embedded_salts() {
        let mut assembly = utf16le(&"A".repeat(200));
        assembly.extend_from_slice(&[b'!', 0]);
        assembly.extend(utf16le(&"B".repeat(210)));
        assert!(extract_checksum_salt(&assembly).is_err());
    }

    #[test]
    fn verifies_salted_md5_and_rejects_tampering() {
        let salt = "test-salt";
        let payload = "<progDivA>synthetic</progDivA>";
        let full = format!("{}{}", calculate_checksum(payload, salt), payload);
        assert!(verify_payload(&full, salt).unwrap());
        assert!(!verify_payload(&(full + "x"), salt).unwrap());
    }

    #[test]
    fn detects_only_hexadecimal_prefixes() {
        assert!(has_checksum_prefix(&format!("{}body", "a".repeat(32))));
        assert!(!has_checksum_prefix(&format!("{}body", "g".repeat(32))));
    }
}
