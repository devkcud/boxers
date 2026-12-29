pub mod proton;
pub mod umu;
mod wine;

use crate::{
    boxes::BoxDir,
    config::{self, Backend, Config, Env, Runner},
    permissions,
    platform::{self, Paths},
    runtime,
    sandbox::Sandbox,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    pub network: Option<bool>,
    pub backend: Option<Backend>,
    pub no_audio: bool,
    pub no_gpu: bool,
    pub adjacent: bool,
    pub environment: Env,
}

impl Overrides {
    pub fn apply(&self, cfg: &mut Config) -> Result<()> {
        if let Some(enabled) = self.network {
            cfg.network.enabled = enabled;
        }
        if let Some(backend) = self.backend {
            cfg.graphics.backend = backend;
        }
        if self.no_audio {
            cfg.audio.enabled = false;
        }
        if self.no_gpu {
            cfg.graphics.gpu = false;
        }
        cfg.environment.extend(self.environment.clone());
        cfg.validate()
    }
}

#[derive(Debug)]
pub enum Target {
    Program(PathBuf),
    Winecfg,
    Regedit,
    Explorer,
    Cmd,
    Winetricks(String),
    Shell,
}

pub struct Request {
    pub target: Target,
    pub arguments: Vec<OsString>,
    pub cwd: Option<PathBuf>,
}

pub(crate) fn windows(s: &OsStr) -> bool {
    matches!(
        s.as_encoded_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
    )
}

fn working_dir(path: &Path) -> Result<PathBuf> {
    let dir = if windows(path.as_os_str()) {
        let s = path
            .to_str()
            .context("Windows working directory must be UTF-8")?;
        ensure!(
            s.starts_with(['c', 'C']),
            "use a C: or absolute sandbox working directory"
        );
        let relative = s[3..].replace('\\', "/");
        ensure!(
            !relative.starts_with('/'),
            "invalid Windows working directory"
        );
        Path::new("/prefix/drive_c")
            .join(relative)
            .components()
            .collect()
    } else {
        path.to_owned()
    };
    permissions::clean(&dir)?;
    Ok(dir)
}

pub fn plan(
    p: &Paths,
    b: &BoxDir,
    cfg: &Config,
    request: Request,
    adjacent: bool,
) -> Result<Sandbox> {
    let proton = cfg.identity.runner == Runner::Proton && !matches!(request.target, Target::Shell);
    let mut s = Sandbox::new(p, b, cfg, proton)?;
    ensure!(
        !adjacent || matches!(request.target, Target::Program(_)),
        "--adjacent requires an external executable"
    );
    let mut args = Vec::new();
    match request.target {
        Target::Program(path) => {
            let exe = if windows(path.as_os_str()) {
                ensure!(!adjacent, "--adjacent requires a host file");
                path
            } else {
                let guest = s.input(p, &path, adjacent)?;
                if proton {
                    let mut dos = OsString::from(r"Z:\input\");
                    dos.push(guest.file_name().context("missing guest executable name")?);
                    PathBuf::from(dos)
                } else {
                    guest
                }
            };
            if exe
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("msi"))
            {
                args.extend([OsString::from("msiexec"), "/i".into()]);
            }
            args.push(exe.into_os_string());
        }
        Target::Winecfg => args.push("winecfg".into()),
        Target::Regedit => args.push("regedit".into()),
        Target::Explorer => args.push("explorer".into()),
        Target::Cmd => args.push("cmd".into()),
        Target::Winetricks(verb) => {
            config::name(&verb)?;
            args.extend(["winetricks".into(), verb.into()]);
        }
        Target::Shell => {
            ensure!(
                request.arguments.is_empty(),
                "shell accepts commands only via standard input"
            );
            if let Some(cwd) = request.cwd {
                s.set_cwd(working_dir(&cwd)?);
            }
            s.set_command(vec![platform::binary("sh")?.into_os_string()]);
            return Ok(s);
        }
    }
    args.extend(request.arguments);
    if let Some(cwd) = request.cwd {
        s.set_cwd(working_dir(&cwd)?);
    }
    if proton {
        let root = runtime::resolve(&p.proton(), &cfg.runner.version)?;
        if root.parent() != Some(p.proton().as_path()) {
            permissions::source(p, &root)?;
        }
        let plan = umu::plan(&root, &p.steam(), args)?;
        for grant in &cfg.mounts {
            if grant.access == permissions::Access::ReadWrite {
                ensure!(
                    !plan
                        .mounts
                        .iter()
                        .any(|(src, _)| src.starts_with(&grant.source)
                            || grant.source.starts_with(src)),
                    "writable grant overlaps a selected runtime"
                );
            }
        }
        s.umu(root, plan)?;
    } else {
        s.wine(wine::command(args)?)?;
    }
    Ok(s)
}
