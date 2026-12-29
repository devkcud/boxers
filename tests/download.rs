use anyhow::{Result, ensure};
use std::{fs, process::Command};

#[test]
#[ignore = "downloads a GE-Proton archive and Steam Linux Runtime, requires HTTPS access and several GiB of space"]
fn install_ge_proton() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    if let Some(cache) = std::env::var_os("BOXERS_TEST_ARCHIVES") {
        let dest = home.join(".cache/boxers/downloads");
        boxers::platform::private(&dest)?;
        for item in fs::read_dir(cache)? {
            let item = item?;
            if item.file_type()?.is_file()
                && item
                    .file_name()
                    .as_encoded_bytes()
                    .iter()
                    .all(u8::is_ascii_hexdigit)
            {
                fs::hard_link(item.path(), dest.join(item.file_name()))?;
            }
        }
    }
    let run = |args: &[&str]| -> Result<()> {
        let status = Command::new(env!("CARGO_BIN_EXE_boxers"))
            .env_clear()
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", home.join("run"))
            .args(args)
            .status()?;
        ensure!(status.success(), "failed {args:?}: {status}");
        Ok(())
    };
    run(&["runtime", "install", "ge-proton"])?;
    run(&["create", "game"])?;
    run(&["config", "set", "game", "graphics.backend", "headless"])?;
    run(&["config", "set", "game", "graphics.gpu", "false"])?;
    run(&["config", "set", "game", "audio.enabled", "false"])?;
    run(&["doctor", "game"])?;
    let apps = home.join(".local/share/boxers/boxes");
    let root = fs::read_dir(apps)?.next().unwrap()?.path();
    let setup = home.join("setup.exe");
    ensure!(
        Command::new("x86_64-w64-mingw32-gcc")
            .args(["-Os", "-s", "tests/setup.c", "-o"])
            .arg(&setup)
            .status()?
            .success(),
        "compile test installer with MinGW"
    );
    fs::write(home.join("private.txt"), "private")?;
    run(&[
        "run",
        "game",
        "--timeout",
        "120",
        setup.to_str().unwrap(),
        "--",
        "--install",
    ])?;
    assert!(root.join("prefix/drive_c/Example/game.exe").exists());
    run(&[
        "app",
        "add",
        "game",
        "test",
        r"C:\Example\game.exe",
        "--",
        "argument with spaces",
    ])?;
    run(&["app", "run", "game", "test", "--timeout", "120"])?;
    assert!(root.join("prefix/drive_c/launched.txt").exists());
    run(&["permissions", "list", "game"])?;
    run(&["ps"])?;
    run(&["stop", "game"])?;
    run(&["destroy", "game", "--yes"])?;
    assert!(!root.exists());
    Ok(())
}
