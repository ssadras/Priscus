use std::fs;
use std::path::PathBuf;

use priscus_report::{FORMAT, Report, supported};
use serde_json::{Value, json};

fn reports_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/reports")
}

fn report_files() -> Vec<PathBuf> {
    let dir = reports_dir();
    let mut files: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with("-v1.json"))
        .collect();
    files.sort();
    files
}

#[test]
fn example_reports_survive_a_roundtrip() {
    let files = report_files();
    assert!(!files.is_empty(), "no example reports found");
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        let report: Report = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()));
        let again: Report = serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(report, again, "{}", path.display());
    }
}

#[test]
fn unknown_fields_are_accepted() {
    let mut value: Value =
        serde_json::from_str(&fs::read_to_string(reports_dir().join("full-v1.json")).unwrap())
            .unwrap();
    value["future_field"] = json!(true);
    value["host"]["future_field"] = json!({ "nested": 1 });
    value["sources"][0]["channel"]["future_field"] = json!("x");
    value["sources"][0]["packages"][0]["future_field"] = json!([1]);
    serde_json::from_value::<Report>(value).expect("unknown fields must not fail parsing");
}

#[test]
fn absent_optional_fields_are_omitted_when_serialized() {
    let text = fs::read_to_string(reports_dir().join("minimal-v1.json")).unwrap();
    let report: Report = serde_json::from_str(&text).unwrap();
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(value["host"].get("kernel"), None);
    assert_eq!(value["host"].get("reboot_required"), None);
    assert_eq!(value["host"]["os"].get("codename"), None);
}

#[test]
fn empty_channel_serializes_without_fields() {
    let source: priscus_report::Source = serde_json::from_value(json!({
        "kind": "app", "ecosystem": "npm", "location": "/srv/a", "read_from": "/srv/a",
        "packages": [{ "name": "express", "version": "4.21.2" }]
    }))
    .unwrap();
    let value = serde_json::to_value(&source).unwrap();
    assert_eq!(value["channel"], json!({}));
    assert_eq!(
        value["packages"][0],
        json!({ "name": "express", "version": "4.21.2" })
    );
    assert_eq!(value.get("error"), None);
}

#[test]
fn only_the_current_format_is_supported() {
    assert!(supported(FORMAT));
    assert!(!supported(FORMAT - 1));
    assert!(!supported(FORMAT + 1));
}
