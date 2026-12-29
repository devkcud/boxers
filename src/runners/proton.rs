use crate::platform::pin;
use anyhow::{Context, Result, bail, ensure};
use std::{fs::File, io::Read, os::fd::AsRawFd, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Runtime {
    pub(super) branch: &'static str,
    pub(super) name: &'static str,
    pub(super) archive: &'static str,
}

pub(super) fn metadata(path: &Path) -> Result<String> {
    let fd = pin(path)?;
    ensure!(
        fd.metadata()?.is_file(),
        "invalid runtime metadata at {path:?}"
    );
    let mut value = String::new();
    File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?
        .take(65537)
        .read_to_string(&mut value)?;
    ensure!(value.len() <= 65536, "oversized runtime metadata");
    Ok(value)
}

fn app_id(manifest: &str) -> Result<&str> {
    let mut ids = manifest.lines().filter_map(|line| {
        line.trim()
            .strip_prefix("\"require_tool_appid\"")
            .map(|v| v.trim().trim_matches('"'))
    });
    let id = ids
        .next()
        .context("Proton manifest must specify require_tool_appid")?;
    ensure!(ids.next().is_none(), "ambiguous Proton runtime requirement");
    Ok(id)
}

pub(super) fn runtime(proton: &Path) -> Result<Runtime> {
    let manifest = metadata(&proton.join("toolmanifest.vdf"))?;
    let (branch, name, archive) = match app_id(&manifest)? {
        "1391110" => ("steamrt2", "soldier", "SteamLinuxRuntime_soldier"),
        "1628350" => ("steamrt3", "sniper", "SteamLinuxRuntime_sniper"),
        "4183110" => ("steamrt4", "steamrt4", "SteamLinuxRuntime_4"),
        other => bail!("unsupported Steam Linux Runtime app ID {other:?}"),
    };
    Ok(Runtime {
        branch,
        name,
        archive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_one_known_runtime() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("toolmanifest.vdf");
        for (id, branch) in [
            ("1391110", "steamrt2"),
            ("1628350", "steamrt3"),
            ("4183110", "steamrt4"),
        ] {
            std::fs::write(&file, format!("  \"require_tool_appid\"  \"{id}\"\n"))?;
            assert_eq!(runtime(dir.path())?.branch, branch);
        }
        std::fs::write(&file, "\"require_tool_appid\" \"000\"")?;
        assert!(runtime(dir.path()).is_err());
        assert!(app_id("").is_err());
        assert!(app_id("\"require_tool_appid\" \"1\"\n\"require_tool_appid\" \"2\"").is_err());
        Ok(())
    }
}
