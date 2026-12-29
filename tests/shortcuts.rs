use anyhow::{Result, ensure};
use boxers::{apps::Apps, runners::Target};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempDir;

const EXE: &str = r"C:\Games\Example Ω\game.exe";

struct Fixture {
    home: TempDir,
    id: String,
}

impl Fixture {
    fn new() -> Result<Self> {
        let mut data = Self {
            home: tempfile::Builder::new()
                .prefix("Shortcut tests ")
                .tempdir()?,
            id: String::new(),
        };
        data.json(&["create", "sample", "--runner", "wine"])?;
        let info = data.json(&["info", "sample"])?;
        data.id = info["box"]["id"].as_str().unwrap().into();
        Ok(data)
    }

    fn command(&self) -> Command {
        let home = self.home.path();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_boxers"));
        cmd.env_clear()
            .env("HOME", home)
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_RUNTIME_DIR", home.join("runtime"))
            .env("FAKE_SECRET", "host-sensitive")
            .current_dir(home)
            .stdin(Stdio::null())
            .arg("--json");
        cmd
    }

    fn json(&self, args: &[&str]) -> Result<Value> {
        let output = self.command().args(args).output()?;
        let err = String::from_utf8(output.stderr)?;
        let out = String::from_utf8(output.stdout)?;
        ensure!(
            !out.contains("-sensitive") && !err.contains("-sensitive"),
            "sensitive value in diagnostics"
        );
        ensure!(output.status.success(), "command failed: {err}");
        Ok(serde_json::from_str(&out)?)
    }

    fn reject(&self, args: &[&str]) -> Result<()> {
        let output = self.command().args(args).output()?;
        ensure!(
            !output.status.success() && !output.stderr.is_empty(),
            "accepted {args:?}"
        );
        Ok(())
    }

    fn root(&self) -> PathBuf {
        self.home.path().join("data/boxers/boxes").join(&self.id)
    }

    fn desktop(&self, app: &str) -> PathBuf {
        self.home
            .path()
            .join("data/applications")
            .join(format!("boxers-{}-{app}.desktop", self.id))
    }
}

#[test]
fn shortcuts_are_private_and_require_confirmation_to_remove() -> Result<()> {
    let data = Fixture::new()?;
    let list = ["app", "list", "sample"];
    assert_eq!(data.json(&list)?, json!([]));
    for invalid in [
        "",
        "../unsafe",
        "/path",
        "name%f",
        "bad name",
        "a\nExec=bad",
    ] {
        data.reject(&["app", "add", "sample", invalid, EXE, "--desktop"])?;
    }
    data.reject(&[
        "app",
        "add",
        "sample",
        "bad",
        EXE,
        "--icon",
        "x\nExec=bad",
        "--desktop",
    ])?;
    data.reject(&[
        "app",
        "add",
        "sample",
        "bad",
        EXE,
        "--env",
        "LD_PRELOAD=bad",
    ])?;
    let add = ["app", "add", "sample", "play", EXE];
    data.json(&add)?;
    data.reject(&add)?;
    assert!(!data.desktop("play").exists());
    data.reject(&["app", "remove", "sample", "play"])?;
    assert_eq!(data.json(&list)?, json!(["play"]));
    data.json(&["app", "remove", "sample", "play", "--yes"])?;
    assert_eq!(data.json(&list)?, json!([]));
    data.reject(&["app", "remove", "sample", "play", "--yes"])?;
    Ok(())
}

#[test]
fn menu_entry_uses_only_validated_names_and_stable_id() -> Result<()> {
    let data = Fixture::new()?;
    data.json(&[
        "app",
        "add",
        "sample",
        "play",
        EXE,
        "--desktop",
        "--icon",
        "sample-icon",
        "--",
        "%F",
        "x\nExec=bad",
    ])?;
    let file = data.desktop("play");
    let text = fs::read_to_string(&file)?;
    let commands: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("Exec="))
        .collect();
    assert_eq!(
        commands,
        [format!("Exec=boxers app run {} play --by-id", data.id)]
    );
    assert!(text.lines().any(|line| line == "Icon=sample-icon"));
    assert!(!text.contains(EXE) && !text.contains("%F") && !text.contains("bad"));
    data.json(&["rename", "sample", "renamed"])?;
    assert_eq!(fs::read_to_string(&file)?, text);
    data.reject(&["app", "remove", "renamed", "play"])?;
    assert!(file.is_file());
    data.json(&["app", "remove", "renamed", "play", "--yes"])?;
    assert!(!file.exists());
    Ok(())
}

#[test]
fn destroy_preserves_user_changes_to_exported_entries() -> Result<()> {
    let data = Fixture::new()?;
    for app in ["user", "auto"] {
        data.json(&["app", "add", "sample", app, EXE, "--desktop"])?;
        assert!(data.desktop(app).is_file());
    }
    fs::write(data.desktop("user"), "manually changed")?;
    data.json(&["destroy", "sample", "--yes"])?;
    assert_eq!(
        fs::read_to_string(data.desktop("user"))?,
        "manually changed"
    );
    assert!(!data.desktop("auto").exists());
    Ok(())
}

