use super::*;
use std::process;
use std::thread;

fn run(dir: &Path, id: &str, command: Command, timeout: u64, detached: bool) -> Result<i32> {
    let lock = tempfile::tempfile()?;
    lock.lock()?;
    launch(
        command,
        Launch {
            instances: dir,
            id,
            log: &dir.join("events"),
            runtime: None,
            detached,
            limits: Limits {
                timeout: Some(timeout),
                ..Limits::default()
            },
            lock,
        },
    )
}

fn sandbox(program: &[&str]) -> Command {
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear().args([
        "--unshare-user",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--ro-bind",
        "/usr",
        "/usr",
    ]);
    for lib in ["/lib", "/lib64"] {
        if let Ok(target) = fs::read_link(lib) {
            cmd.arg("--symlink").arg(target).arg(lib);
        } else if Path::new(lib).is_dir() {
            cmd.args(["--ro-bind", lib, lib]);
        }
    }
    cmd.arg("--").args(program);
    cmd
}

fn pause() -> Command {
    sandbox(&["/usr/bin/sleep", "20"])
}

#[test]
fn stale_metadata_cannot_signal_pid() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("run-stale");
    fs::create_dir(&dir)?;
    let stale = Instance {
        id: "unrelated".into(),
        pid: process::id(),
        runtime: None,
        detached: false,
    };
    fs::write(dir.join("instance.json"), serde_json::to_vec(&stale)?)?;
    assert!(list(temp.path(), None)?.is_empty());
    assert_eq!(stop(temp.path(), &stale.id, true)?, 0);
    Ok(())
}

#[test]
fn refuses_unmanaged_targets() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(run(dir.path(), "a", Command::new("/usr/bin/true"), 1, false).is_err());
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.args(["--", "/usr/bin/true", "--unshare-pid", "--die-with-parent"]);
    assert!(run(dir.path(), "a", cmd, 1, false).is_err());
    Ok(())
}

#[test]
#[ignore = "needs unprivileged Bubblewrap with PID namespaces and pidfds"]
fn concurrent_stop_and_kill() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    thread::scope(|scope| -> Result<()> {
        let a = scope.spawn(|| run(path, "a", pause(), 10, false));
        let b = scope.spawn(|| run(path, "b", pause(), 10, false));
        let start = Instant::now();
        loop {
            let entries = list(path, None)?;
            if entries.len() == 2 && entries.iter().all(|e| payload(e.pid).is_some()) {
                break;
            }
            ensure!(
                start.elapsed().as_secs() < 3,
                "sandboxed test processes failed to start"
            );
            sleep(Duration::from_millis(20));
        }
        assert_eq!(stop(path, "a", false)?, 1);
        assert_eq!(a.join().unwrap()?, 143);
        assert_eq!(list(path, Some("b"))?.len(), 1);
        assert_eq!(stop(path, "b", true)?, 1);
        assert_eq!(b.join().unwrap()?, 137);
        assert!(list(path, None)?.is_empty());
        Ok(())
    })
}

#[test]
#[ignore = "needs unprivileged Bubblewrap with PID namespaces and pidfds"]
fn timeout_and_exit_status() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert_eq!(
        run(dir.path(), "a", sandbox(&["/usr/bin/false"]), 3, false)?,
        1
    );
    assert_eq!(run(dir.path(), "b", pause(), 1, false)?, 124);
    Ok(())
}

#[test]
#[ignore = "needs unprivileged Bubblewrap with PID namespaces and pidfds"]
fn detached_and_interrupt() -> Result<()> {
    if let Some(path) = env::var_os("BOXERS_PROCESS_TEST_DIR") {
        let detached = env::var_os("BOXERS_PROCESS_TEST_BG").is_some();
        if detached && let Some(code) = detach()? {
            process::exit(code);
        }
        process::exit(run(Path::new(&path), "a", pause(), 10, detached)?);
    }
    let temp = tempfile::tempdir()?;
    let path = temp.path();
    let mut cmd = Command::new(env::current_exe()?);
    cmd.args([
        "--ignored",
        "--exact",
        "processes::tests::detached_and_interrupt",
        "--nocapture",
    ])
    .env("BOXERS_PROCESS_TEST_DIR", path)
    .env_remove("BOXERS_DETACHED")
    .stdout(Stdio::null());
    let mut supervisor = cmd.spawn()?;
    let start = Instant::now();
    while list(path, None)?.is_empty() {
        ensure!(start.elapsed().as_secs() < 3, "supervisor failed to start");
        sleep(Duration::from_millis(20));
    }
    assert_eq!(
        unsafe { libc::kill(supervisor.id() as i32, libc::SIGINT) },
        0
    );
    assert_eq!(supervisor.wait()?.code(), Some(130));
    assert!(cmd.env("BOXERS_PROCESS_TEST_BG", "1").status()?.success());
    let instances = list(path, None)?;
    assert_eq!(instances.len(), 1);
    assert!(instances[0].detached);
    assert_eq!(stop(path, "a", false)?, 1);
    Ok(())
}

#[test]
#[ignore = "needs unprivileged Bubblewrap with PID namespaces and pidfds"]
fn force_terminates_descendants() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let cmd = sandbox(&["/usr/bin/timeout", "12", "/usr/bin/sleep", "15"]);
    thread::scope(|scope| -> Result<()> {
        let owner = scope.spawn(|| run(path, "a", cmd, 10, false));
        let start = Instant::now();
        let descendant = loop {
            if let Some(instance) = list(path, Some("a"))?.first()
                && let Some(init) = first_child(instance.pid)
                && let Some(guest) = first_child(init)
                && let Some(pid) = first_child(guest)
                && let Ok(fd) = pin(pid)
                && matches_pid(pid, guest, "3")
            {
                break fd;
            }
            ensure!(
                start.elapsed().as_secs() < 3,
                "sandboxed descendant failed to start"
            );
            sleep(Duration::from_millis(20));
        };
        assert_eq!(stop(path, "a", true)?, 1);
        assert_eq!(owner.join().unwrap()?, 137);
        let mut status = libc::pollfd {
            fd: descendant.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(unsafe { libc::poll(&mut status, 1, 1000) }, 1);
        assert_ne!(status.revents & libc::POLLIN, 0);
        Ok(())
    })
}
