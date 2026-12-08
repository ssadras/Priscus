use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

use rustix::fd::OwnedFd;
use rustix::fs::{CWD, Dir, Mode, OFlags, ResolveFlags, openat2};
use rustix::io::Errno;

const MAX_SYMLINKS: u32 = 40;
/// The largest file read from a tree. A container's files are not trusted, and the agent
/// has to stay within its memory budget. The biggest real `dpkg/status` is a few MiB.
const MAX_FILE_BYTES: u64 = 32 << 20;
const RESOLVE: ResolveFlags = ResolveFlags::IN_ROOT.union(ResolveFlags::NO_MAGICLINKS);

/// A file tree the collectors read from: the host's `/` or a container's `/proc/<pid>/root`.
/// Every path is resolved inside the tree, so absolute symlinks and `..` never reach the host.
pub struct Root {
    base: PathBuf,
    dir: OwnedFd,
    has_openat2: bool,
}

pub struct Entry {
    pub name: OsString,
    pub is_dir: bool,
}

impl Root {
    pub fn host() -> io::Result<Root> {
        Root::at(Path::new("/"))
    }

    pub fn at(base: &Path) -> io::Result<Root> {
        let dir = rustix::fs::openat(
            CWD,
            base,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let has_openat2 = match openat2(
            &dir,
            ".",
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            RESOLVE,
        ) {
            Ok(_) => true,
            Err(Errno::NOSYS) => false,
            Err(error) => return Err(error.into()),
        };
        Ok(Root {
            base: base.to_owned(),
            dir,
            has_openat2,
        })
    }

    pub fn open(&self, path: &Path) -> io::Result<File> {
        if !self.has_openat2 {
            return self.open_fallback(path);
        }
        let fd = openat2(
            &self.dir,
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
            RESOLVE,
        )?;
        accept_only_plain(path, File::from(fd))
    }

    pub fn read_to_string(&self, path: &Path) -> io::Result<String> {
        let mut text = String::new();
        self.open(path)?.read_to_string(&mut text)?;
        Ok(text)
    }

    pub fn read_dir(&self, path: &Path) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for entry in Dir::new(self.open(path)?)? {
            let entry = entry?;
            let name = OsString::from_vec(entry.file_name().to_bytes().to_vec());
            if name != "." && name != ".." {
                entries.push(Entry {
                    name,
                    is_dir: entry.file_type() == rustix::fs::FileType::Directory,
                });
            }
        }
        Ok(entries)
    }

    pub fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        if !self.has_openat2 {
            return fs::metadata(self.resolve_fallback(path)?);
        }
        // O_PATH, so a file the agent may not read still has metadata.
        let fd = openat2(
            &self.dir,
            path,
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            RESOLVE,
        )?;
        File::from(fd).metadata()
    }

    pub fn exists(&self, path: &Path) -> bool {
        self.metadata(path).is_ok()
    }

    /// For kernels without `openat2` (before 5.6).
    pub(crate) fn open_fallback(&self, path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(
                OFlags::NONBLOCK
                    .bits()
                    .try_into()
                    .expect("flag fits in i32"),
            )
            .open(self.resolve_fallback(path)?)?;
        accept_only_plain(path, file)
    }

    // Walks the path one component at a time, so every symlink is read and re-anchored at the root
    // instead of being followed by the kernel.
    fn resolve_fallback(&self, path: &Path) -> io::Result<PathBuf> {
        let mut resolved = PathBuf::new();
        let mut pending = components_of(path);
        let mut links = 0;
        while let Some(name) = pending.pop_front() {
            if name == ".." {
                resolved.pop();
                continue;
            }
            let candidate = self.base.join(&resolved).join(&name);
            if !fs::symlink_metadata(&candidate)?.is_symlink() {
                resolved.push(name);
                continue;
            }
            links += 1;
            if links > MAX_SYMLINKS {
                return Err(Errno::LOOP.into());
            }
            let target = fs::read_link(&candidate)?;
            if target.is_absolute() {
                resolved.clear();
            }
            for component in components_of(&target).into_iter().rev() {
                pending.push_front(component);
            }
        }
        Ok(self.base.join(resolved))
    }
}

