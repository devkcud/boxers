use super::{
    Cli,
    launch::{Options, OverridesArgs},
};
use crate::{
    apps::{self, App, Apps},
    boxes,
    platform::Paths,
    runners,
};
use anyhow::{Context, Result};
use clap::Subcommand;
use std::{ffi::OsString, fs::File, path::PathBuf};

#[derive(Subcommand)]
pub(super) enum Shortcut {
    Add {
        name: String,
        app: String,
        executable: PathBuf,
        #[command(flatten)]
        policy: OverridesArgs,
        #[arg(long, help = "Install a menu entry using the stable box ID")]
        desktop: bool,
        #[arg(long, help = "Icon theme name")]
        icon: Option<String>,
        #[arg(last = true)]
        arguments: Vec<OsString>,
    },
    List {
        name: String,
    },
    Run {
        name: String,
        app: String,
        #[arg(long)]
        by_id: bool,
        #[command(flatten)]
        options: Options,
        #[arg(last = true)]
        arguments: Vec<OsString>,
    },
    Remove {
        name: String,
        app: String,
    },
}

impl Cli {
    pub(super) fn shortcut(&self, p: &Paths, lock: File, cmd: &Shortcut) -> Result<i32> {
        use Shortcut::*;
        let name = match cmd {
            Add { name, .. } | Run { name, .. } | Remove { name, .. } | List { name } => name,
        };
        let b = if matches!(cmd, Run { by_id: true, .. }) {
            boxes::list(p)?
                .into_iter()
                .find(|b| b.id() == name)
                .context("unknown box ID")?
        } else {
            boxes::find(p, name)?
        };
        let mut store = Apps::load(&b)?;
        match cmd {
            List { .. } => self.show(store.apps.keys().collect::<Vec<_>>())?,
            Add {
                app,
                executable,
                policy,
                desktop,
                icon,
                arguments,
                ..
            } => {
                let executable = if runners::windows(executable.as_os_str()) {
                    executable.clone()
                } else {
                    std::path::absolute(executable)?
                };
                let entry = App {
                    executable: executable.into_os_string().into(),
                    arguments: arguments.iter().cloned().map(Into::into).collect(),
                    cwd: policy.cwd.clone().map(|p| p.into_os_string().into()),
                    icon: icon.clone(),
                    options: policy.resolve()?,
                };
                store.add(&b, app, entry)?;
                if *desktop {
                    apps::export(p, &b, app, &store.apps[app])?;
                }
                self.done("Saved shortcut")?;
            }
            Remove { app, .. } => {
                let entry = store.apps.remove(app).context("unknown shortcut")?;
                self.confirm(&format!("Remove shortcut {app}"))?;
                apps::unexport(p, &b, app, &entry)?;
                store.save(&b)?;
                self.done("Removed shortcut")?;
            }
            Run {
                app,
                options,
                arguments,
                ..
            } => {
                let entry = store.apps.get(app).context("unknown shortcut")?;
                return self.execute_guest(
                    p,
                    lock,
                    b,
                    options,
                    entry.request(arguments),
                    entry.options.clone(),
                );
            }
        }
        Ok(0)
    }
}
