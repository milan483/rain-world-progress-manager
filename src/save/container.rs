use std::collections::HashSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use roxmltree::{Document, Node};

const ARRAY: &str = "http://schemas.microsoft.com/2003/10/Serialization/Arrays";
const SERIAL: &str = "http://schemas.microsoft.com/2003/10/Serialization/";
const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
const XSD: &str = "http://www.w3.org/2001/XMLSchema";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveContainer {
    pub entries: Vec<Entry>,
    // Serialization metadata is not interpreted as progression.
    pub metadata: [String; 3],
}

impl SaveContainer {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| entry.payload.as_str())
    }
}

pub fn parse_path(path: &Path) -> Result<SaveContainer> {
    let bytes = fs::read(path).context("reading save container")?;
    parse_bytes(&bytes)
}

pub fn parse_bytes(bytes: &[u8]) -> Result<SaveContainer> {
    let end = bytes
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |index| index + 1);
    let text = std::str::from_utf8(&bytes[..end])
        .map_err(|_| anyhow::anyhow!("save container is not UTF-8"))?;
    // Do not include parser diagnostics that could echo arbitrary input.
    let document = Document::parse(text).map_err(|_| anyhow::anyhow!("invalid save XML"))?;
    let root = document.root_element();
    if !root.has_tag_name((ARRAY, "ArrayOfKeyValueOfanyTypeanyType"))
        || root.attribute((SERIAL, "Type")) != Some("System.Collections.Hashtable")
        || root.attribute((SERIAL, "Assembly")) != Some("0")
    {
        bail!("unsupported Hashtable root or type");
    }
    let mut ids = HashSet::new();
    check_id(root, &mut ids)?;
    check_attributes(
        root,
        &[(SERIAL, "Id"), (SERIAL, "Type"), (SERIAL, "Assembly")],
    )?;
    check_spacing(root)?;
    let mut names = HashSet::new();
    for node in root.children().filter(Node::is_element) {
        let name = node.tag_name().name();
        if !node.tag_name().namespace().unwrap_or("").is_empty()
            || ![
                "LoadFactor",
                "Version",
                "Comparer",
                "HashCodeProvider",
                "HashSize",
                "Keys",
                "Values",
            ]
            .contains(&name)
            || !names.insert(name)
        {
            bail!("unexpected or duplicate Hashtable member");
        }
    }
    if names.len() != 7 {
        bail!("missing Hashtable member");
    }
    let member = |name| {
        root.children()
            .find(|n| n.has_tag_name(name))
            .expect("members checked")
    };
    let load = scalar(member("LoadFactor"), "System.Single", &mut ids)?;
    let version = scalar(member("Version"), "System.Int32", &mut ids)?;
    let size = scalar(member("HashSize"), "System.Int32", &mut ids)?;
    if !load
        .parse::<f32>()
        .is_ok_and(|v| v.is_finite() && v > 0.0 && v <= 1.0)
        || !version.parse::<i32>().is_ok_and(|v| v >= 0)
        || !size.parse::<i32>().is_ok_and(|v| v > 0)
    {
        bail!("invalid Hashtable numeric metadata");
    }
    for name in ["Comparer", "HashCodeProvider"] {
        let node = member(name);
        check_attributes(node, &[(XSI, "nil")])?;
        if node.attribute((XSI, "nil")) != Some("true") || !leaf_text(node)?.is_empty() {
            bail!("unsupported Hashtable comparer");
        }
    }
    let keys = collection(member("Keys"), &mut ids)?;
    let values = collection(member("Values"), &mut ids)?;
    if keys.len() != values.len() || keys.is_empty() {
        bail!("Hashtable must have matching, nonempty key/value collections");
    }
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(keys.len());
    for (key, payload) in keys.into_iter().zip(values) {
        if key.is_empty() || !seen.insert(key.clone()) {
            bail!("empty or duplicate Hashtable key");
        }
        entries.push(Entry { key, payload });
    }
    Ok(SaveContainer {
        entries,
        metadata: [load, version, size],
    })
}

fn check_attributes(node: Node<'_, '_>, allowed: &[(&str, &str)]) -> Result<()> {
    if node
        .attributes()
        .any(|a| !allowed.contains(&(a.namespace().unwrap_or(""), a.name())))
    {
        bail!("unsupported Hashtable attribute");
    }
    Ok(())
}

fn check_id(node: Node<'_, '_>, ids: &mut HashSet<u64>) -> Result<()> {
    let id = node
        .attribute((SERIAL, "Id"))
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .context("missing or invalid serialization ID")?;
    if !ids.insert(id) {
        bail!("duplicate serialization ID");
    }
    Ok(())
}

fn check_spacing(node: Node<'_, '_>) -> Result<()> {
    if node
        .children()
        .any(|n| n.is_text() && !n.text().unwrap_or("").trim().is_empty())
    {
        bail!("unexpected text in Hashtable structure");
    }
    Ok(())
}