#[test]
fn non_utf8_paths_and_arguments_round_trip_through_toml() -> Result<()> {
    let data = Fixture::new()?;
    let path = OsString::from_vec(b"installer \xff.exe".to_vec());
    let arg = OsString::from_vec(b"a\x80b".to_vec());
    let result = data
        .command()
        .args(["app", "add", "sample", "install"])
        .arg(&path)
        .args(["--", "雪", ""])
        .arg(&arg)
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let db: Apps = toml::from_str(&fs::read_to_string(data.root().join("apps.toml"))?)?;
    let request = db.apps["install"].request(&[]);
    let Target::Program(file) = request.target else {
        panic!("expected a program")
    };
    assert_eq!(file, data.home.path().join(path));
    assert_eq!(
        request.arguments,
        [OsString::from("雪"), OsString::new(), arg]
    );
    Ok(())
}

#[test]
#[ignore = "requires system Wine for dry-run command resolution"]
fn shortcut_launch_applies_overrides_without_changing_box() -> Result<()> {
    let data = Fixture::new()?;
    data.json(&[
        "app",
        "add",
        "sample",
        "play",
        EXE,
        "--online",
        "--headless",
        "--no-audio",
        "--no-gpu",
        "--cwd",
        r"C:\Games\Example Ω",
        "--env",
        "FEATURE=shortcut-sensitive",
        "--",
        "a b",
        "雪",
        "",
        r#""quoted""#,
    ])?;
    data.json(&["rename", "sample", "new"])?;
    let stored = data.json(&["app", "run", &data.id, "play", "--by-id", "--dry-run"])?;
    assert_eq!(stored["box"]["name"], "new");
    assert_eq!(stored["network"], "host");
    assert_eq!(stored["cwd"], "/prefix/drive_c/Games/Example Ω");
    assert_eq!(stored["environment"]["FEATURE"], "<redacted>");
    assert_eq!(stored["environment"]["LIBGL_ALWAYS_SOFTWARE"], "1");
    for key in ["DISPLAY", "WAYLAND_DISPLAY", "PULSE_SERVER", "FAKE_SECRET"] {
        assert!(stored["environment"].get(key).is_none());
    }
    let launch = data.json(&[
        "app",
        "run",
        "new",
        "play",
        "--dry-run",
        "--offline",
        "--cwd",
        "/applications",
        "--env",
        "EXTRA=flag-sensitive",
        "--",
        "--online",
        "'literal'",
        "$HOME",
    ])?;
    assert_eq!(launch["network"], "private");
    assert_eq!(launch["cwd"], "/applications");
    assert_eq!(launch["environment"]["EXTRA"], "<redacted>");
    let args = launch["command"].as_array().unwrap();
    assert_eq!(
        &args[args.len() - 8..],
        json!([
            EXE,
            "a b",
            "雪",
            "",
            r#""quoted""#,
            "--online",
            "'literal'",
            "$HOME"
        ])
        .as_array()
        .unwrap()
    );
    assert_eq!(
        data.json(&["config", "show", "new"])?["network"]["enabled"],
        false
    );
    assert_eq!(
        data.json(&["app", "run", "new", "play", "--dry-run"])?,
        stored
    );
    Ok(())
}

#[test]
#[ignore = "requires system Wine for dry-run command resolution"]
fn external_msi_exposes_only_the_file_unless_requested() -> Result<()> {
    let data = Fixture::new()?;
    let dir = data.home.path().join("setup files");
    fs::create_dir(&dir)?;
    let path = dir.join("Installer 雪.MsI");
    fs::write(&path, "inert")?;
    fs::write(dir.join("unrelated.txt"), "private")?;
    let mut args = vec![
        "run",
        "sample",
        "--dry-run",
        "--headless",
        "--no-gpu",
        "--no-audio",
        "--env",
        "FEATURE=launch-sensitive",
    ];
    for adjacent in [false, true] {
        if adjacent {
            args.push("--adjacent");
        }
        let mut flags = args.clone();
        flags.extend([
            path.to_str().unwrap(),
            "--",
            "/quiet",
            "INSTALLDIR=C:\\Program Files\\Example",
        ]);
        let plan = data.json(&flags)?;
        let command = plan["command"].as_array().unwrap();
        assert_eq!(
            &command[command.len() - 5..],
            json!([
                "msiexec",
                "/i",
                "/input/Installer 雪.MsI",
                "/quiet",
                r"INSTALLDIR=C:\Program Files\Example"
            ])
            .as_array()
            .unwrap()
        );
        assert_eq!(plan["environment"]["FEATURE"], "<redacted>");
        assert_eq!(plan["network"], "private");
        let input: Vec<_> = plan["mounts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| Path::new(m["destination"].as_str().unwrap()).starts_with("/input"))
            .collect();
        let (src, dst) = if adjacent {
            (&dir, "/input")
        } else {
            (&path, "/input/Installer 雪.MsI")
        };
        assert_eq!(
            input,
            [&json!({"source":src,"destination":dst,"access":"read-only"})]
        );
    }
    assert_eq!(data.json(&["ps"])?, json!([]));
    assert_eq!(fs::read_dir(data.root().join("prefix"))?.count(), 0);
    Ok(())
}
