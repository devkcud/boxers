use super::Launch;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[derive(Debug, Serialize, Deserialize)]
pub struct Instance {
    pub id: String,
    pub pid: u32,
    pub runtime: Option<PathBuf>,
    pub detached: bool,
}

pub(super) struct Registration {
    dir: TempDir,
    record: File,
    control: File,
}

impl Registration {
    pub(super) fn new(dir: &Path) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("run-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(dir)?;
        let path = dir.path().join("control");
        let name = CString::new(path.as_os_str().as_bytes())?;
        if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
            return Err(io::Error::last_os_error()).context("create private instance control pipe");
        }
        let control = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)?;
        let record = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(dir.path().join("pending"))?;
        record.lock()?;
        Ok(Self {
            dir,
            record,
            control,
        })
    }

    pub(super) fn publish(&mut self, options: &Launch<'_>, pid: u32) -> Result<()> {
        let instance = Instance {
            id: options.id.to_owned(),
            pid,
            runtime: options.runtime.map(Path::to_owned),
            detached: options.detached,
        };
        serde_json::to_writer(&mut self.record, &instance)?;
        let path = self.dir.path();
        fs::rename(path.join("pending"), path.join("instance.json"))?;
        Ok(())
    }

    pub(super) fn request(&mut self) -> io::Result<Option<i32>> {
        let mut byte = [0];
        match self.control.read(&mut byte) {
            Ok(1) if byte[0] == b'K' => Ok(Some(libc::SIGKILL)),
            Ok(1) if byte[0] == b'T' => Ok(Some(libc::SIGTERM)),
            Ok(_) => Ok(None),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}

fn active(record: &File) -> Result<bool> {
    match record.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn collect(
    dir: &Path,
    id: Option<&str>,
    mut visit: impl FnMut(Instance, File, PathBuf) -> Result<()>,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_name().as_bytes().starts_with(b"run-") || !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path.join("instance.json"));
        let record = match file {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if !active(&record)? {
            continue;
        }
        let instance: Instance =
            serde_json::from_reader(&record).context("invalid active instance metadata")?;
        if id.is_none_or(|id| instance.id == id) {
            visit(instance, record, path.join("control"))?;
        }
    }
    Ok(())
}

pub fn list(dir: &Path, id: Option<&str>) -> Result<Vec<Instance>> {
    let mut entries = Vec::new();
    collect(dir, id, |instance, _, _| {
        entries.push(instance);
        Ok(())
    })?;
    entries.sort_by_key(|instance| instance.pid);
    Ok(entries)
}

pub fn stop(dir: &Path, id: &str, force: bool) -> Result<usize> {
    let mut pending = Vec::new();
    collect(dir, Some(id), |_, record, path| {
        let send = || -> io::Result<()> {
            let mut pipe = OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(path)?;
            if !pipe.metadata()?.file_type().is_fifo() {
                return Err(io::Error::other("invalid instance pipe"));
            }
            pipe.write_all(if force { b"K" } else { b"T" })
        };
        match send() {
            Ok(()) => pending.push(record),
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(libc::ENXIO | libc::ENOENT | libc::EPIPE)
                ) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(())
    })?;
    let start = Instant::now();
    for record in &pending {
        while active(record)? {
            ensure!(
                start.elapsed() < Duration::from_secs(8),
                "Boxers supervisor did not exit within 8 seconds"
            );
            sleep(Duration::from_millis(20));
        }
    }
    Ok(pending.len())
}
