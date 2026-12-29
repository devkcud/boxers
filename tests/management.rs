use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

struct Workspace(TempDir);

impl Workspace {
    fn new() -> Result<Self> {
        Ok(Self(
            tempfile::Builder::new().prefix("Boxers Σ ").tempdir()?,
        ))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_boxers"));
        cmd.env_clear()
            .env("HOME", self.0.path())
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .current_dir(self.0.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn json(&self, args: &[&str]) -> Result<Value> {
        let output = self.command().arg("--json").args(args).output()?;
        ensure!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    fn reject(&self, args: &[&str]) -> Result<()> {
        let output = self.command().args(args).output()?;
        ensure!(
            !output.status.success() && !output.stderr.is_empty(),
            "expected an error for {args:?}"
        );
        Ok(())
    }

    fn root(&self, name: &str) -> Result<PathBuf> {
        let info = self.json(&["info", name])?;
        let id = info["box"]["id"].as_str().unwrap();
        let root = self
            .path("data/boxers/boxes")
            .join(uuid::Uuid::parse_str(id)?.to_string());
        assert_eq!(info["box"]["root"], json!(root));
        Ok(root)
    }

    fn edit(&self, input: &str) -> Result<Output> {
        let mut child = self
            .command()
            .env("EDITOR", "/usr/bin/tee")
            .args(["config", "edit", "game"])
            .stdin(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(input.as_bytes())?;
        Ok(child.wait_with_output()?)
    }
}

#[test]
fn config_layers_and_reset() -> Result<()> {
    let ws = Workspace::new()?;
    ws.json(&["create", "default"])?;
    let cfg = ws.json(&["config", "show", "default"])?;
    assert_eq!(cfg["network"]["enabled"], false);
    assert_eq!(cfg["box"]["runner"], "proton");
    let global = ws.path("config/boxers/config.toml");
    fs::write(
        &global,
        "schema_version=1\n[box]\nrunner='wine'\n[network]\nenabled=true\n[graphics]\ngpu=false\n[environment]\nDXVK_LOG_LEVEL='info'",
    )?;
    ws.json(&["create", "game"])?;
    ws.json(&["create", "pinned", "--proton", "GE-Proton10-12"])?;
    ws.json(&["config", "set", "game", "network.enabled", "false"])?;
    ws.json(&["config", "set", "game", "graphics.backend", "x11"])?;
    ws.json(&[
        "config",
        "set",
        "game",
        "environment.DXVK_LOG_LEVEL",
        "warn",
    ])?;
    let cfg = ws.json(&["config", "show", "game"])?;
    assert_eq!(cfg["box"]["runner"], "wine");
    assert_eq!(cfg["network"]["enabled"], false);
    assert_eq!(cfg["graphics"], json!({"gpu":false, "backend":"x11"}));
    assert_eq!(cfg["environment"]["DXVK_LOG_LEVEL"], "warn");
    for (key, value) in [
        ("environment.LD_PRELOAD", "bad"),
        ("box.name", "renamed"),
        ("graphics.backend", "automatic"),
        ("network.enabled", "yes"),
        ("audio.microphone", "false"),
        ("sandbox.private_pid", "false"),
    ] {
        ws.reject(&["config", "set", "game", key, value])?;
    }
    ws.reject(&["config", "reset", "game"])?;
    assert_eq!(ws.json(&["config", "show", "game"])?, cfg);
    ws.json(&["config", "reset", "game", "--yes"])?;
    let cfg = ws.json(&["config", "show", "game"])?;
    assert_eq!(cfg["network"]["enabled"], true);
    assert_eq!(cfg["graphics"]["backend"], "wayland");
    assert_eq!(cfg["environment"]["DXVK_LOG_LEVEL"], "info");
    fs::write(
        &global,
        "schema_version=1\n[runner]\nversion='GE-Proton10-14'",
    )?;
    let pinned = ws.json(&["config", "show", "pinned"])?;
    assert_eq!(pinned["box"]["runner"], "proton");
    assert_eq!(pinned["runner"]["version"], "GE-Proton10-12");
    fs::write(&global, "schema_version=999")?;
    ws.reject(&["config", "show", "game"])?;
    Ok(())
}

#[test]
fn config_editor_replaces_only_valid_local_settings() -> Result<()> {
    let ws = Workspace::new()?;
    ws.json(&["create", "game", "--runner", "wine"])?;
    let file = ws.root("game")?.join("config.toml");
    let text = "schema_version=1\n[box]\nname='game'\nrunner='wine'\n[network]\nenabled=true\n";
    let edited = ws.edit(text)?;
    assert!(
        edited.status.success(),
        "{}",
        String::from_utf8_lossy(&edited.stderr)
    );
    assert_eq!(
        ws.json(&["config", "show", "game"])?["network"]["enabled"],
        true
    );
    let valid = fs::read(&file)?;
    for bad in [
        text.replace("game", "other"),
        text.replace("version=1", "version=2"),
        text.replace("enabled=true", "enable=true"),
        format!("{text}[environment]\nWINEPREFIX='/tmp'"),
        format!("{text}invalid TOML"),
    ] {
        assert!(!ws.edit(&bad)?.status.success());
        assert_eq!(fs::read(&file)?, valid);
    }
    assert!(
        !ws.command()
            .env("VISUAL", "/usr/bin/false")
            .args(["config", "edit", "game"])
            .status()?
            .success()
    );
    assert_eq!(fs::read(file)?, valid);
    Ok(())
}

#[test]
fn concurrent_creates_and_atomic_config_writes() -> Result<()> {
    let ws = Workspace::new()?;
    let creates = (0..6)
        .map(|_| {
            ws.command()
                .args(["create", "race", "--runner", "wine"])
                .spawn()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut wins = 0;
    for child in creates {
        let output = child.wait_with_output()?;
        if output.status.success() {
            wins += 1;
        } else {
            assert!(String::from_utf8_lossy(&output.stderr).contains("already exists"));
        }
    }
    assert_eq!(wins, 1);
    assert_eq!(ws.json(&["list"])?.as_array().unwrap().len(), 1);
    let path = ws.root("race")?.join("config.toml");
    let mut original = File::open(&path)?;
    let before = fs::read(&path)?;
    let writes = (0..8)
        .map(|i| {
            ws.command()
                .args([
                    "config",
                    "set",
                    "race",
                    &format!("environment.CASE_{i}"),
                    "saved",
                ])
                .spawn()
        })
        .collect::<Result<Vec<_>, _>>()?;
    for child in writes {
        let output = child.wait_with_output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let _: toml::Value = toml::from_str(&fs::read_to_string(&path)?)?;
    }
    let cfg = ws.json(&["config", "show", "race"])?;
    for i in 0..8 {
        assert_eq!(cfg["environment"][format!("CASE_{i}")], "saved");
    }
    let mut unchanged = Vec::new();
    original.read_to_end(&mut unchanged)?;
    assert_eq!(unchanged, before);
    assert_ne!(original.metadata()?.ino(), path.metadata()?.ino());
    assert_eq!(path.metadata()?.mode() & 0o777, 0o600);
    Ok(())
}

#[test]
fn stable_ids_clone_and_safe_deletion() -> Result<()> {
    let ws = Workspace::new()?;
    for bad in ["", ".", "..", ".hidden", "two/parts", "../outside"] {
        ws.reject(&["create", bad])?;
    }
    ws.json(&["create", "first", "--runner", "wine"])?;
    let root = ws.root("first")?;
    for dir in ["home", "prefix", "applications", "imports", "data", "cache"] {
        assert_eq!(root.join(dir).metadata()?.mode() & 0o777, 0o700);
    }
    let outside = ws.path("outside");
    fs::create_dir(&outside)?;
    fs::write(outside.join("sentinel"), "host")?;
    let relative = Path::new("prefix/Installed Ω data");
    fs::write(root.join(relative), "first")?;
    symlink(&outside, root.join("prefix/link"))?;
    ws.json(&["rename", "first", "new"])?;
    ws.reject(&["info", "first"])?;
    assert_eq!(ws.root("new")?, root);
    ws.json(&["clone", "new", "copy"])?;
    let copy = ws.root("copy")?;
    assert_ne!(copy, root);
    assert_eq!(fs::read_link(copy.join("prefix/link"))?, outside);
    assert_eq!(fs::read_to_string(copy.join(relative))?, "first");
    fs::write(copy.join(relative), "copy")?;
    assert_eq!(fs::read_to_string(root.join(relative))?, "first");
    ws.reject(&["rename", "new", "copy"])?;
    ws.reject(&["destroy", outside.to_str().unwrap(), "--yes"])?;
    ws.reject(&["destroy", "new"])?;
    assert!(root.exists());
    ws.json(&["destroy", "new", "--yes"])?;
    assert!(!root.exists() && copy.exists());
    ws.json(&["destroy", "copy", "--yes"])?;
    assert_eq!(ws.json(&["list"])?, json!([]));
    assert_eq!(fs::read_to_string(outside.join("sentinel"))?, "host");
    Ok(())
}

#[test]
fn permission_boundaries_and_revocation() -> Result<()> {
    let ws = Workspace::new()?;
    ws.json(&["create", "game", "--runner", "wine"])?;
    let source = ws.path("Game files 雪");
    fs::create_dir(&source)?;
    fs::create_dir(ws.path("other"))?;
    symlink(&source, ws.path("link"))?;
    let grant = [
        "permissions",
        "grant",
        "game",
        "Game files 雪",
        "--read-only",
    ];
    ws.json(&grant)?;
    let list = ["permissions", "list", "game"];
    let original =
        json!([{"source": source, "destination":"/mnt/Game files 雪", "access":"read-only"}]);
    assert_eq!(ws.json(&list)?, original);
    ws.reject(&grant)?;
    for forbidden in [
        "/",
        ".",
        "data/boxers",
        "config/boxers",
        "run/boxers",
        "link",
        "other/../other",
    ] {
        ws.reject(&["permissions", "grant", "game", forbidden, "--read-write"])?;
    }
    for destination in [
        "/etc",
        "/mnt",
        "/mnt/a/b",
        "/mnt/../tmp",
        "/mnt/Game files 雪",
        "/home/player",
    ] {
        ws.reject(&[
            "permissions",
            "grant",
            "game",
            "other",
            "--destination",
            destination,
        ])?;
    }
    assert_eq!(ws.json(&list)?, original);
    ws.json(&[
        "permissions",
        "grant",
        "game",
        "other",
        "--destination",
        "/mnt/shared",
        "--read-write",
    ])?;
    ws.json(&["permissions", "revoke", "game", "Game files 雪"])?;
    assert_eq!(
        ws.json(&list)?,
        json!([{"source":ws.path("other"),"destination":"/mnt/shared","access":"read-write"}])
    );
    ws.reject(&["permissions", "revoke", "game", "Game files 雪"])?;
    ws.json(&["permissions", "revoke", "game", "other"])?;
    assert_eq!(ws.json(&list)?, json!([]));
    Ok(())
}

#[test]
fn logs_follow_the_id_and_escape_terminal_controls() -> Result<()> {
    let ws = Workspace::new()?;
    ws.json(&["create", "game", "--runner", "wine"])?;
    assert_eq!(ws.json(&["logs", "game"])?, json!([]));
    let info = ws.json(&["info", "game"])?;
    let id = info["box"]["id"].as_str().unwrap();
    let log = ws.path("state/boxers/logs").join(format!("{id}.log"));
    fs::write(log, "started\n\x1b[31mexit=1\n")?;
    ws.json(&["rename", "game", "new"])?;
    assert_eq!(
        ws.json(&["logs", "new"])?,
        json!(["started", "\x1b[31mexit=1"])
    );
    let output = ws.command().args(["logs", "new"]).output()?;
    assert!(output.status.success());
    assert!(!output.stdout.contains(&0x1b));
    assert!(String::from_utf8(output.stdout)?.contains("exit=1"));
    Ok(())
}
