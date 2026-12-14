use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::save::campaign;
use crate::save::container::parse_bytes;
use crate::save::expedition::ExpeditionCore;

#[derive(Debug, Default)]
pub struct Comparison {
    pub identical: bool,
    pub representation_only_changed: bool,
    pub changed_records: Vec<String>,
    pub integrity_prefix_changes: Vec<String>,
    pub uninterpreted_changes: Vec<String>,
    pub container_metadata_changed: bool,
    pub changed_fields: Vec<String>,
    pub added_fields: Vec<String>,
    pub removed_fields: Vec<String>,
}

pub fn compare_paths(before: &Path, after: &Path) -> Result<Comparison> {
    let before_bytes = fs::read(before).context("reading before file")?;
    let after_bytes = fs::read(after).context("reading after file")?;

    if before_bytes == after_bytes {
        return Ok(Comparison {
            identical: true,
            ..Comparison::default()
        });
    }

    let before_container = parse_bytes(&before_bytes).context("parsing before file")?;
    let after_container = parse_bytes(&after_bytes).context("parsing after file")?;

    let before_entries: BTreeMap<_, _> = before_container
        .entries
        .iter()
        .map(|entry| (entry.key.as_str(), entry.payload.as_str()))
        .collect();
    let after_entries: BTreeMap<_, _> = after_container
        .entries
        .iter()
        .map(|entry| (entry.key.as_str(), entry.payload.as_str()))
        .collect();

    let keys: BTreeSet<_> = before_entries
        .keys()
        .chain(after_entries.keys())
        .copied()
        .collect();

    let mut comparison = Comparison {
        container_metadata_changed: before_container.metadata != after_container.metadata,
        ..Comparison::default()
    };
    for (index, key) in keys.into_iter().enumerate() {
        let known = crate::output::record(key);
        let label = if known == "unknown" {
            format!("unknown-record-{index}")
        } else {
            known.to_owned()
        };
        match (before_entries.get(key), after_entries.get(key)) {
            (Some(left), Some(right)) if left == right => {}
            (Some(left), Some(right)) => {
                // Exact decoded payload equality, not a lossy projection, is the authority.
                comparison.changed_records.push(label.clone());
                if matches!(key, "save" | "save__Backup")
                    && crate::save::checksum::has_checksum_prefix(left)
                    && crate::save::checksum::has_checksum_prefix(right)
                    && left[32..] == right[32..]
                {
                    comparison.integrity_prefix_changes.push(label);
                    continue;
                }
                let left_fields = flatten_payload(left);
                let right_fields = flatten_payload(right);
                if left_fields == right_fields {
                    comparison.uninterpreted_changes.push(label);
                } else {
                    append_map_diff(&label, &left_fields, &right_fields, &mut comparison);
                }
            }
            (Some(_), None) => comparison.removed_fields.push(format!("record/{label}")),
            (None, Some(_)) => comparison.added_fields.push(format!("record/{label}")),
            (None, None) => unreachable!("key came from one of the entry maps"),
        }
    }

    comparison.changed_records.sort();
    comparison.changed_fields.sort();
    comparison.added_fields.sort();
    comparison.removed_fields.sort();
    comparison.representation_only_changed = comparison.changed_records.is_empty()
        && comparison.added_fields.is_empty()
        && comparison.removed_fields.is_empty()
        && !comparison.container_metadata_changed;
    Ok(comparison)
}

fn flatten_payload(payload: &str) -> BTreeMap<String, String> {
    if payload.contains("<expC>") {
        return ExpeditionCore::parse(payload).flattened();
    }
    if payload.contains("<progDivA>") {
        return campaign::flattened(&campaign::parse_record(payload));
    }
    BTreeMap::new()
}

