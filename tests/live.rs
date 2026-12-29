use anyhow::{Context, Result, ensure};
use boxers::{
    boxes,
    config::{Backend, Runner},
    platform::Paths,
    processes::{self, Launch, Limits},
    runners::{self, Request, Target},
    runtime,
};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::{fs::symlink, net::UnixListener},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn paths(root: &Path) -> Result<Paths> {
    let p = Paths {
        home: root.to_owned(),
        config: root.join("config"),
        data: root.join("fixture/boxers"),
        cache: root.join("cache"),
        desktop: root.join("applications"),
        state: root.join("state"),
        run: root.join("run/boxers"),
    };
    p.init()?;
    Ok(p)
}

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_boxers"));
    cmd.env_clear()
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_DATA_HOME", home.join("share"))
        .env("SSH_AUTH_SOCK", home.join("agent"))
        .env("FAKE_SECRET", "never-inherit")
        .env("HTTPS_PROXY", "http://invalid")
        .env("WINEDEBUG", "sensitive")
        .env("BOXERS_TEST_PARENT", std::process::id().to_string());
    cmd
}

fn invoke(home: &Path, args: &[&str]) -> Result<Output> {
    let out = cli(home).args(args).output()?;
    ensure!(
        out.status.success(),
        "{args:?}: {} {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out)
}

fn shell(home: &Path, script: &str, flags: &[&str]) -> Result<Output> {
    let mut child = cli(home)
        .args([
            "shell",
            "one",
            "--headless",
            "--no-gpu",
            "--no-audio",
            "--timeout",
            "15",
        ])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(script.as_bytes())?;
    Ok(child.wait_with_output()?)
}

#[test]
#[ignore = "requires Bubblewrap, offline user and network namespaces, and filesystem Unix sockets"]
fn isolation() -> Result<()> {
    sentinels(true)
}

#[test]
#[ignore = "requires unprivileged Bubblewrap, tests only non-network isolation"]
fn filesystem_and_process_isolation() -> Result<()> {
    sentinels(false)
}

fn sentinels(offline: bool) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let _agent = if offline {
        Some(UnixListener::bind(home.join("agent"))?)
    } else {
        fs::write(home.join("agent"), "sentinel")?;
        None
    };
    for dir in [".ssh", "ro", "rw"] {
        fs::create_dir(home.join(dir))?;
    }
    for file in [".ssh/id_test", "sentinel", "ro/readme", "rw/readme"] {
        fs::write(home.join(file), "safe")?;
    }
    for name in ["one", "two"] {
        invoke(home, &["create", name, "--runner", "wine"])?;
    }
    let root = |name: &str| -> Result<PathBuf> {
        let info: serde_json::Value =
            serde_json::from_slice(&invoke(home, &["info", name, "--json"])?.stdout)?;
        Ok(PathBuf::from(info["box"]["root"].as_str().unwrap()))
    };
    let one = root("one")?;
    let two = root("two")?;
    let before = fs::read(one.join("config.toml"))?;
    fs::write(two.join("home/private"), "private")?;
    symlink(home, one.join("prefix/host"))?;
    symlink(one.join("config.toml"), one.join("home/trap"))?;
    for (dir, access) in [("ro", "--read-only"), ("rw", "--read-write")] {
        invoke(
            home,
            &[
                "permissions",
                "grant",
                "one",
                home.join(dir).to_str().unwrap(),
                access,
            ],
        )?;
    }
    let after = fs::read(one.join("config.toml"))?;
    assert_ne!(before, after);
    let script = r#"
set -eu
test "$HOME" = /home/player
test -z "${FAKE_SECRET-}${SSH_AUTH_SOCK-}${HTTPS_PROXY-}${WINEDEBUG-}${BOXERS_TEST_PARENT-}"

test ! -e /run/dbus/system_bus_socket
test ! -e /dev/input
test ! -e /dev/dri
test ! -e /prefix/host/sentinel
test ! -e "$HOME/trap"
test ! -e "$SENTINEL/sentinel"
test ! -e "$SENTINEL/agent"
test ! -e "$SENTINEL/.ssh/id_test"
test ! -e "$OTHER/home/private"
test ! -e "$TRUSTED/config.toml"
test ! -e "/proc/$HOSTPID/cmdline"
test "$(cat /mnt/ro/readme)" = safe
if echo bad >/mnt/ro/readme; then exit 11; fi
if echo bad >"$SENTINEL/sentinel"; then exit 12; fi
if echo bad >"$HOME/trap"; then exit 13; fi
if test "$EXPECT" = offline; then
test ! -e /etc/resolv.conf
python3 - <<'PYTHON'
import errno, socket
with socket.socket() as sock:
    sock.settimeout(1)
    assert sock.connect_ex(("192.0.2.1", 80)) == errno.ENETUNREACH
PYTHON
test -z "$(awk 'NR>1 {print}' /proc/net/route)"
test "$(readlink /proc/self/ns/net)" != "$HOSTNET"
fi
echo ok >/mnt/rw/readme
echo saved >"$HOME/state"
echo temporary >/tmp/data
exit 29
"#;
    let host_net = fs::read_link("/proc/self/ns/net")?;
    let vars = [
        format!("SENTINEL={}", home.display()),
        format!("OTHER={}", two.display()),
        format!("TRUSTED={}", one.display()),
        format!("HOSTPID={}", std::process::id()),
        format!("HOSTNET={}", host_net.display()),
    ];
    let mut flags = vars
        .iter()
        .flat_map(|s| ["--env", s.as_str()])
        .collect::<Vec<_>>();
    flags.extend(if offline {
        ["--offline", "--env", "EXPECT=offline"]
    } else {
        ["--online", "--env", "EXPECT=online"]
    });
    let out = shell(home, script, &flags)?;
    ensure!(
        out.status.code() == Some(29),
        "guest status {}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(home.join("sentinel"))?, b"safe");
    assert_eq!(fs::read(home.join("ro/readme"))?, b"safe");
    assert_eq!(fs::read(home.join("rw/readme"))?, b"ok\n");
    assert_eq!(fs::read(one.join("config.toml"))?, after);
    let out = shell(
        home,
        "test ! -e /tmp/data && test \"$(cat state)\" = saved\n",
        &flags,
    )?;
    ensure!(out.status.success(), "persistence check failed");
    Ok(())
}

fn smoke(runner: Runner) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let p = paths(dir.path())?;
    let lock = p.lock()?;
    let proton = if runner == Runner::Proton {
        let rt = runtime::installed(&p.proton())?
            .into_iter()
            .find(|r| {
                r.version.starts_with("GE-Proton")
                    && runners::umu::find(&r.path, &p.steam()).is_ok()
            })
            .context("need local GE-Proton with matching Steam Linux Runtime")?;
        Some(rt.path)
    } else {
        None
    };
    let b = boxes::create(
        &p,
        "smoke",
        Some(runner),
        proton.as_deref().and_then(Path::to_str),
    )?;
    let mut cfg = b.config.clone();
    cfg.graphics.backend = Backend::Headless;
    cfg.graphics.gpu = false;
    cfg.audio.enabled = false;
    fs::write(dir.path().join("sentinel"), "host")?;
    let secret = format!("Z:{}", dir.path().join("sentinel").display()).replace('/', "\\");
    cfg.environment.insert("SECRET_PATH".into(), secret);
    let cmd = r#"if exist "%SECRET_PATH%" (exit 17) else (echo isolated>C:\boxers.txt)"#;
    let log = dir.path().join("stderr");
    let code = if runner == Runner::Wine {
        drop(lock);

        let status = cli(dir.path())
            .env("XDG_DATA_HOME", dir.path().join("fixture"))
            .args([
                "cmd",
                "smoke",
                "--headless",
                "--no-audio",
                "--no-gpu",
                "--timeout",
                "120",
                "--env",
            ])
            .arg(format!("SECRET_PATH={}", cfg.environment["SECRET_PATH"]))
            .args(["--", "/d", "/c", cmd])
            .stderr(File::create(&log)?)
            .status()?;
        status.code().context("Wine test interrupted")?
    } else {
        let request = Request {
            target: Target::Cmd,
            arguments: vec!["/d".into(), "/c".into(), cmd.into()],
            cwd: None,
        };
        let plan = runners::plan(&p, &b, &cfg, request, false)?;

        let mut command = plan.command()?;
        command.stderr(File::create(&log)?).stdin(Stdio::null());
        processes::launch(
            command,
            Launch {
                instances: &p.instances(),
                id: b.id(),
                log: &dir.path().join("events"),
                runtime: proton.as_deref(),
                detached: false,
                limits: Limits {
                    timeout: Some(120),
                    ..Limits::default()
                },
                lock,
            },
        )?
    };
    let marker = b.root().join("prefix/drive_c/boxers.txt");
    if code != 0 || !marker.exists() {
        let text = fs::read_to_string(log)?;
        let lines = text
            .lines()
            .filter(|s| {
                !s.contains("hard link")
                    && !s.contains("hardlink")
                    && !s.contains("Falling back to copying")
                    && !s.contains("For best results")
            })
            .collect::<Vec<_>>();
        anyhow::bail!(
            "guest code {code}, marker {}\n{}",
            marker.exists(),
            lines[lines.len().saturating_sub(35)..].join("\n")
        );
    }
    assert!(fs::read_to_string(marker)?.contains("isolated"));
    assert!(b.root().join("prefix/system.reg").is_file());
    Ok(())
}