fn leaf_text(node: Node<'_, '_>) -> Result<String> {
    if node.children().any(|n| n.is_element() || n.is_pi()) {
        bail!("nested element in Hashtable scalar");
    }
    Ok(node
        .children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect())
}

fn scalar(node: Node<'_, '_>, ty: &str, ids: &mut HashSet<u64>) -> Result<String> {
    check_attributes(
        node,
        &[(SERIAL, "Id"), (SERIAL, "Type"), (SERIAL, "Assembly")],
    )?;
    check_id(node, ids)?;
    if node.attribute((SERIAL, "Type")) != Some(ty)
        || node.attribute((SERIAL, "Assembly")) != Some("0")
    {
        bail!("unsupported Hashtable metadata type");
    }
    leaf_text(node)
}

fn collection(node: Node<'_, '_>, ids: &mut HashSet<u64>) -> Result<Vec<String>> {
    check_attributes(
        node,
        &[
            (SERIAL, "Id"),
            (SERIAL, "Type"),
            (SERIAL, "Assembly"),
            (SERIAL, "Size"),
        ],
    )?;
    check_id(node, ids)?;
    check_spacing(node)?;
    if node.attribute((SERIAL, "Type")) != Some("System.Object[]")
        || node.attribute((SERIAL, "Assembly")) != Some("0")
    {
        bail!("unsupported Hashtable collection type");
    }
    let count = node
        .attribute((SERIAL, "Size"))
        .and_then(|v| v.parse::<usize>().ok())
        .context("missing or invalid collection size")?;
    let mut items = Vec::new();
    for child in node.children().filter(Node::is_element) {
        if !child.has_tag_name((ARRAY, "anyType")) {
            bail!("unsupported Hashtable entry");
        }
        check_attributes(child, &[(SERIAL, "Id"), (XSI, "type")])?;
        check_id(child, ids)?;
        let ty = child
            .attribute((XSI, "type"))
            .context("missing Hashtable entry type")?;
        let (prefix, local) = ty.split_once(':').map_or((None, ty), |(p, l)| (Some(p), l));
        if local != "string" || child.lookup_namespace_uri(prefix) != Some(XSD) {
            bail!("unsupported Hashtable entry type");
        }
        items.push(leaf_text(child)?);
    }
    if items.len() != count {
        bail!("Hashtable collection size mismatch");
    }
    Ok(items)
}

#[cfg(test)]
pub fn test_container(records: &[(&str, &str)]) -> Vec<u8> {
    fn escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    let nodes = |keys: bool| -> String {
        records
            .iter()
            .enumerate()
            .map(|(i, (k, v))| {
                format!(
                    r#"<a:anyType z:Id="{}" i:type="x:string">{}</a:anyType>"#,
                    6 + 2 * i + usize::from(!keys),
                    escape(if keys { k } else { v })
                )
            })
            .collect()
    };
    format!(r#"<a:ArrayOfKeyValueOfanyTypeanyType xmlns:a="{ARRAY}" xmlns:z="{SERIAL}" xmlns:i="{XSI}" xmlns:x="{XSD}" z:Id="1" z:Type="System.Collections.Hashtable" z:Assembly="0">
<LoadFactor z:Id="2" z:Type="System.Single" z:Assembly="0">0.72</LoadFactor>
<Version z:Id="3" z:Type="System.Int32" z:Assembly="0">2</Version>
<Comparer i:nil="true"/><HashCodeProvider i:nil="true"/>
<HashSize z:Id="4" z:Type="System.Int32" z:Assembly="0">3</HashSize>
<Keys z:Id="5" z:Type="System.Object[]" z:Assembly="0" z:Size="{}">{}</Keys>
<Values z:Id="{}" z:Type="System.Object[]" z:Assembly="0" z:Size="{}">{}</Values>
</a:ArrayOfKeyValueOfanyTypeanyType>"#,records.len(),nodes(true),6+2*records.len(),records.len(),nodes(false)).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_parallel_hashtable_collections() {
        let parsed = parse_bytes(&test_container(&[
            ("save", "payload-one"),
            ("core", "payload-two"),
        ]))
        .unwrap();
        assert_eq!(parsed.get("save"), Some("payload-one"));
        assert_eq!(parsed.get("core"), Some("payload-two"));
    }

    #[test]
    fn ignores_only_trailing_nul_padding() {
        let mut bytes = test_container(&[("save", "one"), ("core", "two")]);
        bytes.extend_from_slice(&[0, 0, 0]);
        assert_eq!(parse_bytes(&bytes).unwrap().entries.len(), 2);
    }

    #[test]
    fn rejects_mismatched_key_and_value_counts() {
        let xml = String::from_utf8(test_container(&[("save", "one"), ("core", "two")])).unwrap();
        let xml = xml.replace(
            r#"<a:anyType z:Id="9" i:type="x:string">two</a:anyType>"#,
            "",
        );
        assert!(parse_bytes(xml.as_bytes()).is_err());
    }

    #[test]
    fn rejects_duplicate_keys() {
        assert!(parse_bytes(&test_container(&[("save", "one"), ("save", "two")])).is_err());
    }
}
