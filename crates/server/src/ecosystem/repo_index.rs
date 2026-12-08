//! Streaming reads of package indexes (`Packages`, `APKINDEX`). A download is unpacked on a
//! blocking thread while it arrives, and only the versions of the wanted packages are kept, so
//! memory use does not depend on the size of the index.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::time::Duration;

use flate2::read::{GzDecoder, MultiGzDecoder};
use lzma_rust2::XzReader;
use tokio::sync::mpsc;

use super::upstream::{Answer, FetchError, Http, IndexFetched, error_chain, etag_of};

const INDEX_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_DOWNLOAD_BYTES: usize = 128 << 20;
/// A bound on what a hostile mirror can make the server unpack. Ubuntu's largest `Packages`
/// is about a tenth of this.
const MAX_UNPACKED_BYTES: u64 = 1 << 30;
const MAX_LINE_BYTES: usize = 1 << 20;
const CHUNKS_IN_FLIGHT: usize = 4;
/// A ceiling on the LZMA2 dictionary of `Packages.xz`, which the decoder holds in memory and
/// which `xz -9` sets to 64 MiB. Pages are only touched as far as the index is long, and
/// `Packages.gz`, whose window is 32 KiB, is preferred where a repository publishes both.
const XZ_MEMORY_LIMIT_KB: u32 = 80 << 10;
const TAR_BLOCK_BYTES: usize = 512;

/// The names of the two fields an index paragraph is read for. Both formats list the name
/// before the version.
#[derive(Clone, Copy)]
pub(super) struct Fields {
    name: &'static str,
    version: &'static str,
}

pub(super) const DEB_FIELDS: Fields = Fields {
    name: "Package",
    version: "Version",
};
pub(super) const APK_FIELDS: Fields = Fields {
    name: "P",
    version: "V",
};

/// Turns the downloaded bytes into index text for the sink.
pub(super) type Unpack = fn(ChunkReader, &mut IndexSink) -> io::Result<()>;

/// Whether a reported repository URI is one the server may fetch from.
pub(super) fn is_http(uri: &str) -> bool {
    uri.starts_with("http://") || uri.starts_with("https://")
}

/// Downloads `url` and unpacks it into `sink`.
pub(super) async fn fetch(
    http: &Http,
    url: &str,
    etag: Option<&str>,
    sink: IndexSink,
    unpack: Unpack,
) -> Result<IndexFetched, FetchError> {
    let mut response = match http.get(url, etag, INDEX_TIMEOUT).await? {
        Answer::NotModified => return Ok(IndexFetched::NotModified),
        Answer::NotFound => return Ok(IndexFetched::NotFound),
        Answer::Body(response) => response,
    };
    let etag = etag_of(&response);
    let (sender, chunks) = mpsc::channel(CHUNKS_IN_FLIGHT);
    let unpacker = tokio::task::spawn_blocking(move || {
        let mut sink = sink;
        unpack(ChunkReader::new(chunks), &mut sink)?;
        Ok::<_, io::Error>(sink.latest)
    });

    let mut downloaded = 0;
    while let Some(chunk) = response.chunk().await.transpose() {
        downloaded += chunk.as_ref().map_or(0, |chunk| chunk.len());
        let chunk = match chunk {
            Ok(_) if downloaded > MAX_DOWNLOAD_BYTES => Err(io::Error::other(format!(
                "download is over {MAX_DOWNLOAD_BYTES} bytes"
            ))),
            Ok(chunk) => Ok(chunk.to_vec()),
            Err(error) => Err(io::Error::other(error_chain(&error.without_url()))),
        };
        let is_failure = chunk.is_err();
        // The unpacker stops reading when it has what it needs or has failed. Its own result,
        // read below, says which, so a refused send needs no handling here.
        if sender.send(chunk).await.is_err() || is_failure {
            break;
        }
    }
    drop(sender);
    let latest = unpacker
        .await
        .map_err(|error| FetchError::get(url, error_chain(&error)))?
        .map_err(|error| FetchError::get(url, error_chain(&error)))?;
    Ok(IndexFetched::Found { latest, etag })
}

