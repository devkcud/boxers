use super::Cli;
use crate::{
    boxes, config,
    permissions::{self, Access, Mount},
    platform::Paths,
};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use std::{env, fs, path::PathBuf, process::Command};

#[derive(Subcommand)]
pub(super) enum Settings {
    Show {
        name: String,
    },
    Edit {
        name: String,
    },
    Set {
        name: String,
        key: String,
        value: String,
    },
    Reset {
        name: String,
    },
}

#[derive(Subcommand)]
pub(super) enum Permissions {
    List {
        name: String,
    },
    Grant {
        name: String,
        source: PathBuf,
        #[arg(long, conflicts_with = "read_write")]
        read_only: bool,
        #[arg(long)]
        read_write: bool,
        #[arg(long)]
        destination: Option<PathBuf>,
    },
    Revoke {
        name: String,
        source: PathBuf,
    },
}

impl Cli {
    pub(super) fn settings(&self, p: &Paths, cmd: &Settings) -> Result<()> {
        use Settings::*;
        let name = match cmd {
            Show { name } | Edit { name } | Set { name, .. } | Reset { name } => name,
        };
        let mut b = boxes::find(p, name)?;
        match cmd {
            Show { .. } => {
                if self.json {
                    return self.show(&b.config);
                }
                print!("{}", toml::to_string_pretty(&b.config)?);
                return Ok(());
            }
            Set { key, value, .. } => {
                ensure!(
                    !matches!(key.as_str(), "box.name" | "mounts"),
                    "use rename or permissions"
                );
                if key.starts_with("environment.")
                    || matches!(
                        key.as_str(),
                        "runner.version" | "graphics.backend" | "box.runner"
                    )
                {
                    config::set(&mut b.local, key, value)?;
                } else if key == "devices.controllers" {
                    config::set(
                        &mut b.local,
                        key,
                        serde_json::from_str::<Vec<String>>(value)?,
                    )?;
                } else {
                    config::set(
                        &mut b.local,
                        key,
                        value.parse::<bool>().context("expected true or false")?,
                    )?;
                }
            }
            Edit { .. } => {
                let file = tempfile::Builder::new()
                    .suffix(".toml")
                    .tempfile_in(&p.run)?;
                fs::write(file.path(), toml::to_string_pretty(&b.local)?)?;
                let editor = env::var_os("VISUAL")
                    .or_else(|| env::var_os("EDITOR"))
                    .unwrap_or_else(|| "vi".into());
                ensure!(
                    Command::new(editor)
                        .arg(file.path())
                        .status()
                        .context("set EDITOR to an executable path without arguments")?
                        .success(),
                    "editor failed"
                );
                b.local = config::parse(&fs::read_to_string(file.path())?)?;
                ensure!(
                    config::resolve(&config::global(&p.global())?, &b.local)?
                        .identity
                        .name
                        == *name,
                    "use rename to change the box name"
                );
            }
            Reset { .. } => {
                self.confirm(&format!(
                    "Reset {name} settings and grants, keeping the runner and version"
                ))?;
                b.local = config::defaults();
                config::set(&mut b.local, "box.name", name)?;
                config::set(&mut b.local, "box.runner", b.config.identity.runner)?;
                config::set(&mut b.local, "runner.version", &b.config.runner.version)?;
            }
        }
        b.save(p)?;
        self.done("Saved configuration")
    }

    pub(super) fn permissions(&self, p: &Paths, cmd: &Permissions) -> Result<()> {
        use Permissions::*;
        let name = match cmd {
            List { name } | Grant { name, .. } | Revoke { name, .. } => name,
        };
        let mut b = boxes::find(p, name)?;
        let mut mounts = b.config.mounts.clone();
        match cmd {
            List { .. } => return self.show(mounts),
            Grant {
                source,
                read_write,
                destination,
                ..
            } => {
                let path = std::path::absolute(source)?;
                let dst = destination.clone().unwrap_or_else(|| {
                    PathBuf::from("/mnt").join(path.file_name().unwrap_or_default())
                });
                let access = if *read_write {
                    Access::ReadWrite
                } else {
                    Access::ReadOnly
                };
                permissions::grant(
                    p,
                    &mut mounts,
                    Mount {
                        source: path,
                        destination: dst,
                        access,
                    },
                )?;
            }
            Revoke { source, .. } => {
                let path = std::path::absolute(source)?;
                let len = mounts.len();
                mounts.retain(|m| m.source != path);
                ensure!(mounts.len() != len, "no such grant");
            }
        }
        b.local
            .as_table_mut()
            .context("expected table")?
            .insert("mounts".into(), toml::Value::try_from(mounts)?);
        b.save(p)?;
        self.done("Saved permissions for future launches")
    }
}
