use md5::{Digest, Md5};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const ARRAY: &str = "http://schemas.microsoft.com/2003/10/Serialization/Arrays";
const SERIAL: &str = "http://schemas.microsoft.com/2003/10/Serialization/";
const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn wrap(records: &[(&str, &str)]) -> String {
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
    format!(
        r#"<a:ArrayOfKeyValueOfanyTypeanyType xmlns="{ARRAY}" xmlns:a="{ARRAY}" xmlns:z="{SERIAL}" xmlns:i="{XSI}" xmlns:x="http://www.w3.org/2001/XMLSchema" z:Id="1" z:Type="System.Collections.Hashtable" z:Assembly="0">
<LoadFactor xmlns="" z:Id="2" z:Type="System.Single" z:Assembly="0">0.72</LoadFactor>
<Version xmlns="" z:Id="3" z:Type="System.Int32" z:Assembly="0">2</Version>
<Comparer xmlns="" i:nil="true"/><HashCodeProvider xmlns="" i:nil="true"/>
<HashSize xmlns="" z:Id="4" z:Type="System.Int32" z:Assembly="0">3</HashSize>
<Keys xmlns="" z:Id="5" z:Type="System.Object[]" z:Assembly="0" z:Size="{}">{}</Keys>
<Values xmlns="" z:Id="{}" z:Type="System.Object[]" z:Assembly="0" z:Size="{}">{}</Values>
</a:ArrayOfKeyValueOfanyTypeanyType>"#,
        records.len(),
        nodes(true),
        6 + 2 * records.len(),
        records.len(),
        nodes(false)
    )
}
fn run(args: &[&Path], command: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rwprogress"))
        .arg(command)
        .args(args)
        .output()
        .unwrap()
}
fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}
fn signed(body: &str) -> String {
    let mut d = Md5::new();
    d.update(body);
    d.update("A".repeat(97));
    format!("{:x}{body}", d.finalize())
}
#[test]
fn validation_rejects_invalid_containers_and_requires_primary_save() {
    let t = tempfile::tempdir().unwrap();
    let game = t.path().join("game");
    let managed = game.join("RainWorld_Data/Managed");
    fs::create_dir_all(&managed).unwrap();
    fs::write(
        managed.join("Assembly-CSharp.dll"),
        "A".repeat(200)
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let sav = t.path().join("sav");
    let body = signed("<progDivA>MISCPROG<progDivB>data");
    let valid = wrap(&[("save", &body)]);
    let check = |xml: &str| {
        fs::write(&sav, xml).unwrap();
        Command::new(env!("CARGO_BIN_EXE_rwprogress"))
            .arg("validate")
            .arg(&sav)
            .arg("--game-dir")
            .arg(&game)
            .output()
            .unwrap()
    };
    let out = check(&valid);
    assert!(out.status.success(), "{}", text(&out));
    let empty_backup = signed("");
    let valid_with_backup = wrap(&[("save", &body), ("save__Backup", &empty_backup)]);
    assert!(check(&valid_with_backup).status.success());
    for (name, xml) in [
        (
            "tampered primary",
            wrap(&[("save", &format!("{body}tamper"))]),
        ),
        (
            "tampered backup",
            wrap(&[
                ("save", &body),
                ("save__Backup", &format!("{empty_backup}tamper")),
            ]),
        ),
        ("wrong root namespace", valid.replace(ARRAY, "urn:invalid")),
        (
            "wrong collection namespace",
            valid.replace("<Keys xmlns=\"\"", "<Keys xmlns=\"urn:invalid\""),
        ),
        (
            "wrong serialized type",
            valid.replace("System.Collections.Hashtable", "System.Object"),
        ),
        (
            "invalid string QName namespace",
            valid.replace("http://www.w3.org/2001/XMLSchema\"", "urn:invalid\""),
        ),
        (
            "duplicate key",
            wrap(&[("PRIVATE_DUPLICATE", &body), ("PRIVATE_DUPLICATE", &body)]),
        ),
        (
            "unrelated root",
            "<InvalidSave><Keys/><Values/></InvalidSave>".to_owned(),
        ),
        ("empty", wrap(&[])),
        ("missing primary", wrap(&[("save__Backup", &body)])),
        ("missing checksum", wrap(&[("save", "data")])),
        ("checksum only", wrap(&[("save", &signed(""))])),
        (
            "wrong type",
            valid.replace("i:type=\"x:string\"", "i:type=\"x:int\""),
        ),
        (
            "nested",
            valid
                .replace("<Keys ", "<Nested><Keys ")
                .replace("</Keys>", "</Keys></Nested>"),
        ),
        ("duplicate", valid.replace("</Keys>", "</Keys><Keys/>")),
        ("count", valid.replace("z:Size=\"1\"", "z:Size=\"2\"")),
        (
            "nested entry",
            valid.replace(
                ">save</a:anyType>",
                "><x:string>save</x:string></a:anyType>",
            ),
        ),
    ] {
        let out = check(&xml);
        assert!(!out.status.success(), "{name}: {}", text(&out));
        assert!(!text(&out).contains("PRIVATE_DUPLICATE"));
    }
}

#[test]
fn localoptions_requires_readable_utf8() {
    let t = tempfile::tempdir().unwrap();
    let file = t.path().join("localoptions.txt");
    fs::write(&file, [0xff, 0xfe]).unwrap();
    assert!(!run(&[&file], "validate").status.success());
    fs::write(&file, b"hello\0world").unwrap();
    assert!(!run(&[&file], "validate").status.success());
    fs::write(&file, b"synthetic text").unwrap();
    assert!(run(&[&file], "validate").status.success());
}

#[test]
fn compare_never_calls_changed_payloads_equivalent() {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("before");
    let b = t.path().join("after");
    for (left, right) in [
        (
            "POINTS:100<expC>POINTS:500<expC>LEVEL:4",
            "POINTS:200<expC>POINTS:500<expC>LEVEL:4",
        ),
        (
            "LEVEL:4<expC>[MISSIONS]<expC>[END MISSIONS]",
            "LEVEL:4<expC>",
        ),
        (
            "[A]<expC>x<expC>[END A]<expC>[A]<expC>y<expC>[END A]",
            "[A]<expC>x<expC>y<expC>[END A]",
        ),
        ("LEVEL:4<expC>POINTS:1", "POINTS:1<expC>LEVEL:4"),
        ("[A]<expC>[END A]", "[A]<expC>[END B]"),
        (
            "[A]/0:secret<expC>[A]<expC>same<expC>[END A]",
            "[A]/0:other<expC>[A]<expC>same<expC>[END A]",
        ),
        (
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa<progDivA>MAP<progDivB>same",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb<progDivA>MAP<progDivB>same",
        ),
        (
            "<progDivA>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaMAP<progDivB>same",
            "<progDivA>bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbMAP<progDivB>same",
        ),
        (
            "<progDivA>MAP<progDivB><mpdA>FLAG<mpdB>same",
            "<progDivA>MAP<progDivB> <mpdA>FLAG<mpdB>same",
        ),
    ] {
        fs::write(&a, wrap(&[("core", left)])).unwrap();
        fs::write(&b, wrap(&[("core", right)])).unwrap();
        let out = run(&[&a, &b], "compare");
        let msg = text(&out);
        assert!(out.status.success(), "{msg}");
        assert!(!msg.contains("equivalent"), "{msg}");
        assert!(msg.contains("Changed") || msg.contains("changed"), "{msg}");
    }
}
#[test]
fn compare_redacts_unknown_identifiers_and_inspect_is_unverified() {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("before");
    let b = t.path().join("after");
    fs::write(
        &a,
        wrap(&[("PRIVATE_RECORD\nspoof", "LEVEL:4<expC>PRIVATE_FIELD:foo")]),
    )
    .unwrap();
    fs::write(
        &b,
        wrap(&[("PRIVATE_RECORD\nspoof", "LEVEL:5<expC>PRIVATE_FIELD:bar")]),
    )
    .unwrap();
    let out = run(&[&a, &b], "compare");
    assert!(out.status.success());
    assert!(!text(&out).contains("PRIVATE_RECORD"));
    let core = t.path().join("expCore1");
    fs::write(
        &core,
        wrap(&[("core", "LEVEL:4<expC>PRIVATE_FIELD:PRIVATE_VALUE")]),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rwprogress"))
        .args(["expedition", "inspect"])
        .arg(core)
        .output()
        .unwrap();
    assert!(out.status.success());
    let msg = text(&out);
    assert!(msg.to_lowercase().contains("unverified"), "{msg}");
    assert!(
        !msg.contains("PRIVATE_FIELD") && !msg.contains("PRIVATE_VALUE"),
        "{msg}"
    );
}

#[test]
fn validation_requires_core_and_distinguishes_structural_checks() {
    let t = tempfile::tempdir().unwrap();
    let file = t.path().join("expCore1");
    let good =
        "SLOT:-1<expC>LEVEL:1<expC>POINTS:0<expC>TOTALPOINTS:0<expC>[UNLOCKS]<expC>[END UNLOCKS]";
    fs::write(&file, wrap(&[("core", good)])).unwrap();
    let out = run(&[&file], "validate");
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("structure only"));
    for invalid in [
        wrap(&[("save", good)]),
        wrap(&[("core", "SLOT:-1<expC>LEVEL:1")]),
        wrap(&[("core", &good.replace("POINTS:0", "POINTS:PRIVATE_VALUE"))]),
        wrap(&[("core", &good.replace("[END UNLOCKS]", "[END MISSIONS]"))]),
        wrap(&[("core", &format!("{good}<expC>LEVEL:2"))]),
        wrap(&[("core", good), ("PRIVATE_EXTRA", "value")]),
    ] {
        fs::write(&file, invalid).unwrap();
        let out = run(&[&file], "validate");
        assert!(!out.status.success(), "{}", text(&out));
        assert!(!text(&out).contains("PRIVATE_VALUE") && !text(&out).contains("PRIVATE_EXTRA"));
    }
    let unknown = t.path().join("renamed");
    fs::write(&unknown, wrap(&[("save", good)])).unwrap();
    assert!(!run(&[&unknown], "validate").status.success());
}

#[test]
fn comparison_distinguishes_payload_metadata_and_formatting() {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("before");
    let b = t.path().join("after");
    let payload = signed("<progDivA>MISCPROG<progDivB><mpdA>KARMA<mpdB>1");
    let xml = wrap(&[("save", &payload)]);
    fs::write(&a, &xml).unwrap();
    fs::write(&b, format!("\n{xml}\n")).unwrap();
    let out = run(&[&a, &b], "compare");
    assert!(out.status.success());
    let msg = text(&out);
    assert!(
        msg.contains("decoded record contents and supported metadata match"),
        "{msg}"
    );
    assert!(!msg.contains("Changed record:"), "{msg}");
    let bad = format!("{}{}", "b".repeat(32), &payload[32..]);
    fs::write(&b, wrap(&[("save", &bad)])).unwrap();
    let out = run(&[&a, &b], "compare");
    assert!(out.status.success());
    let msg = text(&out);
    assert!(msg.contains("Integrity-like prefix changed"), "{msg}");
    assert!(!msg.contains(&bad[..32]));
    fs::write(&b, xml.replace(">0.72</LoadFactor>", ">0.7</LoadFactor>")).unwrap();
    let out = run(&[&a, &b], "compare");
    assert!(out.status.success());
    let msg = text(&out);
    assert!(msg.contains("Changed Hashtable metadata"), "{msg}");
    assert!(!msg.contains("decoded record contents and supported metadata match"));
}

#[test]
fn campaign_inspection_redacts_arbitrary_names_and_values() {
    let t = tempfile::tempdir().unwrap();
    let sav = t.path().join("sav");
    fs::write(
        &sav,
        wrap(&[
            (
                "save",
                "<progDivA>PRIVATE_SECTION\nspoof<progDivB><mpdA>PRIVATE_FIELD<mpdB>PRIVATE_VALUE",
            ),
            ("PRIVATE_RECORD", "x"),
        ]),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rwprogress"))
        .args(["campaign", "inspect"])
        .arg(&sav)
        .output()
        .unwrap();
    let msg = text(&out);
    assert!(out.status.success(), "{msg}");
    assert!(msg.contains("unverified"));
    assert!(!msg.contains("PRIVATE_") && !msg.contains("spoof"), "{msg}");
}

#[test]
fn backup_cli_requires_quiescence_acknowledgement() {
    let t = tempfile::tempdir().unwrap();
    let source = t.path().join("source");
    let dest = t.path().join("backup");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("sav"), b"synthetic data").unwrap();
    let out = run(&[&source, &dest], "backup");
    assert!(!out.status.success());
    assert!(!dest.exists());
    let out = Command::new(env!("CARGO_BIN_EXE_rwprogress"))
        .arg("backup")
        .arg(&source)
        .arg(&dest)
        .arg("--quiescent")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(fs::read(dest.join("sav")).unwrap(), b"synthetic data");
    assert!(dest.join("manifest.json").is_file());
}
