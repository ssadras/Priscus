use std::io::{self, BufRead};

/// Calls `visit(name, architecture, version)` for every paragraph of a `Packages` file.
/// Only those three fields are read and one line buffer is reused, so memory stays flat however
/// large the file is.
pub fn for_each(
    mut reader: impl BufRead,
    mut visit: impl FnMut(&str, &str, &str),
) -> io::Result<()> {
    let mut line = Vec::new();
    let (mut name, mut arch, mut version) = (String::new(), String::new(), String::new());
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        if read == 0 || text.is_empty() {
            if !name.is_empty() && !arch.is_empty() && !version.is_empty() {
                visit(&name, &arch, &version);
            }
            name.clear();
            arch.clear();
            version.clear();
            if read == 0 {
                return Ok(());
            }
            continue;
        }
        for (field, value) in [
            (&b"Package: "[..], &mut name),
            (b"Architecture: ", &mut arch),
            (b"Version: ", &mut version),
        ] {
            if let Some(text) = text.strip_prefix(field)
                && let Ok(text) = std::str::from_utf8(text)
            {
                value.push_str(text.trim());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visits_each_paragraph_and_skips_other_fields() {
        let text = "Package: a\nVersion: 1:2-3\nArchitecture: amd64\nDescription: x\n Package: not-a-field\n\n\nPackage: b\nArchitecture: all\nVersion: 4\n\nPackage: broken\nVersion: 1";
        let mut seen = Vec::new();
        for_each(text.as_bytes(), |name, arch, version| {
            seen.push(format!("{name} {arch} {version}"));
        })
        .unwrap();
        assert_eq!(seen, ["a amd64 1:2-3", "b all 4"]);
    }
}
