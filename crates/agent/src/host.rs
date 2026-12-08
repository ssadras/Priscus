use std::path::Path;

use anyhow::{Context, Result};
use priscus_report::{Host, Os};

use crate::root::Root;

pub fn collect(root: &Root, environment: &str) -> Result<Host> {
    Ok(Host {
        hostname: hostname(root)?,
        environment: environment.to_owned(),
        arch: arch().to_owned(),
        os: os_release(root)?,
        kernel: None,
        reboot_required: None,
    })
}

fn hostname(root: &Root) -> Result<String> {
    let text = root
        .read_to_string(Path::new("/proc/sys/kernel/hostname"))
        .or_else(|_| root.read_to_string(Path::new("/etc/hostname")))
        .context("reading the hostname from /proc/sys/kernel/hostname or /etc/hostname")?;
    Ok(text.trim().to_owned())
}

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

pub fn os_release(root: &Root) -> Result<Os> {
    let text = root
        .read_to_string(Path::new("/etc/os-release"))
        .or_else(|_| root.read_to_string(Path::new("/usr/lib/os-release")))
        .context("reading /etc/os-release or /usr/lib/os-release")?;
    Ok(parse_os_release(&text))
}

// Missing keys are legal: Debian testing has no VERSION_ID, for example.
fn parse_os_release(text: &str) -> Os {
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let value = line.strip_prefix(key)?.strip_prefix('=')?;
            Some(unquote(value.trim()))
        })
    };
    let id = field("ID").unwrap_or_default();
    Os {
        name: field("PRETTY_NAME").unwrap_or_else(|| id.clone()),
        id,
        version_id: field("VERSION_ID").unwrap_or_default(),
        codename: field("VERSION_CODENAME").filter(|codename| !codename.is_empty()),
    }
}

fn unquote(value: &str) -> String {
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_and_bare_values() {
        let text = "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nNAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"\nVERSION_CODENAME=trixie\nID=debian\nID_LIKE=x\n";
        let os = parse_os_release(text);
        assert_eq!(
            (
                os.id.as_str(),
                os.version_id.as_str(),
                os.codename.as_deref(),
                os.name.as_str()
            ),
            (
                "debian",
                "13",
                Some("trixie"),
                "Debian GNU/Linux 13 (trixie)"
            )
        );
    }
}