fn append_map_diff(
    record: &str,
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    result: &mut Comparison,
) {
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    for key in keys {
        match (before.get(key), after.get(key)) {
            (Some(left), Some(right)) if left == right => {}
            (Some(_), Some(_)) => result.changed_fields.push(format!("{record}/{key}")),
            (Some(_), None) => result.removed_fields.push(format!("{record}/{key}")),
            (None, Some(_)) => result.added_fields.push(format!("{record}/{key}")),
            (None, None) => unreachable!("key came from one of the maps"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(payload: &str) -> Vec<u8> {
        crate::save::container::test_container(&[("core", payload)])
    }

    #[test]
    fn reports_changed_expedition_fields_without_values() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        fs::write(&before, wrap("LEVEL:1<expC>POINTS:0")).unwrap();
        fs::write(&after, wrap("LEVEL:2<expC>POINTS:0")).unwrap();

        let diff = compare_paths(&before, &after).unwrap();
        assert_eq!(diff.changed_fields, vec!["core/token/0/field/LEVEL"]);
        assert!(diff.added_fields.is_empty());
        assert!(diff.removed_fields.is_empty());
    }

    #[test]
    fn reports_container_only_changes_without_inventing_field_differences() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        let bytes = wrap("LEVEL:1<expC>POINTS:0");
        let mut formatted = bytes.clone();
        formatted.splice(0..0, b"\n  ".iter().copied());
        fs::write(&before, bytes).unwrap();
        fs::write(&after, formatted).unwrap();

        let diff = compare_paths(&before, &after).unwrap();
        assert!(diff.representation_only_changed);
        assert!(diff.changed_fields.is_empty());
    }

    #[test]
    fn identifies_byte_identical_files() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        let bytes = wrap("LEVEL:1");
        fs::write(&before, &bytes).unwrap();
        fs::write(&after, &bytes).unwrap();
        assert!(compare_paths(&before, &after).unwrap().identical);
    }

    #[test]
    fn reports_opaque_campaign_section_changes_without_values() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        fs::write(&before, wrap("<progDivA>MAP_Unknown<progDivB>alpha")).unwrap();
        fs::write(&after, wrap("<progDivA>MAP_Unknown<progDivB>beta")).unwrap();

        let diff = compare_paths(&before, &after).unwrap();
        assert_eq!(
            diff.changed_fields,
            vec!["core/section/0/unknown/item/0/opaque"]
        );
        assert!(!diff.representation_only_changed);
        assert_eq!(diff.changed_records, vec!["core"]);
        assert!(!format!("{diff:?}").contains("alpha"));
        assert!(!format!("{diff:?}").contains("beta"));
    }

    #[test]
    fn reports_unparsed_segments_in_recognized_campaign_sections() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        fs::write(
            &before,
            wrap("<progDivA>KNOWN<progDivB><mpdA>FLAG<mpdB>one<mpdA>opaque-a"),
        )
        .unwrap();
        fs::write(
            &after,
            wrap("<progDivA>KNOWN<progDivB><mpdA>FLAG<mpdB>one<mpdA>opaque-b"),
        )
        .unwrap();

        let diff = compare_paths(&before, &after).unwrap();
        assert_eq!(
            diff.changed_fields,
            vec!["core/section/0/unknown/item/1/opaque"]
        );
        assert!(!diff.representation_only_changed);
        assert_eq!(diff.changed_records, vec!["core"]);
    }

    #[test]
    fn preserves_duplicate_campaign_fields_and_repeated_sections() {
        let payload = concat!(
            "<progDivA>MAP<progDivB>",
            "<mpdA>FLAG<mpdB>first<mpdA>FLAG<mpdB>second",
            "<progDivA>MAP<progDivB>unparsed-section"
        );
        let flattened = campaign::flattened(&campaign::parse_record(payload));

        assert!(flattened.contains_key("section/0/unknown/item/0/field/unknown"));
        assert!(flattened.contains_key("section/0/unknown/item/1/field/unknown"));
        assert!(flattened.contains_key("section/1/unknown/item/0/opaque"));
        assert!(
            !flattened.values().any(|value| {
                value == "first" || value == "second" || value == "unparsed-section"
            })
        );
    }

    #[test]
    fn campaign_xml_formatting_only_changes_remain_representation_only() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        let bytes = wrap("<progDivA>MAP_Unknown<progDivB>same-opaque-data");
        let mut formatted = bytes.clone();
        formatted.splice(0..0, b"\n  ".iter().copied());
        fs::write(&before, bytes).unwrap();
        fs::write(&after, formatted).unwrap();

        let diff = compare_paths(&before, &after).unwrap();
        assert!(diff.representation_only_changed);
        assert!(diff.changed_fields.is_empty());
    }

    #[test]
    fn reports_changes_to_shadowed_duplicate_campaign_fields() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        fs::write(
            &before,
            wrap("<progDivA>KNOWN<progDivB><mpdA>FLAG<mpdB>old-first<mpdA>FLAG<mpdB>current"),
        )
        .unwrap();
        fs::write(
            &after,
            wrap("<progDivA>KNOWN<progDivB><mpdA>FLAG<mpdB>new-first<mpdA>FLAG<mpdB>current"),
        )
        .unwrap();

        let diff = compare_paths(&before, &after).unwrap();
        assert_eq!(
            diff.changed_fields,
            vec!["core/section/0/unknown/item/0/field/unknown"]
        );
        assert!(!format!("{diff:?}").contains("old-first"));
        assert!(!format!("{diff:?}").contains("new-first"));
        assert!(!format!("{diff:?}").contains("current"));
    }

    #[test]
    fn reports_changes_to_known_campaign_fields_without_values() {
        let temp = tempfile::tempdir().unwrap();
        let before = temp.path().join("before");
        let after = temp.path().join("after");
        fs::write(
            &before,
            wrap("<progDivA>MISCPROG<progDivB><mpdA>KARMA<mpdB>one"),
        )
        .unwrap();
        fs::write(
            &after,
            wrap("<progDivA>MISCPROG<progDivB><mpdA>KARMA<mpdB>two"),
        )
        .unwrap();

        let diff = compare_paths(&before, &after).unwrap();
        assert_eq!(
            diff.changed_fields,
            vec!["core/section/0/MISCPROG/item/0/field/KARMA"]
        );
        assert!(!format!("{diff:?}").contains("one"));
        assert!(!format!("{diff:?}").contains("two"));
    }
}
