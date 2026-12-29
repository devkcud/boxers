use std::ffi::{CStr, OsStr, c_char, c_int, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::ptr;

use anyhow::{Result, bail, ensure};
use tempfile::TempDir;

type Handle = *mut c_void;

#[link(name = "archive")]
unsafe extern "C" {
    fn archive_read_new() -> Handle;
    fn archive_read_free(handle: Handle) -> c_int;
    fn archive_read_support_filter_gzip(handle: Handle) -> c_int;
    fn archive_read_support_filter_xz(handle: Handle) -> c_int;
    fn archive_read_support_format_tar(handle: Handle) -> c_int;
    fn archive_read_open_fd(handle: Handle, fd: c_int, size: usize) -> c_int;
    fn archive_read_next_header(handle: Handle, entry: *mut Handle) -> c_int;
    fn archive_read_data(handle: Handle, buf: *mut u8, size: usize) -> isize;
    fn archive_entry_pathname(entry: Handle) -> *const c_char;
    fn archive_entry_filetype(entry: Handle) -> libc::mode_t;
    fn archive_entry_perm(entry: Handle) -> libc::mode_t;
    fn archive_entry_size(entry: Handle) -> i64;
    fn archive_entry_symlink(entry: Handle) -> *const c_char;
    fn archive_entry_hardlink(entry: Handle) -> *const c_char;
}

struct Archive(Handle);

impl Drop for Archive {
    fn drop(&mut self) {
        unsafe {
            archive_read_free(self.0);
        }
    }
}

struct Entry {
    path: PathBuf,
    kind: libc::mode_t,
    mode: libc::mode_t,
    size: u64,
    link: Option<PathBuf>,
    hard: Option<PathBuf>,
}

unsafe fn name(raw: *const c_char) -> Option<PathBuf> {
    if raw.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(raw) }.to_bytes();
    Some(PathBuf::from(OsStr::from_bytes(bytes)))
}

impl Archive {
    fn open(mut file: &File) -> Result<Self> {
        file.rewind()?;
        let handle = unsafe { archive_read_new() };
        ensure!(!handle.is_null(), "cannot allocate archive reader");
        let reader = Self(handle);
        unsafe {
            ensure!(
                archive_read_support_format_tar(handle) == 0
                    && archive_read_support_filter_gzip(handle) == 0
                    && archive_read_support_filter_xz(handle) == 0,
                "libarchive requires built-in tar, gzip and xz support"
            );
            ensure!(
                archive_read_open_fd(handle, file.as_raw_fd(), 65536) == 0,
                "invalid runtime archive"
            );
        }
        Ok(reader)
    }

    fn next(&self) -> Result<Option<Entry>> {
        let mut e = ptr::null_mut();
        unsafe {
            match archive_read_next_header(self.0, &mut e) {
                1 => Ok(None),
                0 if !e.is_null() => Ok(Some(Entry {
                    path: name(archive_entry_pathname(e))
                        .ok_or_else(|| anyhow::anyhow!("missing archive entry path"))?,
                    mode: archive_entry_perm(e),
                    kind: archive_entry_filetype(e),
                    size: archive_entry_size(e).try_into()?,
                    link: name(archive_entry_symlink(e)),
                    hard: name(archive_entry_hardlink(e)),
                })),
                _ => bail!("invalid runtime archive entry"),
            }
        }
    }

    fn copy(&self, mut file: File, mut remaining: u64) -> Result<()> {
        let mut buf = [0; 65536];
        loop {
            let n = unsafe { archive_read_data(self.0, buf.as_mut_ptr(), buf.len()) };
            ensure!(n >= 0 && n as u64 <= remaining, "corrupt runtime data");
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n as usize])?;
            remaining -= n as u64;
        }
        ensure!(remaining == 0, "truncated runtime data");
        Ok(())
    }
}

fn relative(path: &Path, root: &str) -> Result<PathBuf> {
    let path = path.strip_prefix(".").unwrap_or(path);
    ensure!(
        path.starts_with(root)
            && path.as_os_str().len() <= 4096
            && path.components().count() <= 64
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "archive entry outside expected directory {root}"
    );
    Ok(path.to_owned())
}

fn check_link(target: &Path, depth: usize) -> Result<()> {
    ensure!(
        !target.as_os_str().is_empty() && target.as_os_str().len() <= 4096,
        "invalid symlink target"
    );
    let mut parents = 0;
    let mut descend = false;
    for part in target.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(_) => descend = true,
            Component::ParentDir if !descend && parents < depth => parents += 1,
            _ => bail!("archive symlink can escape runtime"),
        }
    }
    Ok(())
}

