use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::downloads::{checksum, extract, fetch, verified};

const API: &str = "https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases";
const RELEASES: &str = "https://github.com/GloriousEggroll/proton-ge-custom/releases/download";
const ARCH: &str = env::consts::ARCH;

#[derive(Debug, Serialize)]
pub struct Runtime {
    pub version: String,
    pub path: PathBuf,
    pub managed: bool,
}

fn tag(name: &str) -> Option<(u32, u32)> {
    let (major, minor) = name.strip_prefix("GE-Proton")?.split_once('-')?;
    let pair = (major.parse().ok()?, minor.parse().ok()?);
    (format!("GE-Proton{}-{}", pair.0, pair.1) == name).then_some(pair)
}

pub fn valid_version(name: &str) -> bool {
    if name.chars().any(char::is_control) {
        return false;
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return path.file_name().is_some() && !path.components().any(|c| c == Component::ParentDir);
    }
    name == "GE-Proton"
        || tag(name).is_some()
        || ((name.starts_with("UMU-Proton") || name.starts_with("Proton "))
            && name.len() <= 128
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" _.-".contains(&c)))
}

fn usable(dir: &Path) -> bool {
    dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        && dir
            .join("proton")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        && dir
            .join("toolmanifest.vdf")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
}

fn scan(root: &Path, managed: bool, list: &mut Vec<Runtime>) -> Result<()> {
    for item in fs::read_dir(root)? {
        let item = item?;
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        let version = if managed {
            if tag(&name).is_none() {
                continue;
            }
            name.as_str()
        } else {
            name.strip_suffix(&format!("-{ARCH}")).unwrap_or(&name)
        };
        let path = item.path();
        if version != "GE-Proton" && valid_version(version) && usable(&path) {
            list.push(Runtime {
                version: version.to_owned(),
                path,
                managed,
            });
        }
    }
    Ok(())
}

pub fn installed(root: &Path) -> Result<Vec<Runtime>> {
    let mut list = Vec::new();
    scan(root, true, &mut list)?;
    if let Some(home) = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        let data = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        let mut seen = std::collections::HashSet::new();
        for path in [
            data.join("compatibilitytools.d"),
            data.join("umu/compatibilitytools.d"),
            data.join("Steam/compatibilitytools.d"),
            data.join("Steam/steamapps/common"),
            home.join(".steam/root/compatibilitytools.d"),
            home.join(".var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d"),
        ] {
            if let Ok(dir) = path.canonicalize()
                && seen.insert(dir.clone())
                && dir.is_dir()
            {
                let _ = scan(&dir, false, &mut list);
            }
        }
    }
    list.sort_by_key(|r| std::cmp::Reverse((r.managed, tag(&r.version))));
    Ok(list)
}

