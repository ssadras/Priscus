use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const DEFAULT_PATH: &str = "/etc/priscus-agent/agent.toml";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub server: String,
    pub token: Option<String>,
    pub token_file: Option<PathBuf>,
    pub environment: String,
    pub ca_file: Option<PathBuf>,
    #[serde(default)]
    pub apps: Apps,
    #[serde(default)]
    pub containers: Containers,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Apps {
    #[serde(default)]
    pub paths: Vec<PathBuf>,
    #[serde(default = "enabled")]
    pub systemd: bool,
    #[serde(default)]
    pub roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Containers {
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub sockets: Vec<PathBuf>,
}

fn enabled() -> bool {
    true
}

impl Default for Apps {
    fn default() -> Self {
        Apps {
            paths: Vec::new(),
            systemd: true,
            roots: Vec::new(),
        }
    }
}

impl Default for Containers {
    fn default() -> Self {
        Containers {
            enabled: true,
            sockets: Vec::new(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let config: Config =
            toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))?;
        if config.token.is_some() == config.token_file.is_some() {
            bail!(
                "config {}: set exactly one of token and token_file",
                path.display()
            );
        }
        Ok(config)
    }

    pub fn read_token(&self) -> Result<String> {
        match (&self.token, &self.token_file) {
            (Some(token), _) => Ok(token.clone()),
            (None, Some(file)) => Ok(fs::read_to_string(file)
                .with_context(|| format!("reading token_file {}", file.display()))?
                .trim()
                .to_owned()),
            (None, None) => unreachable!("load requires one of token and token_file"),
        }
    }

    /// Keeps only the `prs_h_` style prefix so the output can be pasted into a bug report.
    pub fn with_masked_token(&self) -> Config {
        Config {
            token: self
                .token
                .as_ref()
                .map(|t| format!("{}…", t.chars().take(6).collect::<String>())),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn defaults_follow_the_architecture() {
        let config =
            parse("server = \"https://p\"\ntoken = \"t\"\nenvironment = \"home\"").unwrap();
        assert!(
            config.apps.systemd && config.containers.enabled,
            "both default to true"
        );
        assert!(config.apps.paths.is_empty() && config.containers.sockets.is_empty());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let text =
            "server = \"https://p\"\ntoken = \"t\"\nenvironment = \"home\"\n[apps]\npath = []";
        assert!(parse(text).is_err(), "typo `path` must fail");
    }

    #[test]
    fn exactly_one_token_source_is_required() {
        let dir = std::env::temp_dir().join(format!("priscus-config-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cases = [
            ("both", "token = \"t\"\ntoken_file = \"/x\"\n", false),
            ("neither", "", false),
            ("file only", "token_file = \"/x\"\n", true),
        ];
        for (name, tokens, ok) in cases {
            let path = dir.join("agent.toml");
            fs::write(
                &path,
                format!("server = \"https://p\"\nenvironment = \"home\"\n{tokens}"),
            )
            .unwrap();
            assert_eq!(Config::load(&path).is_ok(), ok, "{name}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
