mod apps;
mod launch;
mod output;
use crate::runners::Target;
use launch::{Options, Run, Tricks, Utility};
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
    #[command(subcommand, about = "Manage and run application shortcuts")]
    App(apps::Shortcut),
    #[command(about = "Run a Windows executable or MSI in a box")]
    Run(Run),
    #[command(about = "Check system and sandbox prerequisites")]
    Doctor {
        name: Option<String>,
    },
    #[command(about = "Show the effective sandbox for a runner utility")]
    Inspect {
        name: String,
    },
    Winecfg(Utility),
    Regedit(Utility),
    Explorer(Utility),
    Cmd(Utility),
    Winetricks(Tricks),
    #[command(about = "Start a shell inside the sandbox")]
    Shell(Utility),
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

        use Action::*;
        let options = match &self.action {
            Run(r) => Some(&r.options),
            App(apps::Shortcut::Run { options, .. }) => Some(options),
            Winecfg(r) | Regedit(r) | Explorer(r) | Cmd(r) | Shell(r) => Some(&r.options),
            Winetricks(r) => Some(&r.options),
            _ => None,
        };
        if let Some(options) = options
            && let Some(status) = options.prepare()?
        {
            return Ok(status);
        }
        let lock = p.lock()?;
        match &self.action {
            App(cmd) => return self.shortcut(p, lock, cmd),
            Doctor { name } => {
                let checks = crate::diagnostics::doctor(p, name.as_deref())?;
                if self.json {
                    self.show(&checks)?;
                } else {
                    for c in &checks {
                        if !self.quiet || !c.ok {
                            let status = if c.ok {
                                "OK"
                            } else if c.required {
                                "FAIL"
                            } else {
                                "WARN"
                            };
                            println!("{status:4}  {:27} {}", c.name, c.detail);
                        }
                    }
                }
                return Ok(i32::from(checks.iter().any(|c| c.required && !c.ok)));
            }
            Inspect { name } => {
                let mut opts = Options::default();
                opts.dry_run = true;
                return self.launch(p, lock, name, &opts, Target::Winecfg, &[]);
            }
            Run(r) => {
                return self.launch(
                    p,
                    lock,
                    &r.name,
                    &r.options,
                    Target::Program(r.executable.clone()),
                    &r.arguments,
                );
            }
            Winetricks(r) => {
                return self.launch(
                    p,
                    lock,
                    &r.name,
                    &r.options,
                    Target::Winetricks(r.verb.clone()),
                    &[],
                );
            }
            Winecfg(r) | Regedit(r) | Explorer(r) | Cmd(r) | Shell(r) => {
                let target = match &self.action {
                    Winecfg(_) => Target::Winecfg,
                    Regedit(_) => Target::Regedit,
                    Explorer(_) => Target::Explorer,
                    Cmd(_) => Target::Cmd,
                    _ => Target::Shell,
                };
                return self.launch(p, lock, &r.name, &r.options, target, &r.arguments);
            }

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
                for (name, app) in crate::apps::Apps::load(&b)?.apps {
                    crate::apps::unexport(p, &b, &name, &app)?;
                }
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
