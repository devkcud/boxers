mod limits;
mod registry;
#[cfg(test)]
mod tests;

pub use limits::Limits;
pub use registry::{Instance, list, stop};

use anyhow::{Context, Result, bail, ensure};
use registry::Registration;
use signal_hook::iterator::Signals;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

pub struct Launch<'a> {
    pub instances: &'a Path,
    pub id: &'a str,
    pub log: &'a Path,
    pub runtime: Option<&'a Path>,
    pub detached: bool,
    pub limits: Limits,
    pub lock: File,
}

fn hide_fds() -> io::Result<()> {
    if unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3u32,
            u32::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

pub fn detach() -> Result<Option<i32>> {
    if env::var_os("BOXERS_DETACHED").is_some() {
        return Ok(None);
    }
    let (mut parent, child) = io::pipe()?;
    let mut errors = tempfile::tempfile()?;
    let mut cmd = Command::new("/proc/self/exe");
    cmd.args(env::args_os().skip(1))
        .env(
            "BOXERS_DETACHED",
            fs::read_link(format!("/proc/self/fd/{}", child.as_raw_fd()))?,
        )
        .stdin(Stdio::from(OwnedFd::from(child)))
        .stdout(Stdio::null())
        .stderr(errors.try_clone()?);
    unsafe {
        cmd.pre_exec(|| {
            hide_fds()?;
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut supervisor = cmd.spawn().context("start detached Boxers supervisor")?;
    drop(cmd);
    let mut ready = [0];
    let received = parent.read(&mut ready)?;
    errors.rewind()?;
    io::copy(&mut errors, &mut io::stderr())?;
    if received == 1 && ready == [1] {
        return Ok(Some(0));
    }
    Ok(Some(code(supervisor.wait()?)))
}

fn acknowledge() -> Result<()> {
    if unsafe { libc::write(0, [1u8].as_ptr().cast(), 1) } != 1 {
        return Err(io::Error::last_os_error()).context("acknowledge detached execution");
    }
    Ok(())
}

fn first_child(pid: u32) -> Option<u32> {
    fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .ok()?
        .split_ascii_whitespace()
        .next()?
        .parse()
        .ok()
}

fn matches_pid(pid: u32, parent: u32, inner: &str) -> bool {
    let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) else {
        return false;
    };
    let field = |key: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .map(str::trim)
    };
    field("PPid:").and_then(|p| p.parse().ok()) == Some(parent)
        && field("NSpid:").and_then(|ns| ns.split_ascii_whitespace().next_back()) == Some(inner)
        && (inner != "2" || field("Name:") != Some("bwrap"))
}

fn pin(pid: u32) -> io::Result<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

fn payload(monitor: u32) -> Option<OwnedFd> {
    let init = first_child(monitor)?;
    let pid = first_child(init)?;
    let fd = pin(pid).ok()?;
    (matches_pid(pid, init, "2") && matches_pid(init, monitor, "1")).then_some(fd)
}

fn forward(fd: &OwnedFd, signal: i32) -> io::Result<()> {
    if unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn terminate(child: &mut Child) -> io::Result<ExitStatus> {
    let monitor = child.id();
    for _ in 0..20 {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if let Some(init) = first_child(monitor)
            && let Ok(fd) = pin(init)
            && matches_pid(init, monitor, "1")
            && forward(&fd, libc::SIGKILL).is_ok()
        {
            return child.wait();
        }
        sleep(Duration::from_millis(10));
    }
    child.kill()?;
    child.wait()
}

fn supervise(
    child: &mut Child,
    registration: &mut Registration,
    mut signals: Signals,
    timeout: Option<u64>,
    mut waiting: bool,
) -> Result<i32> {
    let start = Instant::now();
    let mut timed_out = false;
    let mut stopping: Option<Instant> = None;
    let mut pending = None;
    let mut guest = None;
    loop {
        if let Some(status) = child.try_wait()? {
            if waiting && !status.success() {
                eprintln!(
                    "Boxers exited before detached startup. Run in the foreground for details."
                );
            }
            return Ok(if timed_out { 124 } else { code(status) });
        }
        if guest.is_none()
            && let Some(fd) = payload(child.id())
        {
            guest = Some(fd);
            if waiting {
                acknowledge()?;
                waiting = false;
            }
        }
        if waiting && start.elapsed() >= Duration::from_secs(15) {
            bail!("unable to confirm detached execution via /proc and pidfd within 15 seconds");
        }
        let mut signal = registration.request()?.or_else(|| signals.pending().next());
        if !timed_out && timeout.is_some_and(|limit| start.elapsed().as_secs() >= limit) {
            timed_out = true;
            signal = Some(libc::SIGTERM);
        }
        if signal == Some(libc::SIGKILL) || stopping.is_some_and(|t| t.elapsed().as_secs() >= 5) {
            let status = terminate(child)?;
            return Ok(if timed_out { 124 } else { code(status) });
        }
        if let Some(sig) = signal {
            stopping.get_or_insert_with(Instant::now);
            pending = Some(sig);
        }
        if let (Some(fd), Some(sig)) = (&guest, pending) {
            if let Err(error) = forward(fd, sig) {
                tracing::warn!(%error, "cannot forward signal, waiting for forced shutdown");
            }
            pending = None;
        }
        sleep(Duration::from_millis(25));
    }
}

fn event(mut log: &File, pid: u32, message: &str) {
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let entry = format!("{time} bwrap pid={pid} {message}\n");
    if let Err(error) = log.write_all(entry.as_bytes()) {
        tracing::warn!(%error, "cannot write event log");
    }
}

pub fn launch(mut command: Command, options: Launch<'_>) -> Result<i32> {
    let args = || command.get_args().take_while(|arg| *arg != "--");
    ensure!(
        matches!(
            command.get_program().to_str(),
            Some("/usr/bin/bwrap" | "/bin/bwrap")
        ) && ["--unshare-pid", "--die-with-parent"]
            .into_iter()
            .all(|flag| args().any(|arg| arg == flag)),
        "supervisor requires Bubblewrap with a private PID namespace and parent-death handling"
    );
    options.limits.validate()?;
    options.limits.verify()?;
    forward(
        &pin(std::process::id()).context("kernel pidfd support is required")?,
        0,
    )
    .context("pidfd signal forwarding unavailable")?;
    if options.detached {
        let pipe = env::var("BOXERS_DETACHED").context("missing detached supervisor")?;
        ensure!(
            pipe.starts_with("pipe:[") && fs::read_link("/proc/self/fd/0")? == Path::new(&pipe),
            "missing startup pipe"
        );
    }
    let signals = Signals::new([libc::SIGHUP, libc::SIGINT, libc::SIGTERM, libc::SIGQUIT])?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(options.log)?;
    ensure!(log.metadata()?.is_file(), "expected regular log file");
    let mut registration = Registration::new(options.instances)?;
    if options.detached {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    let parent = std::process::id() as i32;
    command.process_group(0);
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .context("start Bubblewrap, run boxers doctor to check dependencies")?;
    drop(command);
    let pid = child.id();
    let result = (|| {
        registration.publish(&options, pid)?;
        drop(options.lock);
        event(&log, pid, "started");
        supervise(
            &mut child,
            &mut registration,
            signals,
            options.limits.timeout,
            options.detached,
        )
    })();
    match &result {
        Ok(code) => event(&log, pid, &format!("exit={code}")),
        Err(_) => {
            let _ = terminate(&mut child);
            event(&log, pid, "supervision error");
        }
    }
    result
}
