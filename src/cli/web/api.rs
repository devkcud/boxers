use super::super::{destroy, idle};
use crate::{
    apps::{self, App, Apps, Argument},
    boxes::{self, BoxDir},
    config::{self, Backend, Config, Runner},
    diagnostics,
    platform::{self, Paths},
    processes, runners, runtime,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::{ErrorKind, Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Action {
    List,
    Runtimes,
    Doctor {
        id: Option<String>,
    },
    Create {
        name: String,
        runner: Runner,
        proton: Option<String>,
    },
    Rename {
        id: String,
        name: String,
    },
    Clone {
        id: String,
        name: String,
    },
    Destroy {
        id: String,
        confirm: String,
    },
    Settings {
        id: String,
        network: Option<bool>,
        audio: Option<bool>,
        gpu: Option<bool>,
        backend: Option<Backend>,
    },
    Add {
        id: String,
        name: String,
        path: String,
    },
    Remove {
        id: String,
        app: String,
        confirm: bool,
    },
    Launch {
        id: String,
        target: Target,
    },
    Stop {
        id: String,
    },
    Logs {
        id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Target {
    App(String),
    Program(String),
    Winecfg,
    Explorer,
    Regedit,
}

fn executable(path: &str) -> Result<()> {
    ensure!(
        !path.contains('\0') && (Path::new(path).is_absolute() || runners::windows(path.as_ref())),
        "Enter a Windows path or an absolute Linux path."
    );
    Ok(())
}

fn launch(id: &str, target: Target) -> Result<Value> {
    ensure!(uuid::Uuid::try_parse(id).is_ok(), "Invalid box ID");
    let mut cmd = Command::new("/proc/self/exe");
    cmd.env_remove("BOXERS_DETACHED").arg("--quiet");
    match target {
        Target::App(name) => {
            config::name(&name)?;
            cmd.args(["app", "run", id, &name]);
        }
        Target::Program(path) => {
            executable(&path)?;
            cmd.args(["run", id, &path]);
        }
        Target::Winecfg => {
            cmd.args(["winecfg", id]);
        }
        Target::Explorer => {
            cmd.args(["explorer", id]);
        }
        Target::Regedit => {
            cmd.args(["regedit", id]);
        }
    }
    let result = cmd
        .args(["--by-id", "--detach"])
        .stdin(Stdio::null())
        .output()?;
    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);
        anyhow::bail!(
            "{}",
            if error.trim().is_empty() {
                "Launch failed. Run diagnostics for this box."
            } else {
                error.trim()
            }
        );
    }
    Ok(Value::Null)
}

fn shortcuts(b: &BoxDir) -> Result<Vec<Value>> {
    let cfg = &b.config;
    Ok(Apps::load(b)?
        .apps
        .iter()
        .map(|(name, app)| {
            let path = match &app.executable {
                Argument::Text(path) => path.as_str(),
                Argument::Bytes(_) => "Non-UTF-8 path",
            };
            json!({
                "name": name, "path": path,
                "network": app.options.network.unwrap_or(cfg.network.enabled),
                "backend": app.options.backend.unwrap_or(cfg.graphics.backend),
                "adjacent": app.options.adjacent
            })
        })
        .collect())
}

fn list(p: &Paths) -> Result<Value> {
    let instances = processes::list(&p.instances(), None)?;
    let defaults: Config = config::global(&p.global())
        .context("Check your global config.toml.")?
        .try_into()?;
    let mut items = Vec::new();
    for b in boxes::list(p)? {
        let cfg = &b.config;
        let pids: Vec<_> = instances
            .iter()
            .filter(|i| i.id == b.id())
            .map(|i| i.pid)
            .collect();
        items.push(json!({
            "id": b.id(), "name": b.name(), "root": b.root().to_string_lossy(),
            "runner": cfg.identity.runner, "version": cfg.runner.version,
            "network": cfg.network.enabled, "audio": cfg.audio.enabled,
            "backend": cfg.graphics.backend, "gpu": cfg.graphics.gpu,
            "mounts": cfg.mounts, "apps": shortcuts(&b).ok(), "pids": pids,
        }));
    }
    Ok(json!({
        "boxes": items, "version": env!("CARGO_PKG_VERSION"),
        "runner": defaults.identity.runner, "proton": defaults.runner.version
    }))
}

fn logs(p: &Paths, b: &BoxDir) -> Result<Value> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p.logs().join(format!("{}.log", b.id())));
    let mut file = match file {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(json!([])),
        other => other?,
    };
    ensure!(file.metadata()?.is_file(), "Expected a regular log file");
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(65536)))?;
    let mut text = String::new();
    file.take(65536).read_to_string(&mut text)?;
    Ok(json!(text.lines().rev().take(100).collect::<Vec<_>>()))
}

pub(super) fn execute(p: &Paths, action: Action) -> Result<Value> {
    use Action::*;
    let _lock = match action {
        Launch { .. } => None,
        _ => Some(p.lock()?),
    };
    let find = |id: &str| boxes::find_by_id(p, id);
    match action {
        Launch { id, target } => return launch(&id, target),
        List => return list(p),
        Runtimes => {
            return Ok(json!({
                "wine": platform::binary("wine").ok(),
                "umu": platform::binary("umu-run").ok(),
                "proton": runtime::installed(&p.proton())?
            }));
        }
        Doctor { id } => {
            let b = id.as_deref().map(find).transpose()?;
            return Ok(serde_json::to_value(diagnostics::doctor(
                p,
                b.as_ref().map(BoxDir::name),
            )?)?);
        }
        Create {
            name,
            runner,
            proton,
        } => {
            let b = boxes::create(p, &name, Some(runner), proton.as_deref())?;
            return Ok(json!({"id": b.id()}));
        }
        Rename { id, name } => find(&id)?.rename(p, &name)?,
        Clone { id, name } => {
            let b = find(&id)?;
            idle(p, &b)?;
            let copy = b.duplicate(p, &name)?;
            return Ok(json!({"id": copy.id()}));
        }
        Destroy { id, confirm } => {
            let b = find(&id)?;
            ensure!(
                confirm == b.name(),
                "Enter the current box name to delete it."
            );
            idle(p, &b)?;
            destroy(p, b)?;
        }
        Settings {
            id,
            network,
            audio,
            gpu,
            backend,
        } => {
            let mut b = find(&id)?;
            for (key, value) in [
                ("network.enabled", network),
                ("audio.enabled", audio),
                ("graphics.gpu", gpu),
            ] {
                if let Some(value) = value {
                    config::set(&mut b.local, key, value)?;
                }
            }
            if let Some(backend) = backend {
                config::set(&mut b.local, "graphics.backend", backend)?;
            }
            b.save(p)?;
        }
        Add { id, name, path } => {
            executable(&path)?;
            let b = find(&id)?;
            let app = App {
                executable: Argument::Text(path),
                arguments: Vec::new(),
                cwd: None,
                icon: None,
                options: Default::default(),
            };
            Apps::load(&b)?.add(&b, &name, app)?;
        }
        Remove { id, app, confirm } => {
            ensure!(confirm, "Confirm shortcut removal.");
            let b = find(&id)?;
            let mut store = Apps::load(&b)?;
            let entry = store.apps.remove(&app).context("Unknown shortcut")?;
            apps::unexport(p, &b, &app, &entry)?;
            store.save(&b)?;
        }
        Stop { id } => {
            let b = find(&id)?;
            processes::stop(&p.instances(), b.id(), false)?;
        }
        Logs { id } => return logs(p, &find(&id)?),
    }
    Ok(Value::Null)
}
