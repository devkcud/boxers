use crate::{
    error::Error,
    platform::{Paths, pin},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    ReadOnly,
    ReadWrite,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub access: Access,
}

pub fn clean(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
            && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str(),
        Error::Path(path.into())
    );
    Ok(())
}

pub fn source(paths: &Paths, path: &Path) -> Result<()> {
    clean(path)?;
    ensure!(
        path.components().count() >= 3 && !paths.home.starts_with(path),
        Error::Path(path.into())
    );
    for reserved in [
        "/proc", "/dev", "/sys", "/run", "/var/run", "/etc", "/boot", "/root", "/usr",
    ] {
        ensure!(!path.starts_with(reserved), Error::Path(path.into()));
    }
    for reserved in [
        &paths.data,
        &paths.state,
        &paths.config,
        &paths.cache,
        &paths.run,
        &paths.desktop,
    ] {
        ensure!(
            !reserved.starts_with(path) && !path.starts_with(reserved),
            Error::Path(path.into())
        );
    }
    Ok(())
}

pub fn validate(mounts: &[Mount]) -> Result<()> {
    for (i, m) in mounts.iter().enumerate() {
        clean(&m.source)?;
        clean(&m.destination)?;
        ensure!(
            m.destination.starts_with("/mnt")
                && m.destination.components().count() == 3
                && !mounts[..i]
                    .iter()
                    .any(|other| other.destination == m.destination || other.source == m.source),
            Error::Path(m.destination.clone())
        );
    }
    Ok(())
}

pub fn grant(paths: &Paths, mounts: &mut Vec<Mount>, m: Mount) -> Result<()> {
    source(paths, &m.source)?;
    let meta = pin(&m.source)?.metadata()?;
    ensure!(meta.is_file() || meta.is_dir(), Error::Path(m.source));
    let mut next = mounts.clone();
    next.push(m);
    validate(&next)?;
    *mounts = next;
    Ok(())
}