pub(super) fn unpack_gzip(reader: ChunkReader, sink: &mut IndexSink) -> io::Result<()> {
    io::copy(&mut GzDecoder::new(reader), sink).map(drop)
}

pub(super) fn unpack_xz(reader: ChunkReader, sink: &mut IndexSink) -> io::Result<()> {
    let mut xz = XzReader::new_mem_limit(reader, false, XZ_MEMORY_LIMIT_KB);
    io::copy(&mut xz, sink).map(drop)
}

/// An `APKINDEX.tar.gz` is a signature tar and the index tar written as separate gzip members,
/// and the signature tar has no end marker. So the members are read as one stream and the
/// entries are walked until `APKINDEX` comes by.
pub(super) fn unpack_apk(reader: ChunkReader, sink: &mut IndexSink) -> io::Result<()> {
    let mut tar = MultiGzDecoder::new(reader).take(MAX_UNPACKED_BYTES);
    let mut header = [0; TAR_BLOCK_BYTES];
    loop {
        tar.read_exact(&mut header).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                io::Error::other("the archive has no APKINDEX entry")
            } else {
                error
            }
        })?;
        if header.iter().all(|&byte| byte == 0) {
            continue;
        }
        let name = header[..100].split(|&byte| byte == 0).next().unwrap_or(&[]);
        let size = octal(&header[124..136])?;
        if name == b"APKINDEX" {
            return io::copy(&mut (&mut tar).take(size), sink).map(drop);
        }
        let padded = size.next_multiple_of(TAR_BLOCK_BYTES as u64);
        io::copy(&mut (&mut tar).take(padded), &mut io::sink())?;
    }
}

fn octal(field: &[u8]) -> io::Result<u64> {
    let digits = field
        .split(|&byte| byte == 0 || byte == b' ')
        .find(|digits| !digits.is_empty())
        .unwrap_or(&[]);
    std::str::from_utf8(digits)
        .ok()
        .and_then(|digits| u64::from_str_radix(digits, 8).ok())
        .ok_or_else(|| io::Error::other("a tar entry has an unreadable size"))
}

/// Reads index text line by line as it is written, keeping the newest version of each wanted
/// package.
pub(super) struct IndexSink {
    fields: Fields,
    wanted: HashSet<String>,
    compare: fn(&str, &str) -> Option<Ordering>,
    /// The paragraph's package, once its name line has been seen and is wanted.
    package: Option<String>,
    partial_line: Vec<u8>,
    unpacked: u64,
    latest: HashMap<String, String>,
}

impl IndexSink {
    pub(super) fn new(
        fields: Fields,
        wanted: &HashSet<String>,
        compare: fn(&str, &str) -> Option<Ordering>,
    ) -> IndexSink {
        IndexSink {
            fields,
            wanted: wanted.clone(),
            compare,
            package: None,
            partial_line: Vec::new(),
            unpacked: 0,
            latest: HashMap::new(),
        }
    }

    fn read_line(&mut self, line: &[u8]) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        // A blank line ends the paragraph.
        if line.is_empty() {
            self.package = None;
            return;
        }
        // Continuation lines of long fields start with whitespace and have no key.
        let Some(colon) = line.iter().position(|&byte| byte == b':') else {
            return;
        };
        let (key, value) = (&line[..colon], &line[colon + 1..]);
        let value = value.strip_prefix(b" ").unwrap_or(value);
        // Names and versions are ASCII, so a value that is not UTF-8 is neither.
        let Ok(value) = std::str::from_utf8(value) else {
            return;
        };
        if key == self.fields.name.as_bytes() {
            self.package = self.wanted.contains(value).then(|| value.to_owned());
        } else if key == self.fields.version.as_bytes() {
            self.keep_version(value);
        }
    }

    fn keep_version(&mut self, version: &str) {
        let Some(package) = &self.package else { return };
        // Sorting needs a total order, so versions without one are dropped.
        if (self.compare)(version, version).is_none() {
            return;
        }
        match self.latest.get_mut(package) {
            Some(known) if (self.compare)(version, known) == Some(Ordering::Greater) => {
                version.clone_into(known);
            }
            Some(_) => {}
            None => {
                self.latest.insert(package.clone(), version.to_owned());
            }
        }
    }
}

