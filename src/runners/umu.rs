use super::proton::{self, Runtime};
use crate::{downloads, platform};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

const BASE: &str = "/opt/umu-data";
const PROTON: &str = "/opt/proton";
const COMPONENTS: &[&str] = &[
    "toolmanifest.vdf",
    "_v2-entry-point",
    "VERSIONS.txt",
    "mtree.txt.gz",
    "run",
    "pressure-vessel",
];

pub struct Plan {
    pub command: Vec<OsString>,
    pub env: BTreeMap<String, String>,
    pub mounts: Vec<(PathBuf, PathBuf)>,
    pub lock: PathBuf,
}

struct Image {
    path: PathBuf,
    platform: String,
    version: String,
}

fn version(value: &str) -> Result<&str> {
    let value = value.trim();
    ensure!(
        value.len() <= 64
            && value.contains('.')
            && value
                .split('.')
                .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())),
        "invalid Steam Linux Runtime image version"
    );
    Ok(value)
}

fn inspect(root: &Path, rt: Runtime) -> Result<Image> {
    let manifest = proton::metadata(&root.join("VERSIONS.txt"))?;
    let entry = |name: &str| -> Result<String> {
        let value = manifest
            .lines()
            .find_map(|line| {
                let mut fields = line.split_ascii_whitespace();
                (fields.next()? == name).then(|| fields.next()).flatten()
            })
            .context("incomplete Steam Linux Runtime version manifest")?;
        Ok(version(value)?.to_string())
    };
    let platform = format!("{}_platform_{}", rt.name, entry(rt.name)?);
    for name in COMPONENTS {
        let m = platform::pin(&root.join(name))?.metadata()?;
        ensure!(
            if *name == "pressure-vessel" {
                m.is_dir()
            } else {
                m.is_file()
            },
            "invalid Steam Linux Runtime component {name}"
        );
    }
    for name in [
        "pressure-vessel/bin/pressure-vessel-wrap",
        "pressure-vessel/bin/pv-verify",
    ] {
        ensure!(
            platform::pin(&root.join(name))?.metadata()?.is_file(),
            "missing {name}"
        );
    }
    for name in ["usr-mtree.txt.gz", "files/.ref"] {
        ensure!(
            platform::pin(&root.join(&platform).join(name))?
                .metadata()?
                .is_file(),
            "missing {name} in {platform}"
        );
    }
    Ok(Image {
        path: root.to_owned(),
        platform,
        version: entry("depot")?,
    })
}

fn locate(rt: Runtime, managed: &Path) -> Result<Option<Image>> {
    let index = managed.join(format!("{}.current", rt.branch));
    if index.try_exists()? {
        let value = proton::metadata(&index)?;
        let build = version(&value)?;
        let dir = managed.join(format!("{}-{build}", rt.branch));
        let image = inspect(&dir, rt)
            .context("invalid managed Steam Linux Runtime, run boxers runtime update")?;
        ensure!(
            image.version == build,
            "Steam Linux Runtime version differs from its index"
        );
        return Ok(Some(image));
    }
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    if let Some(data) = data {
        for path in [
            data.join("umu").join(rt.branch),
            data.join("Steam/steamapps/common").join(rt.archive),
        ] {
            if let Ok(image) = inspect(&path, rt) {
                return Ok(Some(image));
            }
        }
    }
    Ok(None)
}

fn required(rt: Runtime, managed: &Path) -> Result<Image> {
    locate(rt, managed)?.with_context(|| format!(
        "missing {} ({}), run boxers runtime install ge-proton <version> or prepare this runtime in UMU's XDG data directory",
        rt.branch, rt.name
    ))
}

pub fn find(proton: &Path, managed: &Path) -> Result<PathBuf> {
    Ok(required(proton::runtime(proton)?, managed)?.path)
}

pub fn prepare(proton: &Path, managed: &Path, cache: &Path, quiet: bool) -> Result<PathBuf> {
    if let Some(image) = locate(proton::runtime(proton)?, managed)? {
        return Ok(image.path);
    }
    update(proton, managed, cache, quiet)
}

pub fn update(proton: &Path, managed: &Path, cache: &Path, quiet: bool) -> Result<PathBuf> {
    let rt = proton::runtime(proton)?;
    let base = format!("https://repo.steampowered.com/{}/images", rt.branch);
    let latest = downloads::fetch(&format!("{base}/latest-public-beta.txt"))?;
    let build = version(std::str::from_utf8(&latest)?)?;
    if let Ok(Some(image)) = locate(rt, managed)
        && image.version == build
    {
        return Ok(image.path);
    }
    let dest = managed.join(format!("{}-{build}", rt.branch));
    if !dest.try_exists()? {
        let name = format!("{}.tar.xz", rt.archive);
        let sums = downloads::fetch(&format!("{base}/{build}/SHA256SUMS"))?;
        let sha = downloads::checksum(&sums, &name)?;
        ensure!(sha.len() == 64, "missing Valve SHA-256 checksum");
        let archive = downloads::verified(&format!("{base}/{build}/{name}"), cache, &sha, quiet)?;
        let stage = tempfile::tempdir_in(managed)?;
        let dir = downloads::extract(&archive, &stage, rt.archive)?;
        ensure!(
            inspect(&dir, rt)?.version == build,
            "unexpected Valve archive version"
        );
        fs::rename(dir, &dest)?;
    }
    ensure!(
        inspect(&dest, rt)?.version == build,
        "unexpected local Steam Linux Runtime version"
    );
    platform::atomic(
        &managed.join(format!("{}.current", rt.branch)),
        build.as_bytes(),
    )?;
    Ok(dest)
}

