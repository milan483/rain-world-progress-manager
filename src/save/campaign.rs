use std::collections::BTreeMap;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CampaignItem {
    /// One parsed field occurrence; repeated keys remain separate items.
    Field { key: String, value: String },
    /// A section segment that the current parser does not interpret.
    Opaque(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignSection {
    pub name: String,
    /// Last value per key, retained for the existing inspection interface.
    pub fields: BTreeMap<String, String>,
    /// Complete ordered sequence used by comparisons to retain duplicates and opaque data.
    pub items: Vec<CampaignItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignRecord {
    pub sections: Vec<CampaignSection>,
}

pub fn parse_record(payload_with_checksum: &str) -> CampaignRecord {
    let payload = if crate::save::checksum::has_checksum_prefix(payload_with_checksum) {
        &payload_with_checksum[32..]
    } else {
        payload_with_checksum
    };

    let mut sections = Vec::new();
    for raw_section in payload.split("<progDivA>") {
        if raw_section.is_empty() {
            continue;
        }
        let (header, body, has_body) = match raw_section.split_once("<progDivB>") {
            Some((header, body)) => (header, body, true),
            None => ("", "", false),
        };
        let name = if has_body {
            strip_section_hash(header).trim().to_owned()
        } else {
            String::new()
        };

        let mut fields = BTreeMap::new();
        let mut items = Vec::new();
        if name.is_empty() && has_body {
            items.push(CampaignItem::Opaque(header.to_owned()));
        }

        if !has_body {
            // Preserve malformed sections instead of treating their content as a section name.
            items.push(CampaignItem::Opaque(raw_section.to_owned()));
        } else {
            let separators = if body.contains("<mpdA>") {
                Some(("<mpdA>", "<mpdB>"))
            } else if body.contains("<svA>") {
                Some(("<svA>", "<svB>"))
            } else {
                None
            };

            if let Some((key_start, value_separator)) = separators {
                let mut segments = body.split(key_start);
                let preamble = segments.next().unwrap_or_default();
                if !preamble.trim().is_empty() {
                    items.push(CampaignItem::Opaque(preamble.to_owned()));
                }

                for segment in segments {
                    match segment.split_once(value_separator) {
                        Some((key, value)) if !key.trim().is_empty() => {
                            let key = key.trim().to_owned();
                            let value = value.to_owned();
                            // Keep last-value lookup semantics; `items` retains every occurrence.
                            fields.insert(key.clone(), value.clone());
                            items.push(CampaignItem::Field { key, value });
                        }
                        _ => items.push(CampaignItem::Opaque(segment.to_owned())),
                    }
                }
            } else if !body.is_empty() {
                items.push(CampaignItem::Opaque(body.to_owned()));
            }
        }

        sections.push(CampaignSection {
            name,
            fields,
            items,
        });
    }

    CampaignRecord { sections }
}

fn strip_section_hash(header: &str) -> &str {
    let trimmed = header.trim_start();
    if trimmed.len() >= 32 && trimmed.as_bytes()[..32].iter().all(u8::is_ascii_hexdigit) {
        &trimmed[32..]
    } else {
        trimmed
    }
}

/// Returns stable comparison paths mapped to fingerprints, never raw field or opaque values.
pub fn flattened(record: &CampaignRecord) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for (section_index, section) in record.sections.iter().enumerate() {
        let prefix = format!(
            "section/{section_index}/{}",
            escape_path_segment(&section.name)
        );

        if section.items.is_empty() {
            result.insert(format!("{prefix}/empty"), String::new());
        }

        for (item_index, item) in section.items.iter().enumerate() {
            match item {
                CampaignItem::Field { key, value } => {
                    result.insert(
                        format!(
                            "{prefix}/item/{item_index}/field/{}",
                            escape_path_segment(key)
                        ),
                        fingerprint(value),
                    );
                }
                CampaignItem::Opaque(value) => {
                    result.insert(
                        format!("{prefix}/item/{item_index}/opaque"),
                        fingerprint(value),
                    );
                }
            }
        }
    }
    result
}

fn escape_path_segment(value: &str) -> String {
    let mut escaped = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b' ' => {
                escaped.push(byte as char);
            }
            _ => write!(&mut escaped, "%{byte:02X}").expect("writing to String"),
        }
    }
    escaped
}

