use anyhow::{Result, ensure};
use std::{fs, path::Path, process::Command};

#[test]
#[ignore = "requires native Wine, MinGW with MSI headers and offline Bubblewrap"]
fn install_msi_in_prefix() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    let exe = home.join("generate.exe");
    ensure!(
        Command::new("x86_64-w64-mingw32-gcc")
            .args(["-Os", "-s", "tests/msi.c", "-lmsi", "-o"])
            .arg(&exe)
            .status()?
            .success(),
        "MSI generator build failed"
    );
    let invoke = |args: &[&str]| -> Result<Vec<u8>> {
        let out = Command::new(env!("CARGO_BIN_EXE_boxers"))
            .env_clear()
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", home.join("run"))
            .current_dir(home)
            .args(args)
            .output()?;
        ensure!(
            out.status.success(),
            "{args:?} {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(out.stdout)
    };
    invoke(&["create", "msi", "--runner", "wine"])?;
    let info: serde_json::Value = serde_json::from_slice(&invoke(&["info", "msi", "--json"])?)?;
    let drive = Path::new(info["box"]["root"].as_str().unwrap()).join("prefix/drive_c");
    let run = [
        "run",
        "msi",
        "--headless",
        "--no-audio",
        "--no-gpu",
        "--timeout",
        "60",
    ];
    invoke(&[run.as_slice(), &["./generate.exe"]].concat())?;
    let marker = drive.join("BXMSI");
    assert!(!marker.exists());
    let msi = home.join("Boxers Test.msi");
    fs::copy(drive.join("Boxers Test.msi"), &msi)?;
    invoke(
        &[
            run.as_slice(),
            &["./Boxers Test.msi", "--", "/qn", r"ROOTDRIVE=C:\"],
        ]
        .concat(),
    )?;
    assert!(marker.is_dir());
    Ok(())
}