impl Write for IndexSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.unpacked += bytes.len() as u64;
        if self.unpacked > MAX_UNPACKED_BYTES {
            return Err(io::Error::other(format!(
                "index is over {MAX_UNPACKED_BYTES} bytes unpacked"
            )));
        }
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|&byte| byte == b'\n') {
            let (line, tail) = (&rest[..end], &rest[end + 1..]);
            if self.partial_line.is_empty() {
                self.read_line(line);
            } else {
                let mut whole = std::mem::take(&mut self.partial_line);
                whole.extend_from_slice(line);
                self.read_line(&whole);
                whole.clear();
                self.partial_line = whole;
            }
            rest = tail;
        }
        self.partial_line.extend_from_slice(rest);
        if self.partial_line.len() > MAX_LINE_BYTES {
            return Err(io::Error::other(format!(
                "index has a line over {MAX_LINE_BYTES} bytes"
            )));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Reads the chunks the download sends, on the thread that unpacks them.
pub(super) struct ChunkReader {
    chunks: mpsc::Receiver<io::Result<Vec<u8>>>,
    current: Vec<u8>,
    consumed: usize,
}

impl ChunkReader {
    fn new(chunks: mpsc::Receiver<io::Result<Vec<u8>>>) -> ChunkReader {
        ChunkReader {
            chunks,
            current: Vec::new(),
            consumed: 0,
        }
    }
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.consumed == self.current.len() {
            match self.chunks.blocking_recv() {
                Some(chunk) => (self.current, self.consumed) = (chunk?, 0),
                None => return Ok(0),
            }
        }
        let available = &self.current[self.consumed..];
        let count = available.len().min(buf.len());
        buf[..count].copy_from_slice(&available[..count]);
        self.consumed += count;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest_in(text: &str, fields: Fields, wanted: &[&str]) -> Vec<(String, String)> {
        let wanted = wanted.iter().map(|name| name.to_string()).collect();
        let mut sink = IndexSink::new(fields, &wanted, |a, b| Some(a.len().cmp(&b.len())));
        // Splits mid-line to cover lines that arrive in pieces.
        for piece in text.as_bytes().chunks(7) {
            sink.write_all(piece).unwrap();
        }
        let mut latest: Vec<_> = sink.latest.into_iter().collect();
        latest.sort();
        latest
    }

    #[test]
    fn deb_paragraphs_keep_wanted_packages_and_skip_continuations() {
        let text = "Package: curl\nVersion: 1.1\nDescription: a tool\n for urls\n\n\
                    Package: nano\nVersion: 2.2\n\nPackage: curl\nVersion: 1.10\n";
        assert_eq!(
            latest_in(text, DEB_FIELDS, &["curl"]),
            [("curl".to_owned(), "1.10".to_owned())]
        );
    }

    #[test]
    fn apk_paragraphs_use_single_letter_fields() {
        let text = "C:Q1abc=\nP:musl\nV:1.2.5-r9\nT:the musl c library\n\nP:zlib\nV:1.3.1-r2\n";
        assert_eq!(
            latest_in(text, APK_FIELDS, &["musl", "zlib"]),
            [
                ("musl".to_owned(), "1.2.5-r9".to_owned()),
                ("zlib".to_owned(), "1.3.1-r2".to_owned())
            ]
        );
    }

    #[test]
    fn octal_sizes_end_at_nul_or_space() {
        assert_eq!(octal(b"00000001750\0").unwrap(), 0o1750);
        assert_eq!(octal(b"       17 \0").unwrap(), 0o17);
        assert!(octal(b"zzz\0").is_err());
    }
}