/// Directories and regular files of a sane size only. Opening is non-blocking, so a FIFO in a
/// container cannot hang the agent, and a device such as `/dev/zero` never gets read.
fn accept_only_plain(path: &Path, file: File) -> io::Result<File> {
    let metadata = file.metadata()?;
    if metadata.is_dir() {
        return Ok(file);
    }
    if !metadata.is_file() {
        return Err(io::Error::other(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(io::Error::other(format!(
            "{} is {} bytes, over the {MAX_FILE_BYTES} byte limit",
            path.display(),
            metadata.len()
        )));
    }
    Ok(file)
}

fn components_of(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some("..".into()),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    struct Fixture {
        outer: PathBuf,
        root: Root,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Best effort: a leftover temp directory must not fail the test run.
            fs::remove_dir_all(&self.outer).ok();
        }
    }

    // outer/secret.txt sits next to the root and must stay unreachable from it.
    fn fixture(name: &str) -> Fixture {
        let outer =
            std::env::temp_dir().join(format!("priscus-root-{name}-{}", std::process::id()));
        let tree = outer.join("tree");
        fs::create_dir_all(tree.join("real")).unwrap();
        fs::write(outer.join("secret.txt"), "host").unwrap();
        fs::write(tree.join("real/file.txt"), "inside").unwrap();
        fs::write(tree.join("file.txt"), "top").unwrap();
        symlink("/real/file.txt", tree.join("abs-link")).unwrap();
        symlink("/real", tree.join("dir-link")).unwrap();
        symlink("../../../secret.txt", tree.join("up-link")).unwrap();
        symlink("/loop", tree.join("loop")).unwrap();
        Fixture {
            root: Root::at(&tree).unwrap(),
            outer,
        }
    }

    // Each case runs through openat2 and through the fallback; both must agree.
    fn read_both(root: &Root, path: &str) -> [io::Result<String>; 2] {
        let read = |file: io::Result<File>| {
            let mut text = String::new();
            file?.read_to_string(&mut text)?;
            Ok(text)
        };
        [
            read(root.open(Path::new(path))),
            read(root.open_fallback(Path::new(path))),
        ]
    }

    #[test]
    fn absolute_symlinks_resolve_inside_the_root() {
        let fixture = fixture("abs");
        for path in ["/abs-link", "/dir-link/file.txt", "real/../abs-link"] {
            for text in read_both(&fixture.root, path) {
                assert_eq!(text.unwrap(), "inside", "{path}");
            }
        }
    }

    #[test]
    fn dot_dot_cannot_leave_the_root() {
        let fixture = fixture("escape");
        for path in ["/../secret.txt", "/real/../../secret.txt", "/up-link"] {
            for result in read_both(&fixture.root, path) {
                assert_eq!(
                    result.unwrap_err().kind(),
                    io::ErrorKind::NotFound,
                    "{path}"
                );
            }
        }
        for text in read_both(&fixture.root, "/../file.txt") {
            assert_eq!(text.unwrap(), "top", "`..` at the root stays at the root");
        }
    }

    #[test]
    fn symlink_loops_fail() {
        let fixture = fixture("loop");
        for result in read_both(&fixture.root, "/loop") {
            assert!(result.is_err());
        }
    }

    #[test]
    fn read_dir_and_metadata_resolve_inside_the_root() {
        let fixture = fixture("dir");
        let mut names: Vec<_> = fixture
            .root
            .read_dir(Path::new("/dir-link"))
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        names.sort();
        assert_eq!(names, [(OsString::from("file.txt"), false)]);
        assert_eq!(
            fixture.root.metadata(Path::new("/abs-link")).unwrap().len(),
            6
        );
        assert!(!fixture.root.exists(Path::new("/../secret.txt")));
    }

    #[test]
    fn a_fifo_or_an_oversized_file_is_refused_instead_of_read() {
        let fixture = fixture("hostile");
        let tree = fixture.outer.join("tree");
        rustix::fs::mknodat(
            CWD,
            tree.join("pipe"),
            rustix::fs::FileType::Fifo,
            Mode::RUSR | Mode::WUSR,
            0,
        )
        .unwrap();
        File::create(tree.join("huge"))
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        for path in ["/pipe", "/huge"] {
            let results = [
                fixture.root.open(Path::new(path)),
                fixture.root.open_fallback(Path::new(path)),
            ];
            for result in results {
                assert!(result.is_err(), "{path}");
            }
        }
        assert!(fixture.root.read_to_string(Path::new("/file.txt")).is_ok());
    }
}
