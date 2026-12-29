use super::Cli;
use crate::{
    boxes,
    config::{self, Runner},
    platform::Paths,
    processes,
    runners::umu,
    runtime,
};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;

#[derive(Subcommand)]
pub(super) enum Runtime {
    List,
    Available,
    Install {
        #[arg(value_parser=["ge-proton"])]
        distribution: String,
        version: Option<String>,
    },
    Update,
    Remove {
        version: String,
    },
    Default {
        version: String,
    },
}

impl Cli {
    pub(super) fn runtime(&self, p: &Paths, cmd: &Runtime) -> Result<()> {
        use Runtime::*;
        let root = p.proton();
        let cache = p.downloads();
        let quiet = self.quiet || self.json;
        match cmd {
            List => self.show(runtime::installed(&root)?),
            Available => self.show(runtime::available()?),
            Install { .. } | Update => {
                let version = if let Install { version, .. } = cmd {
                    version.as_deref()
                } else {
                    ensure!(
                        processes::list(&p.instances(), None)?.is_empty(),
                        "stop active instances before updating"
                    );
                    None
                };
                let tag = runtime::install(&root, &cache, version, quiet)?;
                let prepare = if matches!(cmd, Update) {
                    umu::update
                } else {
                    umu::prepare
                };
                prepare(&root.join(&tag), &p.steam(), &cache, quiet).with_context(|| {
                    format!("{tag} installed but Steam Linux Runtime preparation failed")
                })?;
                self.done(&format!("Installed {tag} and prepared Steam Linux Runtime"))
            }
            Default { version } => {
                ensure!(version != "GE-Proton", "choose a specific version");
                runtime::resolve(&root, version)?;
                let mut global = config::global(&p.global())?;
                config::set(&mut global, "runner.version", version)?;
                config::save(&p.global(), &global)?;
                self.done("Saved default for new Proton boxes")
            }
            Remove { version } => {
                let path = root.join(version);
                ensure!(
                    runtime::installed(&root)?
                        .iter()
                        .any(|r| r.managed && r.version == *version),
                    "choose a managed GE-Proton release"
                );
                ensure!(
                    !processes::list(&p.instances(), None)?
                        .iter()
                        .any(|i| i.runtime.as_ref() == Some(&path)),
                    "runtime in use"
                );
                let references = |v: &str| v == version || std::path::Path::new(v) == path;
                let global = config::global(&p.global())?;
                ensure!(
                    !global
                        .get("runner")
                        .and_then(|r| r.get("version"))
                        .and_then(toml::Value::as_str)
                        .is_some_and(references),
                    "runtime is the global default"
                );
                for b in boxes::list(p)? {
                    ensure!(
                        b.config.identity.runner != Runner::Proton
                            || !references(&b.config.runner.version),
                        "runtime pinned by {}",
                        b.name()
                    );
                }
                self.confirm(&format!("Remove {version}"))?;
                runtime::remove(&root, version)?;
                self.done("Removed runtime")
            }
        }
    }
}
