use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpeditionCore {
    // Last value per key and aggregate block contents are exploratory projections only.
    pub fields: BTreeMap<String, String>,
    pub blocks: BTreeMap<String, Vec<String>>,
    pub unknown: Vec<String>,
    // The ordered raw token sequence is reversible, including empty tokens.
    pub tokens: Vec<String>,
    pub well_formed: bool,
}

impl ExpeditionCore {
    pub fn parse(payload: &str) -> Self {
        let mut fields = BTreeMap::new();
        let mut blocks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut unknown = Vec::new();
        let mut active_block: Option<String> = None;
        let tokens: Vec<String> = payload.split("<expC>").map(str::to_owned).collect();
        let mut well_formed = true;
        for part in &tokens {
            let token = part.trim();
            if token.is_empty() {
                continue;
            }
            if let Some(name) = token
                .strip_prefix("[END ")
                .and_then(|v| v.strip_suffix(']'))
            {
                if active_block.as_deref() != Some(name) {
                    well_formed = false;
                }
                active_block = None;
                continue;
            }
            if let Some(name) = token.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                if active_block.is_some() || name.is_empty() {
                    well_formed = false;
                }
                blocks.entry(name.to_owned()).or_default();
                active_block = Some(name.to_owned());
                continue;
            }
            if let Some(block) = &active_block {
                blocks
                    .entry(block.clone())
                    .or_default()
                    .push(token.to_owned());
            } else if let Some((key, value)) = token.split_once(':') {
                if key.trim().is_empty()
                    || fields
                        .insert(key.trim().to_owned(), value.trim().to_owned())
                        .is_some()
                {
                    well_formed = false;
                }
            } else {
                unknown.push(token.to_owned());
            }
        }
        well_formed &= active_block.is_none();
        Self {
            fields,
            blocks,
            unknown,
            tokens,
            well_formed,
        }
    }

    /// Position-based hints over exact raw tokens. No scalar key can collide with a generated path.
    pub fn flattened(&self) -> BTreeMap<String, String> {
        let mut result = BTreeMap::new();
        let mut in_block = false;
        for (index, token) in self.tokens.iter().enumerate() {
            let trimmed = token.trim();
            let label = if let Some(name) = trimmed
                .strip_prefix("[END ")
                .and_then(|v| v.strip_suffix(']'))
            {
                in_block = false;
                format!("end/{}", crate::output::block(name))
            } else if let Some(name) = trimmed.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                in_block = true;
                format!("start/{}", crate::output::block(name))
            } else if !in_block {
                match trimmed.split_once(':') {
                    Some((name, _)) => format!("field/{}", crate::output::field(name.trim())),
                    None => "opaque".to_owned(),
                }
            } else {
                "opaque".to_owned()
            };
            result.insert(
                format!("token/{index}/{label}"),
                format!("{:x}", Sha256::digest(token.as_bytes())),
            );
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scalars_blocks_and_unknown_fields() {
        let payload = concat!(
            "SLOT:1<expC>LEVEL:4<expC>POINTS:120<expC>",
            "FUTURE_FIELD:kept<expC>",
            "[UNLOCKS]<expC>unl-glow<expC>unl-karma<expC>[END UNLOCKS]<expC>",
            "[QUESTS]<expC>qst1<expC>[END QUESTS]"
        );
        let parsed = ExpeditionCore::parse(payload);
        assert_eq!(parsed.fields.get("LEVEL").map(String::as_str), Some("4"));
        assert_eq!(
            parsed.blocks.get("UNLOCKS").unwrap(),
            &vec!["unl-glow".to_owned(), "unl-karma".to_owned()]
        );
        assert_eq!(
            parsed.fields.get("FUTURE_FIELD").map(String::as_str),
            Some("kept")
        );
        assert_eq!(parsed.tokens.join("<expC>"), payload);
        assert!(parsed.flattened().contains_key("token/5/opaque"));
        assert!(parsed.well_formed);
    }

    #[test]
    fn accepts_empty_blocks() {
        let parsed = ExpeditionCore::parse("[MISSIONS]<expC>[END MISSIONS]");
        assert_eq!(parsed.blocks.get("MISSIONS"), Some(&Vec::new()));
        assert_eq!(parsed.flattened().len(), 2);
        assert!(parsed.well_formed);
    }

    #[test]
    fn retains_duplicates_empty_tokens_and_malformed_markers() {
        let payload = "POINTS:1<expC>POINTS:2<expC><expC>[A]<expC>[END B]";
        let parsed = ExpeditionCore::parse(payload);
        assert!(!parsed.well_formed);
        assert_eq!(parsed.tokens.join("<expC>"), payload);
        assert_eq!(parsed.flattened().len(), 5);
    }
}
