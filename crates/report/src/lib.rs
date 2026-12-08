//! Report wire format shared by the agent and the server (architecture §6).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const FORMAT: u32 = 1;

/// The oldest format a server still accepts: the current one and the one before it (architecture 6.1).
pub const OLDEST_SUPPORTED_FORMAT: u32 = FORMAT - 1;

pub fn supported(format: u32) -> bool {
    (OLDEST_SUPPORTED_FORMAT..=FORMAT).contains(&format)
}

/// Converts a supported report to the current shape. This is the only place that knows older
/// shapes, so dropping a format means deleting its arm here.
///
/// Format 0 named the package version `installed` and kept the kernel fields flat on the
/// host (`kernel_running`, `kernel_installed`).
pub fn upgrade(mut report: Value) -> Result<Report, serde_json::Error> {
    if report["format"] == 0 {
        upgrade_from_format_0(&mut report);
    }
    serde_json::from_value(report)
}

fn upgrade_from_format_0(report: &mut Value) {
    report["format"] = FORMAT.into();
    if let Some(host) = report["host"].as_object_mut() {
        let running = host.remove("kernel_running");
        let installed = host.remove("kernel_installed");
        if let Some(running) = running {
            host.insert(
                "kernel".into(),
                json!({ "running": running, "installed": installed.unwrap_or_else(|| json!([])) }),
            );
        }
    }
    let sources = report["sources"].as_array_mut().into_iter().flatten();
    for package in
        sources.flat_map(|source| source["packages"].as_array_mut().into_iter().flatten())
    {
        if let Some(version) = package.as_object_mut().and_then(|p| p.remove("installed")) {
            package["version"] = version;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub format: u32,
    pub agent_version: String,
    pub generated_at: String,
    pub host: Host,
    pub sources: Vec<Source>,
    pub errors: Vec<CollectorError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Host {
    pub hostname: String,
    pub environment: String,
    pub arch: String,
    pub os: Os,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<Kernel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reboot_required: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Os {
    pub id: String,
    pub version_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codename: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kernel {
    pub running: String,
    pub installed: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    System,
    App,
    Container,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub kind: SourceKind,
    pub ecosystem: String,
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<Container>,
    pub read_from: String,
    #[serde(default)]
    pub channel: Channel,
    pub packages: Vec<Package>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Container {
    pub name: String,
    pub id: String,
    pub image: String,
    pub runtime: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<Repo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lists_updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Os>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ErrorScope {
    System,
    Apps,
    Containers,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectorError {
    pub scope: ErrorScope,
    pub message: String,
}
