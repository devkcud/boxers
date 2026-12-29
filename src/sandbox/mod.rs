mod devices;
mod system;

use crate::{
    boxes::{BoxDir, GUEST_DIRS},
    config::{Config, Env},
    permissions::{self, Access},
    platform::{self, Paths},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Seek, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::FileTypeExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Read,
    Write,
    Device,
    Socket,
    Data,
    Lock,
}

struct Bind {
    source: PathBuf,
    target: PathBuf,
    mode: Mode,
    file: File,
}

pub struct Sandbox {
    online: bool,
    nested: bool,
    setup: Vec<OsString>,
    binds: Vec<Bind>,
    env: Env,
    hidden: BTreeSet<String>,
    cwd: PathBuf,
    command: Vec<OsString>,
    runtime: Option<PathBuf>,
}

fn text(value: &OsStr) -> String {
    value
        .to_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{value:?}"))
}

impl Sandbox {
    pub(crate) fn new(p: &Paths, b: &BoxDir, cfg: &Config, nested: bool) -> Result<Self> {
        cfg.validate()?;
        let mut plan = Self {
            online: cfg.network.enabled,
            nested,
            setup: Vec::new(),
            binds: Vec::new(),
            env: cfg.environment.clone(),
            hidden: cfg.environment.keys().cloned().collect(),
            cwd: "/home/player".into(),
            command: Vec::new(),
            runtime: None,
        };
        plan.system()?;
        plan.data(
            Path::new("/etc/machine-id"),
            &format!("{}\n", b.id().replace('-', "")),
            false,
        )?;
        for name in GUEST_DIRS {
            let target = if name == "home" {
                "/home/player".into()
            } else {
                Path::new("/").join(name)
            };
            let src = b.root().join(name);
            plan.bind(&src, &target, Mode::Write)?;
            ensure!(
                plan.binds.last().unwrap().file.metadata()?.is_dir(),
                "invalid box directory {name}"
            );
        }
        for m in &cfg.mounts {
            permissions::source(p, &m.source)?;
            let mode = match m.access {
                Access::ReadOnly => Mode::Read,
                Access::ReadWrite => Mode::Write,
            };
            plan.bind(&m.source, &m.destination, mode)?;
        }
        plan.devices(p, cfg)?;
        Ok(plan)
    }

    fn bind(&mut self, src: &Path, dst: &Path, mode: Mode) -> Result<()> {
        let file = platform::pin(src)?;
        let ty = file.metadata()?.file_type();
        let valid = match mode {
            Mode::Socket => ty.is_socket(),
            Mode::Device => ty.is_char_device(),
            _ => ty.is_dir() || ty.is_file(),
        };
        ensure!(valid, "wrong resource type for {dst:?}");
        self.binds.push(Bind {
            source: src.into(),
            target: dst.into(),
            mode,
            file,
        });
        Ok(())
    }

    fn data(&mut self, dst: &Path, content: &str, writable: bool) -> Result<()> {
        let mut file = tempfile::tempfile()?;
        file.write_all(content.as_bytes())?;
        file.rewind()?;
        let mode = if writable { Mode::Lock } else { Mode::Data };
        self.binds.push(Bind {
            source: "<generated>".into(),
            target: dst.into(),
            mode,
            file,
        });
        Ok(())
    }

    pub(crate) fn input(&mut self, p: &Paths, src: &Path, adjacent: bool) -> Result<PathBuf> {
        let src = std::path::absolute(src)?;
        permissions::source(p, &src)?;
        let name = src.file_name().context("missing executable name")?;
        let target = Path::new("/input").join(name);
        if adjacent {
            ensure!(
                platform::pin(&src)?.metadata()?.is_file(),
                "expected a file"
            );
            let dir = src.parent().context("missing installer folder")?;
            permissions::source(p, dir)?;
            self.bind(dir, Path::new("/input"), Mode::Read)?;
        } else {
            self.bind(&src, &target, Mode::Read)?;
            ensure!(
                self.binds.last().unwrap().file.metadata()?.is_file(),
                "expected a file"
            );
        }
        self.cwd = "/input".into();
        Ok(target)
    }

    pub(crate) fn umu(&mut self, root: PathBuf, plan: crate::runners::umu::Plan) -> Result<()> {
        self.runtime = Some(root);
        self.env.extend(plan.env);
        for (src, dst) in plan.mounts {
            self.bind(&src, &dst, Mode::Read)?;
        }
        self.data(&plan.lock, "", true)?;
        self.command = plan.command;
        Ok(())
    }

    pub(crate) fn wine(&mut self, mut command: Vec<OsString>) -> Result<()> {
        self.env
            .entry("WINEDEBUG".into())
            .or_insert_with(|| "fixme-all,err+all".into());
        let helper = Path::new("/opt/boxers-wine");
        self.bind(&std::env::current_exe()?, helper, Mode::Read)?;
        command.insert(0, helper.as_os_str().into());
        self.command = command;
        Ok(())
    }

    pub(crate) fn set_command(&mut self, args: Vec<OsString>) {
        self.command = args;
    }
    pub(crate) fn set_cwd(&mut self, cwd: PathBuf) {
        self.cwd = cwd;
    }
    pub fn runtime(&self) -> Option<&Path> {
        self.runtime.as_deref()
    }

    pub fn describe(&self) -> Value {
        let mut env = self.env.clone();
        for key in &self.hidden {
            env.insert(key.clone(), "<redacted>".into());
        }
        let mounts:Vec<_>=self.binds.iter().map(|b|{
            let access=match b.mode{
                Mode::Read|Mode::Data=>"read-only",Mode::Write|Mode::Lock=>"read-write",
                Mode::Device=>"device",Mode::Socket=>"socket"
            };
            json!({"source":text(b.source.as_os_str()),"destination":text(b.target.as_os_str()),"access":access})
        }).collect();
        json!({"network":if self.online{"host"}else{"private"},"nested_userns":self.nested,
            "mounts":mounts,"setup":self.setup.iter().map(|s|text(s)).collect::<Vec<_>>(),
            "environment":env,"cwd":text(self.cwd.as_os_str()),"command":self.command.iter().map(|s|text(s)).collect::<Vec<_>>()})
    }

    pub fn command(self) -> Result<Command> {
        ensure!(platform::uid() != 0, "run Boxers as a regular user");
        ensure!(!self.command.is_empty(), "missing guest command");
        let mut cmd = Command::new(platform::binary("bwrap")?);
        cmd.current_dir("/").env_clear().args(&self.setup);
        let mut fds = Vec::new();
        for bind in self.binds {
            let fd = bind.file.as_raw_fd();
            fds.push(bind.file);
            let flag = match bind.mode {
                Mode::Read | Mode::Socket => "--ro-bind-fd",
                Mode::Write => "--bind-fd",
                Mode::Data => "--file",
                Mode::Lock => "--bind-data",
                Mode::Device => "--dev-bind",
            };
            cmd.arg(flag);
            if bind.mode == Mode::Device {
                cmd.arg(format!("/proc/self/fd/{fd}"));
            } else {
                cmd.arg(fd.to_string());
            }
            cmd.arg(&bind.target);
        }
        for (key, value) in &self.env {
            cmd.arg("--setenv").arg(key).arg(value);
        }
        cmd.args(["--remount-ro", "/", "--chdir"])
            .arg(&self.cwd)
            .arg("--")
            .args(&self.command);
        unsafe {
            cmd.pre_exec(move || {
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                for file in &fds {
                    if libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        Ok(cmd)
    }
}

#[cfg(test)]
mod tests;
