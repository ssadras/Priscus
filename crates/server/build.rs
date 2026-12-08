//! Embeds the dashboard from `web/build/`, precompressed, as a table of assets for `assets.rs`.
//! Without a build (no Node), a placeholder page keeps `cargo build` working.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

const WEB_BUILD: &str = "../../web/build";
const PLACEHOLDER: &str = "<!doctype html><title>Priscus</title>\
    <p>The dashboard was not built into this binary. Run <code>pnpm build</code> in <code>web/</code> \
    and rebuild the server.</p>";

struct File {
    path: String,
    bytes: Vec<u8>,
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={WEB_BUILD}");

    let root = Path::new(WEB_BUILD);
    let mut files = Vec::new();
    if root.is_dir() {
        collect(root, root, &mut files);
    } else {
        files.push(File {
            path: "/index.html".into(),
            bytes: PLACEHOLDER.as_bytes().to_vec(),
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let assets_dir = out_dir.join("assets");
    fs::create_dir_all(&assets_dir).expect("creating the assets directory");

    let mut table = String::from("pub(crate) static ASSETS: &[Asset] = &[\n");
    for (index, file) in files.iter().enumerate() {
        let content_type = content_type(&file.path);
        let compressible = content_type.starts_with("text/")
            || content_type.starts_with("application/json")
            || content_type.starts_with("image/svg");
        let write = |suffix: &str, bytes: &[u8]| {
            fs::write(assets_dir.join(format!("{index}{suffix}")), bytes)
                .expect("writing an asset");
            format!("include_bytes!(concat!(env!(\"OUT_DIR\"), \"/assets/{index}{suffix}\"))")
        };
        let raw = write("", &file.bytes);
        let (brotli, gzip) = if compressible {
            (
                format!("Some({})", write(".br", &brotli(&file.bytes))),
                format!("Some({})", write(".gz", &gzip(&file.bytes))),
            )
        } else {
            ("None".into(), "None".into())
        };
        writeln!(
            table,
            "    Asset {{ path: {:?}, content_type: {content_type:?}, raw: {raw}, brotli: {brotli}, gzip: {gzip} }},",
            file.path
        )
        .expect("writing to a string");
    }
    table.push_str("];\n");
    fs::write(out_dir.join("assets.rs"), table).expect("writing the asset table");
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<File>) {
    for entry in fs::read_dir(dir).expect("reading web/build") {
        let path = entry.expect("reading web/build").path();
        if path.is_dir() {
            collect(root, &path, files);
            continue;
        }
        let relative = path.strip_prefix(root).expect("entries are under the root");
        let url_path = relative.components().fold(String::new(), |url, part| {
            format!("{url}/{}", part.as_os_str().to_string_lossy())
        });
        files.push(File {
            path: url_path,
            bytes: fs::read(&path).expect("reading an asset"),
        });
    }
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("txt") => "text/plain; charset=utf-8",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn brotli(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 11, 22);
    writer.write_all(bytes).expect("compressing with brotli");
    drop(writer);
    out
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(bytes).expect("compressing with gzip");
    encoder.finish().expect("compressing with gzip")
}
