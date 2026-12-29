mod runtimes;
mod settings;
use crate::{
    boxes::{self, BoxDir},
    config::Runner,
    platform::Paths,
    processes,
};
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use serde::Serialize;
use serde_json::json;
use std::{
    fs,
    io::{self, Write},
};

#[derive(Parser)]
#[command(
    version,
    about = "Manage isolated Windows applications with Bubblewrap, Wine and UMU"
)]
pub struct Cli {
    #[arg(long, global = true)]
    pub json: bool,
    #[arg(long, short, global = true, conflicts_with = "quiet")]
    verbose: bool,
    #[arg(long, short, global = true)]
    quiet: bool,
    #[arg(
        long,
        global = true,
        help = "Confirm destructive changes without prompting"
    )]
    yes: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Create a persistent box")]
    Create {
        name: String,
        #[arg(long)]
        runner: Option<Runner>,
        #[arg(long)]
        proton: Option<String>,
    },
    List,
    Info {
        name: String,
    },
    Rename {
        name: String,
        new_name: String,
    },
    Clone {
        name: String,
        new_name: String,
    },
    Destroy {
        name: String,
    },
    #[command(subcommand)]
    Config(settings::Settings),
    #[command(subcommand)]
    Permissions(settings::Permissions),
    #[command(subcommand)]
    Runtime(runtimes::Runtime),
    Ps {
        name: Option<String>,
    },
    Stop {
        name: String,
    },
    Kill {
        name: String,
    },
    Logs {
        name: String,
    },
}

fn summary(b: &BoxDir) -> serde_json::Value {
    json!({"name":b.name(),"id":b.id(),"runner":b.config.identity.runner,"network":b.config.network.enabled,"root":b.root()})
}

fn idle(paths: &Paths, b: &BoxDir) -> Result<()> {
    ensure!(
        processes::list(&paths.instances(), Some(b.id()))?.is_empty(),
        "stop {} first",
        b.name()
    );
    Ok(())
}

impl Cli {
    fn confirm(&self, action: &str) -> Result<()> {
        if !self.yes {
            eprint!("{action}? [y/N] ");
            io::stderr().flush()?;
            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            ensure!(
                matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"),
                "cancelled"
            );
        }
        Ok(())
    }

    fn show(&self, value: impl Serialize) -> Result<()> {
        if self.json {
            println!("{}", serde_json::to_string(&value)?);
        } else {
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        Ok(())
    }

    fn done(&self, what: &str) -> Result<()> {
        if self.json {
            self.show(json!({"result":what}))?;
        } else if !self.quiet {
            println!("{what}");
        }
        Ok(())
    }

    pub fn execute(&self) -> Result<i32> {
        let level = if self.verbose {
            tracing::Level::DEBUG
        } else if self.quiet {
            tracing::Level::ERROR
        } else {
            tracing::Level::WARN
        };
        let _ = tracing_subscriber::fmt()
            .with_max_level(level)
            .with_writer(io::stderr)
            .without_time()
            .with_ansi(false)
            .try_init();
        let paths = Paths::discover()?;
        let p = &paths;
        let _lock = p.lock()?;
        use Action::*;
        match &self.action {
            Create {
                name,
                runner,
                proton,
            } => {
                let b = boxes::create(p, name, *runner, proton.as_deref())?;
                self.done(&format!("Created {} ({})", b.name(), b.id()))?;
            }
            List => {
                let boxes = boxes::list(p)?;
                if self.json {
                    self.show(boxes.iter().map(summary).collect::<Vec<_>>())?
                } else {
                    for b in boxes {
                        println!("{}\t{:?}\t{}", b.name(), b.config.identity.runner, b.id());
                    }
                }
            }
            Info { name } => {
                let b = boxes::find(p, name)?;
                self.show(json!({"box":summary(&b),"version":b.config.runner.version,"backend":b.config.graphics.backend,"audio":b.config.audio.enabled,"mounts":b.config.mounts}))?;
            }
            Rename { name, new_name } => {
                boxes::find(p, name)?.rename(p, new_name)?;
                self.done("Renamed")?;
            }
            Clone { name, new_name } => {
                let b = boxes::find(p, name)?;
                idle(p, &b)?;
                b.duplicate(p, new_name)?;
                self.done("Cloned")?;
            }
            Destroy { name } => {
                let b = boxes::find(p, name)?;
                idle(p, &b)?;
                self.confirm(&format!("Permanently delete {name} and its prefix"))?;
                b.destroy()?;
                self.done("Destroyed")?;
            }
            Config(cmd) => self.settings(p, cmd)?,
            Permissions(cmd) => self.permissions(p, cmd)?,
            Runtime(cmd) => self.runtime(p, cmd)?,
            Ps { name } => {
                let b = name.as_ref().map(|n| boxes::find(p, n)).transpose()?;
                self.show(processes::list(&p.instances(), b.as_ref().map(BoxDir::id))?)?;
            }
            Stop { name } | Kill { name } => {
                let b = boxes::find(p, name)?;
                let count =
                    processes::stop(&p.instances(), b.id(), matches!(self.action, Kill { .. }))?;
                self.done(&format!("Stopped {count} instance(s)"))?;
            }
            Logs { name } => {
                let b = boxes::find(p, name)?;
                let file = p.logs().join(format!("{}.log", b.id()));
                let logs = if file.try_exists()? {
                    fs::read_to_string(file)?
                } else {
                    String::new()
                };
                if self.json {
                    self.show(logs.lines().collect::<Vec<_>>())?
                } else {
                    for line in logs.lines() {
                        println!("{}", line.escape_debug());
                    }
                }
            }
        }
        Ok(0)
    }
}