#[test]
#[ignore = "requires native Wine and offline Bubblewrap"]
fn wine_prefix_and_windows_isolation() -> Result<()> {
    smoke(Runner::Wine)
}

#[test]
#[ignore = "requires UMU, local GE-Proton, Steam Linux Runtime and offline nested Bubblewrap"]
fn proton_prefix_and_windows_isolation() -> Result<()> {
    smoke(Runner::Proton)
}

#[test]
#[ignore = "requires Wine, MinGW, pidfds and offline Bubblewrap"]
fn detached_windows_lifecycle() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    invoke(home, &["create", "one", "--runner", "wine"])?;
    let file = home.join("setup.exe");
    ensure!(
        Command::new("x86_64-w64-mingw32-gcc")
            .args(["-Os", "-s", "tests/setup.c", "-o"])
            .arg(&file)
            .status()?
            .success(),
        "fixture build failed"
    );
    let flags = ["--headless", "--no-gpu", "--no-audio", "--timeout", "90"];
    let mut install = vec!["run", "one", file.to_str().unwrap()];
    install.extend(flags);
    install.extend(["--", "--install"]);
    invoke(home, &install)?;
    let exe = r"C:\Example\game.exe";
    let mut args = vec!["run", "one", exe];
    args.extend(flags);
    let out = cli(home).args(&args).output()?;
    assert_eq!(out.status.code(), Some(6));
    args.extend(["--detach", "--", "--wait"]);
    invoke(home, &args)?;
    invoke(home, &["rename", "one", "two"])?;
    let instances = || -> Result<Vec<serde_json::Value>> {
        Ok(serde_json::from_slice(
            &invoke(home, &["ps", "two", "--json"])?.stdout,
        )?)
    };
    assert_eq!(instances()?.len(), 1);
    assert!(
        !cli(home)
            .args(["destroy", "two", "--yes"])
            .output()?
            .status
            .success()
    );
    assert!(
        !cli(home)
            .env("XDG_RUNTIME_DIR", home.join("separate"))
            .args(["clone", "two", "copy"])
            .output()?
            .status
            .success()
    );
    invoke(home, &["stop", "two"])?;
    assert!(instances()?.is_empty());
    invoke(home, &["destroy", "two", "--yes"])?;
    Ok(())
}
