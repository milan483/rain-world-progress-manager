use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignSection {
    pub name: String,
    pub fields: BTreeMap<String, String>,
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
        let (header, body) = raw_section
            .split_once("<progDivB>")
            .unwrap_or((raw_section, ""));
        let name = strip_section_hash(header).trim().to_owned();
        if name.is_empty() {
            continue;
        }

        let (key_start, value_separator) = if body.contains("<mpdA>") {
            ("<mpdA>", "<mpdB>")
        } else if body.contains("<svA>") {
            ("<svA>", "<svB>")
        } else {
            ("", "")
        };

        let mut fields = BTreeMap::new();
        if !key_start.is_empty() {
            for item in body.split(key_start) {
                if let Some((key, value)) = item.split_once(value_separator) {
                    let key = key.trim();
                    if !key.is_empty() {
                        fields.insert(key.to_owned(), value.to_owned());
                    }
                }
            }
        }

        sections.push(CampaignSection { name, fields });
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

pub fn flattened(record: &CampaignRecord) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for section in &record.sections {
        if section.fields.is_empty() {
            result.insert(format!("section/{}", section.name), String::new());
        }
        for (key, value) in &section.fields {
            result.insert(format!("{}/{}", section.name, key), value.clone());
        }
    }
    result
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
    fn preserves_unrecognized_section_names() {
        let payload = "<progDivA>MAP_Unknown<progDivB>opaque";
        let record = parse_record(payload);
        assert_eq!(record.sections[0].name, "MAP_Unknown");
    }
}
