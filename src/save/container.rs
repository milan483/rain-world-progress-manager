use std::collections::HashSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use roxmltree::{Document, Node};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveContainer {
    pub entries: Vec<Entry>,
}

impl SaveContainer {
    #[cfg(test)]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.payload.as_str())
    }
}

pub fn parse_path(path: &Path) -> Result<SaveContainer> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    parse_bytes(&bytes).with_context(|| format!("parsing {}", path.display()))
}

pub fn parse_bytes(bytes: &[u8]) -> Result<SaveContainer> {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |index| index + 1);
    let text = std::str::from_utf8(&bytes[..end]).context("save container is not UTF-8")?;
    let document = Document::parse(text).context("invalid save XML")?;
    let root = document.root_element();

    let keys_node = root
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "Keys")
        .context("save XML has no Keys collection")?;
    let values_node = root
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "Values")
        .context("save XML has no Values collection")?;

    let keys = child_texts(keys_node);
    let values = child_texts(values_node);
    if keys.len() != values.len() {
        bail!(
            "Hashtable key/value count mismatch: {} keys, {} values",
            keys.len(),
            values.len()
        );
    }

    let mut seen = HashSet::with_capacity(keys.len());
    let mut entries = Vec::with_capacity(keys.len());
    for (key, payload) in keys.into_iter().zip(values) {
        if !seen.insert(key.clone()) {
            bail!("duplicate Hashtable key: {key}");
        }
        entries.push(Entry { key, payload });
    }

    Ok(SaveContainer { entries })
}

fn child_texts(parent: Node<'_, '_>) -> Vec<String> {
    parent
        .children()
        .filter(Node::is_element)
        .map(|node| node.text().unwrap_or_default().to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Hashtable xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema">
  <Keys><anyType xsi:type="xsd:string">save</anyType><anyType xsi:type="xsd:string">core</anyType></Keys>
  <Values><anyType xsi:type="xsd:string">payload-one</anyType><anyType xsi:type="xsd:string">payload-two</anyType></Values>
</Hashtable>"#;

    #[test]
    fn parses_parallel_hashtable_collections() {
        let parsed = parse_bytes(XML.as_bytes()).unwrap();
        assert_eq!(parsed.get("save"), Some("payload-one"));
        assert_eq!(parsed.get("core"), Some("payload-two"));
    }

    #[test]
    fn ignores_only_trailing_nul_padding() {
        let mut bytes = XML.as_bytes().to_vec();
        bytes.extend_from_slice(&[0, 0, 0]);
        let parsed = parse_bytes(&bytes).unwrap();
        assert_eq!(parsed.entries.len(), 2);
    }

    #[test]
    fn rejects_mismatched_key_and_value_counts() {
        let xml = XML.replace("<anyType xsi:type=\"xsd:string\">payload-two</anyType>", "");
        assert!(parse_bytes(xml.as_bytes()).is_err());
    }

    #[test]
    fn rejects_duplicate_keys() {
        let xml = XML.replace(">core</anyType>", ">save</anyType>");
        assert!(parse_bytes(xml.as_bytes()).is_err());
    }
}