fn fingerprint(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_misc_progression_fields_and_save_state_fields() {
        let payload = format!(
            "{}{}",
            "a".repeat(32),
            concat!(
                "<progDivA>0123456789abcdef0123456789abcdefMISCPROG<progDivB>",
                "<mpdA>CURRENTSLUGCAT<mpdB>White",
                "<mpdA>INTEGERSMSC<mpdB>flag-a<mpdB>flag-b",
                "<progDivA>0123456789abcdef0123456789abcdefSAVE STATE<progDivB>",
                "<svA>KARMA<svB>3"
            )
        );
        let record = parse_record(&payload);
        assert_eq!(record.sections.len(), 2);
        assert_eq!(record.sections[0].name, "MISCPROG");
        assert!(record.sections[0].fields.contains_key("INTEGERSMSC"));
        assert_eq!(record.sections[1].name, "SAVE STATE");
        assert!(record.sections[1].fields.contains_key("KARMA"));
    }

    #[test]
    fn preserves_unrecognized_section_names_and_opaque_content() {
        let record = parse_record("<progDivA>MAP_Unknown<progDivB>opaque");
        assert_eq!(record.sections[0].name, "MAP_Unknown");
        assert_eq!(
            record.sections[0].items,
            vec![CampaignItem::Opaque("opaque".to_owned())]
        );
        let flattened = flattened(&record);
        assert!(flattened.contains_key("section/0/MAP_Unknown/item/0/opaque"));
        assert!(!flattened.values().any(|value| value == "opaque"));
    }

    #[test]
    fn preserves_malformed_segments_and_duplicate_fields_in_order() {
        let record = parse_record(
            "<progDivA>KNOWN<progDivB><mpdA>FLAG<mpdB>first<mpdA>FLAG<mpdB>second<mpdA>malformed",
        );
        let section = &record.sections[0];
        assert_eq!(
            section.fields.get("FLAG").map(String::as_str),
            Some("second")
        );
        assert_eq!(
            section.items,
            vec![
                CampaignItem::Field {
                    key: "FLAG".to_owned(),
                    value: "first".to_owned(),
                },
                CampaignItem::Field {
                    key: "FLAG".to_owned(),
                    value: "second".to_owned(),
                },
                CampaignItem::Opaque("malformed".to_owned()),
            ]
        );
    }

    #[test]
    fn flattened_paths_distinguish_repeated_section_names() {
        let record = parse_record("<progDivA>MAP<progDivB>first<progDivA>MAP<progDivB>second");
        let flattened = flattened(&record);
        assert!(flattened.contains_key("section/0/MAP/item/0/opaque"));
        assert!(flattened.contains_key("section/1/MAP/item/0/opaque"));
        assert_eq!(flattened.len(), 2);
        assert!(
            !flattened
                .values()
                .any(|value| value == "first" || value == "second")
        );
    }

    #[test]
    fn preserves_sections_with_missing_names() {
        let record = parse_record("<progDivA><progDivB>unmapped-body");
        assert_eq!(record.sections.len(), 1);
        assert!(flattened(&record).contains_key("section/0//item/0/opaque"));
    }

    #[test]
    fn malformed_sections_without_body_delimiters_do_not_expose_their_content() {
        let record = parse_record("<progDivA>unparsed private payload");
        let flattened = flattened(&record);
        assert!(flattened.contains_key("section/0//item/0/opaque"));
        assert!(!flattened.keys().any(|key| key.contains("private payload")));
        assert!(
            !flattened
                .values()
                .any(|value| value.contains("private payload"))
        );
    }

    #[test]
    fn escapes_untrusted_section_names_in_comparison_paths() {
        let unsafe_name = format!("MAP/UNSAFE{}NAME", '\n');
        let payload = format!("<progDivA>{unsafe_name}<progDivB>opaque");
        let record = parse_record(&payload);
        let flattened = flattened(&record);
        assert!(
            flattened
                .keys()
                .all(|key| !key.chars().any(char::is_control))
        );
        assert!(
            flattened
                .keys()
                .any(|key| key.contains("MAP%2FUNSAFE%0ANAME"))
        );
    }
}