pub fn plan(proton: &Path, managed: &Path, command: Vec<OsString>) -> Result<Plan> {
    let launcher = platform::binary("umu-run")?;
    let rt = proton::runtime(proton)?;
    let image = required(rt, managed)?;
    build(launcher, proton, rt, image, command)
}

fn build(
    launcher: PathBuf,
    proton: &Path,
    rt: Runtime,
    image: Image,
    mut command: Vec<OsString>,
) -> Result<Plan> {
    let exe = command.first().context("missing UMU executable")?;
    let name = exe.to_str().unwrap_or_default();
    let utility = name.strip_suffix(".exe").unwrap_or(name);
    let windows = matches!(
        exe.as_encoded_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
    );
    ensure!(
        Path::new(exe).is_absolute()
            || windows
            || matches!(
                utility,
                "winecfg" | "cmd" | "explorer" | "regedit" | "winetricks" | "msiexec" | "wineboot"
            ),
        "expected absolute or Windows executable path or utility"
    );
    let base = Path::new(BASE).join("umu").join(rt.branch);
    let mut mounts = vec![(proton.to_owned(), PathBuf::from(PROTON))];
    for name in COMPONENTS.iter().copied().chain([image.platform.as_str()]) {
        mounts.push((image.path.join(name), base.join(name)));
    }
    let lock = base.join(image.platform).join("files/.ref");
    let env = [
        ("PROTONPATH", PROTON),
        ("WINEPREFIX", "/prefix"),
        ("GAMEID", "0"),
        ("STORE", ""),
        ("PROTON_VERB", "waitforexitandrun"),
        ("UMU_FOLDERS_PATH", BASE),
        ("UMU_RUNTIME_UPDATE", "0"),
        ("UMU_HTTP_RETRIES", "0"),
        ("PRESSURE_VESSEL_SYSTEMD_SCOPE", "0"),
        (
            "PRESSURE_VESSEL_FILESYSTEMS_RW",
            "/prefix:/applications:/mnt:/data:/cache",
        ),
        (
            "PRESSURE_VESSEL_FILESYSTEMS_RO",
            "/input:/opt/umu-data:/opt/proton",
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    command.insert(0, launcher.into_os_string());
    Ok(Plan {
        command,
        env,
        mounts,
        lock,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{ffi::OsStringExt, fs::symlink};

    const RT: Runtime = Runtime {
        name: "steamrt4",
        branch: "steamrt4",
        archive: "SteamLinuxRuntime_4",
    };

    fn fixture(root: &Path) -> Result<PathBuf> {
        let image = root.join("steamrt4-4.0.1");
        let platform = image.join("steamrt4_platform_4.0.1");
        fs::create_dir_all(image.join("pressure-vessel/bin"))?;
        fs::create_dir_all(platform.join("files"))?;
        for file in [
            "run",
            "toolmanifest.vdf",
            "_v2-entry-point",
            "mtree.txt.gz",
            "pressure-vessel/bin/pressure-vessel-wrap",
            "pressure-vessel/bin/pv-verify",
        ] {
            fs::write(image.join(file), "")?;
        }
        fs::write(root.join("steamrt4.current"), "4.0.1")?;
        fs::write(
            image.join("VERSIONS.txt"),
            "depot\t4.0.1\nsteamrt4\t4.0.1\n",
        )?;
        fs::write(platform.join("usr-mtree.txt.gz"), "")?;
        fs::write(platform.join("files/.ref"), "")?;
        Ok(platform)
    }

    #[test]
    fn image_lookup_never_accepts_untrusted_paths() -> Result<()> {
        let d = tempfile::tempdir()?;
        let platform = fixture(d.path())?;
        assert!(required(RT, d.path()).is_ok());
        fs::remove_file(platform.join("files/.ref"))?;
        symlink("/etc/passwd", platform.join("files/.ref"))?;
        assert!(required(RT, d.path()).is_err());
        for invalid in [
            ".",
            "4.0/../../prefix",
            "4.0.1?token",
            "4..0",
            "",
            "4.0\n5.0",
        ] {
            fs::write(d.path().join("steamrt4.current"), invalid)?;
            assert!(required(RT, d.path()).is_err());
        }
        Ok(())
    }

    #[test]
    fn readonly_runtime_and_private_lock_preserve_umu_arguments() -> Result<()> {
        let d = tempfile::tempdir()?;
        fixture(d.path())?;
        let proton = d.path().join("GE Proton");
        let launcher = PathBuf::from("/usr/bin/umu-run");
        let args = vec![
            OsString::from(r"C:\My Game\game.exe"),
            "é \"two\"".into(),
            OsString::from_vec(vec![0xff]),
        ];
        let p = build(
            launcher.clone(),
            &proton,
            RT,
            required(RT, d.path())?,
            args.clone(),
        )?;
        assert_eq!(p.command[0], launcher);
        assert_eq!(p.command[1..], args);
        assert_eq!(p.env["UMU_RUNTIME_UPDATE"], "0");
        assert_eq!(p.env["WINEPREFIX"], "/prefix");
        assert_eq!(p.env["PROTONPATH"], "/opt/proton");
        assert_eq!(
            p.lock,
            Path::new("/opt/umu-data/umu/steamrt4/steamrt4_platform_4.0.1/files/.ref")
        );
        assert!(p.mounts.contains(&(proton.clone(), "/opt/proton".into())));
        assert!(
            !p.mounts
                .iter()
                .any(|(src, _)| src == d.path() || src.ends_with("var"))
        );
        for invalid in ["--config", "run", "destroyprefix", "../fake.exe"] {
            assert!(
                build(
                    launcher.clone(),
                    &proton,
                    RT,
                    required(RT, d.path())?,
                    vec![invalid.into()]
                )
                .is_err()
            );
        }
        Ok(())
    }
}