pub fn resolve(root: &Path, version: &str) -> Result<PathBuf> {
    ensure!(
        valid_version(version),
        "invalid Proton version, use an exact release tag or absolute directory"
    );
    let path = Path::new(version);
    if path.is_absolute() {
        ensure!(
            usable(path) && path.canonicalize()? == path,
            "custom Proton requires a real directory with executable proton and toolmanifest.vdf"
        );
        return Ok(path.to_owned());
    }
    installed(root)?
        .into_iter()
        .find(|r| (version == "GE-Proton" && r.managed) || r.version == version)
        .map(|r| r.path)
        .context("Proton unavailable, run boxers runtime list or boxers runtime install ge-proton")
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

impl Release {
    fn package(&self) -> Result<String> {
        let version = &self.tag_name;
        ensure!(
            !self.prerelease && !self.draft && tag(version).is_some(),
            "unsupported GE-Proton release"
        );
        ensure!(
            matches!(ARCH, "x86_64" | "aarch64"),
            "unsupported GE-Proton architecture"
        );
        let named = |name: &str| self.assets.iter().any(|a| a.name == name);
        let mut package = format!("{version}-{ARCH}");
        if ARCH == "x86_64" && !named(&format!("{package}.tar.gz")) {
            package = version.clone();
        }
        ensure!(
            named(&format!("{package}.tar.gz")) && named(&format!("{package}.sha512sum")),
            "missing {ARCH} archive or upstream SHA-512 checksum"
        );
        for asset in &self.assets {
            ensure!(
                ![".sig", ".asc", ".minisig", ".sigstore"]
                    .iter()
                    .any(|ext| asset.name.ends_with(ext)),
                "release contains a detached signature without a configured publisher trust key, refusing installation"
            );
        }
        Ok(package)
    }
}

pub fn available() -> Result<Vec<String>> {
    let releases: Vec<Release> = serde_json::from_slice(&fetch(&format!("{API}?per_page=100"))?)?;
    Ok(releases
        .into_iter()
        .filter(|r| r.package().is_ok())
        .map(|r| r.tag_name)
        .collect())
}

pub fn install(root: &Path, cache: &Path, version: Option<&str>, quiet: bool) -> Result<String> {
    let url = match version {
        Some(v) if tag(v).is_some() => {
            if usable(&root.join(v)) {
                return Ok(v.to_owned());
            }
            format!("{API}/tags/{v}")
        }
        Some(_) => bail!("use an exact tag from boxers runtime available"),
        None => format!("{API}/latest"),
    };
    let release: Release = serde_json::from_slice(&fetch(&url)?)?;
    let package = release.package()?;
    let version = match version {
        Some(v) if v != release.tag_name => bail!("unexpected upstream release tag"),
        _ => release.tag_name,
    };
    let dest = root.join(&version);
    if usable(&dest) {
        return Ok(version);
    }
    ensure!(
        dest.symlink_metadata().is_err(),
        "runtime destination already exists, inspect it before retrying"
    );
    let base = format!("{RELEASES}/{version}");
    let archive = format!("{package}.tar.gz");
    let manifest = fetch(&format!("{base}/{package}.sha512sum"))?;
    let sha = checksum(&manifest, &archive)?;
    ensure!(sha.len() == 128, "expected GE-Proton SHA-512 checksum");
    let file = verified(&format!("{base}/{archive}"), cache, &sha, quiet)?;
    if !quiet {
        eprintln!("Verified {version} SHA-512 checksum. Extracting…");
    }
    let stage = tempfile::tempdir_in(root)?;
    let dir = extract(&file, &stage, &package)?;
    ensure!(usable(&dir), "archive lacks a usable Proton runtime");
    fs::rename(dir, dest)?;
    Ok(version)
}

pub fn remove(root: &Path, version: &str) -> Result<()> {
    ensure!(
        tag(version).is_some(),
        "only exact managed GE-Proton versions can be removed"
    );
    let dir = root.join(version);
    ensure!(usable(&dir), "no such managed runtime");
    let _guard = crate::platform::lease(&dir, false)?;
    let stage = tempfile::tempdir_in(root)?;
    fs::rename(dir, stage.path().join("removed"))?;
    stage.close()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn fixture(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        let bin = dir.join("proton");
        fs::write(&bin, "").unwrap();
        fs::set_permissions(bin, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.join("toolmanifest.vdf"), "").unwrap();
        dir
    }

    #[test]
    fn versions_are_exact_and_numeric() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let old = fixture(root, "GE-Proton11-9");
        let new = fixture(root, "GE-Proton11-10");
        assert_eq!(resolve(root, "GE-Proton").unwrap(), new);
        assert_eq!(resolve(root, "GE-Proton11-9").unwrap(), old);
        assert_eq!(resolve(root, old.to_str().unwrap()).unwrap(), old);
        for invalid in ["GE-Proton11-9/..", "../other", "GE-Protonx-3", "/tmp/../"] {
            assert!(!valid_version(invalid));
        }
        remove(root, "GE-Proton11-10").unwrap();
        assert_eq!(resolve(root, "GE-Proton").unwrap(), old);
    }

    #[test]
    fn removing_a_version_cannot_delete_external_files() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let dir = fixture(other.path(), "external");
        symlink(&dir, root.path().join("GE-Proton1-1")).unwrap();
        assert!(remove(root.path(), "GE-Proton1-1").is_err());
        assert!(remove(root.path(), dir.to_str().unwrap()).is_err());
        let managed = fixture(root.path(), "GE-Proton1-2");
        symlink(&dir, managed.join("link")).unwrap();
        remove(root.path(), "GE-Proton1-2").unwrap();
        assert!(!managed.exists());
        assert!(usable(&dir));
    }

    #[test]
    fn only_compatible_archives_with_matching_checksum_assets_are_selected() {
        let stem = format!("GE-Proton11-20-{ARCH}");
        let mut release = Release {
            tag_name: "GE-Proton11-20".into(),
            prerelease: false,
            draft: false,
            assets: vec![Asset {
                name: format!("{stem}.tar.gz"),
            }],
        };
        assert!(release.package().is_err());
        release.assets.push(Asset {
            name: format!("{stem}.sha512sum"),
        });
        if matches!(ARCH, "x86_64" | "aarch64") {
            assert_eq!(release.package().unwrap(), stem);
        }
        release.assets.push(Asset {
            name: format!("{stem}.tar.gz.asc"),
        });
        assert!(release.package().is_err());
        release.tag_name = "../bad".into();
        assert!(release.package().is_err());
    }
}
