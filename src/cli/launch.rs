use super::Cli;
use crate::{
    boxes::{self, BoxDir},
    config::{self, Backend},
    platform::Paths,
    processes::{self, Limits},
    runners::{self, Overrides, Request, Target},
};
use anyhow::{Context, Result};
use clap::Args;
use std::{ffi::OsString, fs::File, path::PathBuf};

#[derive(Args)]
pub(super) struct Run {
    pub name: String,
    #[command(flatten)]
    pub options: Options,
    pub executable: PathBuf,
    #[arg(last = true)]
    pub arguments: Vec<OsString>,
}

#[derive(Args)]
pub(super) struct Utility {
    pub name: String,
    #[command(flatten)]
    pub options: Options,
    #[arg(last = true)]
    pub arguments: Vec<OsString>,
}

#[derive(Args)]
pub(super) struct Tricks {
    pub name: String,
    pub verb: String,
    #[command(flatten)]
    pub options: Options,
}

#[derive(Args, Default)]
pub(super) struct OverridesArgs {
    #[arg(
        long,
        conflicts_with = "offline",
        help = "Share the host network, including local services"
    )]
    online: bool,
    #[arg(long)]
    offline: bool,
    #[arg(long, group = "display")]
    x11: bool,
    #[arg(long, group = "display")]
    wayland: bool,
    #[arg(long, group = "display")]
    headless: bool,
    #[arg(long)]
    no_audio: bool,
    #[arg(long)]
    no_gpu: bool,
    #[arg(long, help = "Expose the executable's entire directory read-only")]
    adjacent: bool,
    #[arg(long = "env", value_name = "KEY=VALUE")]
    env: Vec<String>,
    #[arg(long, help = "Guest working directory, C: path or absolute Linux path")]
    pub cwd: Option<PathBuf>,
}

impl OverridesArgs {
    pub fn resolve(&self) -> Result<Overrides> {
        let mut environment = config::Env::new();
        for item in &self.env {
            let (key, value) = item.split_once('=').context("expected --env KEY=VALUE")?;
            environment.insert(key.to_owned(), value.to_owned());
        }
        config::validate_env(&environment)?;
        let backend = if self.x11 {
            Some(Backend::X11)
        } else if self.wayland {
            Some(Backend::Wayland)
        } else if self.headless {
            Some(Backend::Headless)
        } else {
            None
        };
        Ok(Overrides {
            network: (self.online || self.offline).then_some(self.online),
            backend,
            no_audio: self.no_audio,
            no_gpu: self.no_gpu,
            adjacent: self.adjacent,
            environment,
        })
    }
}

#[derive(Args, Default)]
pub(super) struct Options {
    #[arg(long, help = "Select the box by its stable ID instead of its name")]
    by_id: bool,
    #[command(flatten)]
    pub policy: OverridesArgs,
    #[arg(long)]
    pub dry_run: bool,
    #[arg(long, alias = "detached")]
    detach: bool,
    #[arg(long)]
    memory: Option<String>,
    #[arg(long)]
    cpu_quota: Option<String>,
    #[arg(long)]
    tasks: Option<u32>,
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,
}

impl Options {
    pub fn find(&self, p: &Paths, name: &str) -> Result<BoxDir> {
        if self.by_id {
            boxes::find_by_id(p, name)
        } else {
            boxes::find(p, name)
        }
    }

    fn limits(&self) -> Limits {
        Limits {
            memory: self.memory.clone(),
            cpu_quota: self.cpu_quota.clone(),
            tasks: self.tasks,
            timeout: self.timeout,
        }
    }
    pub fn prepare(&self) -> Result<Option<i32>> {
        self.limits().validate()?;
        if !self.dry_run {
            self.limits().scope()?;
            if self.detach {
                return processes::detach();
            }
        }
        Ok(None)
    }
}

impl Cli {
    pub(super) fn launch(
        &self,
        p: &Paths,
        lock: File,
        name: &str,
        options: &Options,
        target: Target,
        arguments: &[OsString],
    ) -> Result<i32> {
        let request = Request {
            target,
            arguments: arguments.to_vec(),
            cwd: None,
        };
        self.execute_guest(
            p,
            lock,
            options.find(p, name)?,
            options,
            request,
            Overrides::default(),
        )
    }

    pub(super) fn execute_guest(
        &self,
        p: &Paths,
        lock: File,
        mut b: BoxDir,
        options: &Options,
        mut request: Request,
        saved: Overrides,
    ) -> Result<i32> {
        let flags = options.policy.resolve()?;
        let mut cfg = b.config.clone();
        saved.apply(&mut cfg)?;
        flags.apply(&mut cfg)?;
        if cfg.graphics.backend == Backend::X11 {
            eprintln!("Warning: X11 clients may observe input or control other windows.");
        }
        if cfg.network.enabled {
            tracing::warn!("sharing the host network including local services and LAN");
        }
        if options.policy.cwd.is_some() {
            request.cwd = options.policy.cwd.clone();
        }
        let plan = runners::plan(p, &b, &cfg, request, flags.adjacent || saved.adjacent)?;
        let limits = options.limits();
        if options.dry_run {
            let mut desc = plan.describe();
            desc["limits"] = serde_json::to_value(limits)?;
            desc["box"] = super::summary(&b);
            desc["box"]["network"] = cfg.network.enabled.into();
            self.show(desc)?;
            return Ok(0);
        }
        if let Some(runtime) = plan.runtime()
            && cfg.runner.version == "GE-Proton"
        {
            let tag = runtime
                .file_name()
                .and_then(|s| s.to_str())
                .context("invalid runtime name")?;
            config::set(&mut b.local, "runner.version", tag)?;
            b.save(p)?;
        }
        let runtime = plan.runtime().map(PathBuf::from);
        let _box_guard = crate::platform::lease(b.root(), true)?;
        let _runtime_guard = runtime
            .as_ref()
            .filter(|r| r.parent() == Some(&p.proton()))
            .map(|r| crate::platform::lease(r, true))
            .transpose()?;
        let mut command = plan.command()?;
        let relay = if runtime.is_some() && !options.detach && !self.verbose {
            let (rx, tx) = std::io::pipe()?;
            command.stderr(tx);
            Some(
                std::thread::Builder::new()
                    .spawn(move || super::output::relay(rx, std::io::stderr()))?,
            )
        } else {
            None
        };
        tracing::debug!(
            id = b.id(),
            online = cfg.network.enabled,
            "starting sandbox"
        );
        let status = processes::launch(
            command,
            processes::Launch {
                instances: &p.instances(),
                id: b.id(),
                log: &p.logs().join(format!("{}.log", b.id())),
                runtime: runtime.as_deref(),
                detached: options.detach,
                limits,
                lock,
            },
        )?;
        if let Some(thread) = relay {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("reading guest stderr"))??;
        }
        if status == 1
            && let Err(error) = crate::diagnostics::probe(!cfg.network.enabled, runtime.is_some())
        {
            tracing::error!(%error,"sandbox unavailable, run boxers doctor");
        }
        Ok(status)
    }
}
