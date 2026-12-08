use std::fs;
use std::path::PathBuf;

use priscus_report::{FORMAT, OLDEST_SUPPORTED_FORMAT, Report, supported, upgrade};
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
fn the_current_and_the_previous_format_are_supported() {
    for format in [FORMAT, OLDEST_SUPPORTED_FORMAT] {
        assert!(supported(format), "format {format}");
    }
    assert!(!supported(FORMAT + 1));
}

fn read_json(name: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(reports_dir().join(name)).unwrap()).unwrap()
}

#[test]
fn upgrading_a_format_0_report_gives_the_equivalent_current_report() {
    let upgraded = upgrade(read_json("synthetic-v0.json")).unwrap();
    let current = read_json("full-v1.json");
    let expected: Report = serde_json::from_value(json!({
        "format": 1,
        "agent_version": "0.2.0",
        "generated_at": "2026-12-06T10:15:00Z",
        // The v1 sample has the same host, with the kernel in its current place.
        "host": current["host"],
        "sources": [
            {
                "kind": "system", "ecosystem": "deb", "location": "/",
                "read_from": "/var/lib/dpkg/status",
                "packages": [
                    { "name": "curl", "version": "8.11.1-1", "candidate": "8.11.1-1+deb13u1", "arch": "amd64" },
                    { "name": "bash", "version": "5.2.37-2", "arch": "amd64" }
                ]
            },
            {
                "kind": "app", "ecosystem": "npm", "location": "/srv/api", "app": "/srv/api",
                "read_from": "/srv/api/node_modules",
                "packages": [{ "name": "express", "version": "4.21.2", "direct": true }]
            }
        ],
        "errors": []
    }))
    .unwrap();
    assert_eq!(upgraded, expected);
}

#[test]
fn upgrading_a_current_report_changes_nothing() {
    let report = upgrade(read_json("full-v1.json")).unwrap();
    assert_eq!(
        report,
        serde_json::from_value(read_json("full-v1.json")).unwrap()
    );
}

#[test]
fn a_format_0_package_without_a_version_is_rejected() {
    let mut report = read_json("synthetic-v0.json");
    report["sources"][0]["packages"][0]
        .as_object_mut()
        .unwrap()
        .remove("installed");
    let error = upgrade(report).unwrap_err().to_string();
    assert!(error.contains("version"), "{error}");
}
