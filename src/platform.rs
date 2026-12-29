use crate::error::Error;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    ffi::CString,
    fs::{self, DirBuilder, File, OpenOptions},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::FromRawFd,
    },
    path::{Path, PathBuf},
};

pub fn uid() -> u32 {
    unsafe { libc::geteuid() }
}

pub fn binary(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.contains('/') && !name.is_empty(),
        "invalid program name"
    );
    ["/usr/bin", "/bin"]
        .into_iter()
        .map(|p| Path::new(p).join(name))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        })
        .ok_or_else(|| Error::Program(name.into()).into())
}

pub fn pin(path: &Path) -> Result<File> {
    ensure!(path.is_absolute(), Error::Path(path.into()));
    let name = CString::new(path.as_os_str().as_bytes())?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_CLOEXEC | libc::O_PATH) as u64;
    how.resolve = libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            libc::AT_FDCWD,
            name.as_ptr(),
            &how,
            std::mem::size_of_val(&how),
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("cannot pin {path:?} (requires openat2 and no symlinks)"));
    }
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

pub fn lease(path: &Path, shared: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    if shared {
        file.try_lock_shared()
    } else {
        file.try_lock()
    }
    .with_context(|| format!("directory is in use: {path:?}"))?;
    Ok(file)
}

pub fn private(path: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("creating {path:?}"))?;
    let meta = pin(path)?.metadata()?;
    ensure!(
        meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o077 == 0,
        "expected a private directory owned by this user with mode 0700: {path:?}"
    );
    Ok(())
}

pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("missing parent directory")?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    f.write_all(data)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub run: PathBuf,
    pub desktop: PathBuf,
}

impl Paths {
    pub fn discover() -> Result<Self> {
        let home = PathBuf::from(env::var_os("HOME").context("set HOME")?);
        ensure!(
            home.is_absolute() && home.parent().is_some(),
            "invalid HOME"
        );
        let base = |key: &str, fallback: &str| {
            env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
        };
        let data = base("XDG_DATA_HOME", ".local/share");
        let paths = Self {
            config: base("XDG_CONFIG_HOME", ".config").join("boxers"),
            data: data.join("boxers"),
            desktop: data.join("applications"),
            state: base("XDG_STATE_HOME", ".local/state").join("boxers"),
            cache: base("XDG_CACHE_HOME", ".cache").join("boxers"),
            run: base("XDG_RUNTIME_DIR", &format!("/run/user/{}", uid())).join("boxers"),
            home,
        };
        paths.init()?;
        Ok(paths)
    }
    pub fn init(&self) -> Result<()> {
        for path in [
            &self.data,
            &self.config,
            &self.cache,
            &self.run,
            &self.state,
            &self.desktop,
        ] {
            crate::permissions::clean(path)?;
            ensure!(
                !path.starts_with(self.boxes()),
                "XDG storage overlaps a box: {path:?}"
            );
        }
        for path in [
            &self.config,
            &self.data,
            &self.state,
            &self.cache,
            &self.run,
            &self.boxes(),
            &self.proton(),
            &self.steam(),
            &self.logs(),
            &self.downloads(),
            &self.instances(),
            &self.run.join("locks"),
        ] {
            private(path)?;
        }
        Ok(())
    }
    pub fn lock(&self) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.data.join("catalog.lock"))?;
        file.lock()?;
        Ok(file)
    }
    pub fn global(&self) -> PathBuf {
        self.config.join("config.toml")
    }
    pub fn boxes(&self) -> PathBuf {
        self.data.join("boxes")
    }
    pub fn proton(&self) -> PathBuf {
        self.data.join("runtimes/proton")
    }
    pub fn steam(&self) -> PathBuf {
        self.data.join("runtimes/steam-linux-runtime")
    }
    pub fn logs(&self) -> PathBuf {
        self.state.join("logs")
    }
    pub fn downloads(&self) -> PathBuf {
        self.cache.join("downloads")
    }
    pub fn instances(&self) -> PathBuf {
        self.run.join("instances")
    }
}
