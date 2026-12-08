use std::io::{self, BufRead};

/// The header fields of a `Release` or `InRelease` file that apt's policy looks at.
#[derive(Debug, Default, PartialEq)]
pub struct Release {
    pub origin: Option<String>,
    pub label: Option<String>,
    pub suite: Option<String>,
    pub codename: Option<String>,
    pub version: Option<String>,
    pub not_automatic: bool,
    pub but_automatic_upgrades: bool,
}

// The checksum lists come after the header and can be megabytes long, so reading stops there.
const CHECKSUM_FIELDS: [&str; 4] = ["MD5Sum", "SHA1", "SHA256", "SHA512"];

/// An `InRelease` file is clearsigned: its header sits between the PGP preamble and the checksums.
pub fn parse(reader: impl BufRead) -> io::Result<Release> {
    let mut release = Release::default();
    for line in reader.lines() {
        let line = line?;
        let Some((field, value)) = line.split_once(": ").or_else(|| line.split_once(':')) else {
            continue;
        };
        let value = value.trim();
        match field {
            "Origin" => release.origin = Some(value.to_owned()),
            "Label" => release.label = Some(value.to_owned()),
            "Suite" => release.suite = Some(value.to_owned()),
            "Codename" => release.codename = Some(value.to_owned()),
            "Version" => release.version = Some(value.to_owned()),
            "NotAutomatic" => release.not_automatic = value == "yes",
            "ButAutomaticUpgrades" => release.but_automatic_upgrades = value == "yes",
            field if CHECKSUM_FIELDS.contains(&field) => break,
            _ => {}
        }
    }
    Ok(release)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_header_of_a_signed_release() {
        let text = include_str!(
            "../../../../../testdata/apt/noble/var/lib/apt/lists/archive.ubuntu.com_ubuntu_dists_noble-backports_InRelease"
        );
        assert_eq!(
            parse(text.as_bytes()).unwrap(),
            Release {
                origin: Some("Ubuntu".to_owned()),
                label: Some("Ubuntu".to_owned()),
                suite: Some("noble-backports".to_owned()),
                codename: Some("noble".to_owned()),
                version: Some("24.04".to_owned()),
                not_automatic: true,
                but_automatic_upgrades: true,
            }
        );
    }
}
