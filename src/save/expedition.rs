use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpeditionCore {
    pub fields: BTreeMap<String, String>,
    pub blocks: BTreeMap<String, Vec<String>>,
    pub unknown: Vec<String>,
}

impl ExpeditionCore {
    pub fn parse(payload: &str) -> Self {
        let mut fields = BTreeMap::new();
        let mut blocks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut unknown = Vec::new();
        let mut active_block: Option<String> = None;

        for part in payload.split("<expC>") {
            let token = part.trim();
            if token.is_empty() {
                continue;
            }

            if token.starts_with("[END ") && token.ends_with(']') {
                active_block = None;
                continue;
            }
            if token.starts_with('[') && token.ends_with(']') {
                let name = token[1..token.len() - 1].to_owned();
                blocks.entry(name.clone()).or_default();
                active_block = Some(name);
                continue;
            }

            if let Some(block) = &active_block {
                blocks
                    .entry(block.clone())
                    .or_default()
                    .push(token.to_owned());
            } else if let Some((key, value)) = token.split_once(':') {
                fields.insert(key.trim().to_owned(), value.trim().to_owned());
            } else {
                unknown.push(token.to_owned());
            }
        }

        Self {
            fields,
            blocks,
            unknown,
        }
    }

    pub fn flattened(&self) -> BTreeMap<String, String> {
        let mut result = self.fields.clone();
        for (block, items) in &self.blocks {
            for (index, item) in items.iter().enumerate() {
                result.insert(format!("[{block}]/{index}"), item.clone());
            }
        }
        for (index, item) in self.unknown.iter().enumerate() {
            result.insert(format!("[unknown]/{index}"), item.clone());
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
            "[UNLOCKS]<expC>unl-glow<expC>unl-karma<expC>[END UNLOCKS]",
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
        assert!(parsed.flattened().contains_key("[UNLOCKS]/1"));
    }

    #[test]
    fn accepts_empty_blocks() {
        let parsed = ExpeditionCore::parse("[MISSIONS]<expC>[END MISSIONS]");
        assert_eq!(parsed.blocks.get("MISSIONS"), Some(&Vec::new()));
    }
}
