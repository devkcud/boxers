use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::env;
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path};
use std::process::Command;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Limits {
    pub memory: Option<String>,
    pub cpu_quota: Option<String>,
    pub tasks: Option<u32>,
    pub timeout: Option<u64>,
}

fn positive(value: &str) -> Result<u64> {
    ensure!(
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
        "expected a positive integer"
    );
    let n = value.parse()?;
    ensure!(n > 0, "limit must be positive");
    Ok(n)
}

fn bytes(size: &str) -> Result<u64> {
    for (unit, scale) in [
        ("K", 1 << 10),
        ("M", 1 << 20),
        ("G", 1 << 30),
        ("T", 1 << 40),
        ("", 1),
    ] {
        if let Some(number) = size.strip_suffix(unit) {
            return positive(number)?
                .checked_mul(scale)
                .context("memory limit overflow");
        }
    }
    unreachable!()
}

fn percent(cpu: &str) -> Result<u64> {
    positive(cpu.strip_suffix('%').context("CPU quota must end with %")?)
}

impl Limits {
    pub fn validate(&self) -> Result<()> {
        if let Some(memory) = &self.memory {
            bytes(memory).context("use a byte count or a memory size like 8G")?;
        }
        if let Some(cpu) = &self.cpu_quota {
            percent(cpu)?
                .checked_mul(10_000)
                .context("CPU quota overflow")?;
        }
        ensure!(self.tasks != Some(0), "task limit must be positive");
        ensure!(self.timeout != Some(0), "timeout must be positive");
        Ok(())
    }

    fn requested(&self) -> bool {
        self.memory.is_some() || self.cpu_quota.is_some() || self.tasks.is_some()
    }

    pub fn scope(&self) -> Result<()> {
        self.validate()?;
        if !self.requested() || env::var_os("BOXERS_SCOPE").is_some() {
            return self.verify();
        }

        let unit = format!("boxers-{}.scope", uuid::Uuid::new_v4().simple());
        let mut cmd = Command::new("/usr/bin/systemd-run");
        cmd.args([
            "--user",
            "--scope",
            "--quiet",
            "--no-ask-password",
            "--collect",
            "--expand-environment=no",
            "--description=Boxers",
            "--unit",
            &unit,
        ]);
        if let Some(size) = &self.memory {
            cmd.arg(format!("--property=MemoryMax={}", bytes(size)?));
        }
        if let Some(cpu) = &self.cpu_quota {
            cmd.arg(format!("--property=CPUQuota={cpu}"));
        }
        if let Some(tasks) = self.tasks {
            cmd.arg(format!("--property=TasksMax={tasks}"));
        }
        let exe = File::open("/proc/self/exe")?;
        let fd = exe.as_raw_fd();
        cmd.arg("--")
            .arg(format!("/proc/self/fd/{fd}"))
            .args(env::args_os().skip(1))
            .env("BOXERS_SCOPE", unit);
        unsafe {
            cmd.pre_exec(move || {
                super::hide_fds()?;
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Err(cmd.exec()).context("resource limits require systemd-run and a systemd user session")
    }

    pub(super) fn verify(&self) -> Result<()> {
        if !self.requested() {
            return Ok(());
        }
        let unit = env::var("BOXERS_SCOPE").context("missing Boxers systemd scope")?;
        let groups = fs::read_to_string("/proc/self/cgroup")?;
        let path = groups
            .lines()
            .find_map(|line| line.strip_prefix("0::/"))
            .context("cgroups v2 required for resource limits")?;
        let path = Path::new(path);
        ensure!(
            path.components().all(|p| matches!(p, Component::Normal(_)))
                && path.file_name().is_some_and(|x| x == unit.as_str())
                && unit.starts_with("boxers-")
                && unit.ends_with(".scope"),
            "systemd did not place Boxers in the requested scope"
        );
        self.check(Path::new("/sys/fs/cgroup").join(path).as_path())
            .context("requested cgroups v2 limits unavailable in the user session")
    }

    fn check(&self, path: &Path) -> Result<()> {
        let read = |file: &str| {
            fs::read_to_string(path.join(file)).with_context(|| format!("cannot read {file}"))
        };
        if let Some(size) = &self.memory {
            ensure!(
                positive(read("memory.max")?.trim())? <= bytes(size)?,
                "memory limit not applied"
            );
        }
        if let Some(tasks) = self.tasks {
            ensure!(
                positive(read("pids.max")?.trim())? <= u64::from(tasks),
                "task limit not applied"
            );
        }
        if let Some(cpu) = &self.cpu_quota {
            let line = read("cpu.max")?;
            let (quota, period) = line.trim().split_once(' ').context("invalid cpu.max")?;
            ensure!(
                u128::from(positive(quota)?) * 100
                    <= u128::from(positive(period)?) * u128::from(percent(cpu)?),
                "CPU quota not applied"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_limits_and_readback() -> Result<()> {
        let mut limits = Limits {
            memory: Some("8G".into()),
            cpu_quota: Some("400%".into()),
            tasks: Some(100),
            timeout: Some(10),
        };
        limits.validate()?;
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("pids.max"), "100\n")?;
        fs::write(dir.path().join("cpu.max"), "400000 100000\n")?;
        fs::write(dir.path().join("memory.max"), "8589934592\n")?;
        limits.check(dir.path())?;
        fs::write(dir.path().join("cpu.max"), "max 100000\n")?;
        assert!(limits.check(dir.path()).is_err());
        for size in [
            "",
            "0",
            "-1",
            "1\n",
            "--user",
            "1G;foo",
            "999999999999999999T",
        ] {
            limits.memory = Some(size.into());
            assert!(limits.validate().is_err());
        }
        assert!(percent("3").is_err());
        assert!(percent("0%").is_err());
        Ok(())
    }
}
