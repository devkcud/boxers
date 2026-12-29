use anyhow::{Context, Result, ensure};
use std::{
    env,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn session(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_boxers"));
    cmd.env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CACHE_HOME", home.join("cache"));
    cmd
}

fn check(flags: &[&str], script: &str) -> Result<()> {
    env::var_os("XDG_RUNTIME_DIR").context("needs a local graphical login")?;
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let name = format!("session-{}", uuid::Uuid::new_v4());
    ensure!(
        session(home)
            .args(["create", &name, "--runner", "wine"])
            .status()?
            .success(),
        "setup failed"
    );
    let mut child = session(home)
        .args(["shell", &name, "--timeout", "30"])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(script.as_bytes())?;
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "{}: {} {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

#[test]
#[ignore = "needs a Wayland session, PulseAudio compatibility socket, wayland-info, pactl and a Vulkan GPU"]
fn wayland_gpu_pulse() -> Result<()> {
    check(
        &["--wayland"],
        r#"
set -eu
test -z "${DISPLAY-}"
test -S "$XDG_RUNTIME_DIR/wayland-0"
test -S "$XDG_RUNTIME_DIR/pulse/native"
test ! -e "$XDG_RUNTIME_DIR/bus"
test ! -e /dev/input
test ! -e /dev/snd
wayland-info >/dev/null
pactl info >/dev/null
vulkaninfo --summary > /tmp/vk
cat /tmp/vk
grep -Eq 'DISCRETE_GPU|INTEGRATED_GPU' /tmp/vk
"#,
    )
}

#[test]
#[ignore = "needs a local X11 session with glxinfo"]
fn x11_gl() -> Result<()> {
    check(
        &["--x11", "--no-audio"],
        r#"
set -eu
test -z "${WAYLAND_DISPLAY-}"
test ! -e "$XDG_RUNTIME_DIR/pulse/native"
glxinfo -B
"#,
    )
}

#[test]
#[ignore = "requires systemd 254+ user scopes and delegated cgroups v2"]
fn systemd_limits() -> Result<()> {
    check(
        &[
            "--headless",
            "--no-gpu",
            "--no-audio",
            "--memory",
            "512M",
            "--tasks",
            "128",
            "--cpu-quota",
            "150%",
        ],
        "exit 0\n",
    )
}