pub(crate) fn extract(file: &File, stage: &TempDir, root: &str) -> Result<PathBuf> {
    ensure!(
        Path::new(root).file_name() == Some(OsStr::new(root)),
        "invalid runtime directory name"
    );
    ensure!(
        stage.path().read_dir()?.next().is_none(),
        "runtime staging directory must be empty"
    );
    let reader = Archive::open(file)?;
    let mut links = Vec::new();
    let mut remaining = 12u64 << 30;
    let mut entries = 0;
    while let Some(entry) = reader.next()? {
        entries += 1;
        ensure!(
            entries <= 200_000 && entry.size <= remaining,
            "runtime archive exceeds extraction limits"
        );
        remaining -= entry.size;
        let path = relative(&entry.path, root)?;
        let dest = stage.path().join(&path);
        fs::create_dir_all(dest.parent().unwrap())?;
        if let Some(hard) = entry.hard {
            let source = stage.path().join(relative(&hard, root)?);
            ensure!(
                source.symlink_metadata()?.is_file() && entry.size == 0,
                "invalid archive hard link"
            );
            fs::hard_link(source, dest)?;
            continue;
        }
        match entry.kind {
            libc::S_IFDIR => fs::create_dir_all(&dest)?,
            libc::S_IFREG => {
                let mode = if entry.mode & 0o111 != 0 {
                    0o755
                } else {
                    0o644
                };
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(&dest)?;
                reader.copy(file, entry.size)?;
            }
            libc::S_IFLNK => {
                let target = entry
                    .link
                    .ok_or_else(|| anyhow::anyhow!("missing symlink target"))?;
                let depth = path.components().count();
                ensure!(depth >= 2, "runtime directory cannot be a link");
                check_link(&target, depth - 2)?;
                links.push((target, dest));
            }
            _ => bail!("archive contains a special file"),
        }
    }
    // All parents are real directories before the first symlink is created.
    for (target, dest) in links {
        symlink(target, dest)?;
    }
    let dir = stage.path().join(root);
    ensure!(dir.is_dir(), "missing runtime tree");
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use tempfile::{tempdir, tempfile};

    fn archive(items: &[(&str, u8, &str)]) -> File {
        let mut file = tempfile().unwrap();
        for (path, kind, target) in items {
            let mut header = [0u8; 512];
            header[..path.len()].copy_from_slice(path.as_bytes());
            header[100..107].copy_from_slice(b"0004755");
            header[124..135].copy_from_slice(if *kind == b'0' {
                b"00000000001"
            } else {
                b"00000000000"
            });
            header[148..156].fill(b' ');
            header[156] = *kind;
            header[157..157 + target.len()].copy_from_slice(target.as_bytes());
            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");
            let sum: usize = header.iter().map(|b| *b as usize).sum();
            header[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
            header[154] = 0;
            file.write_all(&header).unwrap();
            if *kind == b'0' {
                file.write_all(&[1; 512]).unwrap();
            }
        }
        file.write_all(&[0; 1024]).unwrap();
        file
    }

    #[test]
    fn regular_files_and_internal_links_work() {
        let file = archive(&[
            ("./release/bin/link", b'2', "../proton"),
            ("release/proton", b'0', ""),
            ("release/hard", b'1', "release/proton"),
        ]);
        let stage = tempdir().unwrap();
        let dir = extract(&file, &stage, "release").unwrap();
        assert_eq!(fs::read(dir.join("bin/link")).unwrap(), [1]);
        let meta = fs::metadata(dir.join("hard")).unwrap();
        assert_eq!(meta.nlink(), 2);
        assert_eq!(meta.mode() & 0o7000, 0);
    }

    #[test]
    fn traversal_links_devices_and_collisions_are_rejected() {
        let base = tempdir().unwrap();
        let sentinel = base.path().join("sentinel");
        fs::write(&sentinel, "private").unwrap();
        for items in [
            vec![("release/../../sentinel", b'0', "")],
            vec![(sentinel.to_str().unwrap(), b'0', "")],
            vec![("release/x", b'1', "release/../../sentinel")],
            vec![("release/x", b'2', "/etc/passwd")],
            vec![("release/x", b'2', "..")],
            vec![("release/x", b'2', "y/../..")],
            vec![("release/y", b'2', "."), ("release/y/proton", b'0', "")],
            vec![("release/x", b'3', "")],
            vec![("release/x", b'0', ""), ("release/x", b'0', "")],
            vec![("release", b'2', ".")],
        ] {
            let stage = tempfile::tempdir_in(base.path()).unwrap();
            assert!(
                extract(&archive(&items), &stage, "release").is_err(),
                "{items:?}"
            );
            assert_eq!(fs::read_to_string(&sentinel).unwrap(), "private");
        }
    }
}
