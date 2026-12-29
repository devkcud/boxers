use super::*;
use crate::{
    boxes,
    config::{Backend, Runner},
};
use std::{
    fs,
    os::unix::{ffi::OsStringExt, fs::symlink},
    process::Stdio,
};

fn setup(home: &Path) -> Result<(Paths, BoxDir)> {
    let p = Paths {
        home: home.into(),
        data: home.join("data"),
        config: home.join("config"),
        state: home.join("state"),
        run: home.join("run"),
        cache: home.join("cache"),
        desktop: home.join("apps"),
    };
    p.init()?;
    let mut b = boxes::create(&p, "game", Some(Runner::Wine), None)?;
    b.config.graphics.backend = Backend::Headless;
    b.config.graphics.gpu = false;
    b.config.audio.enabled = false;
    Ok((p, b))
}

#[test]
fn arguments_and_external_input() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (p, b) = setup(dir.path())?;
    let mut s = Sandbox::new(&p, &b, &b.config, false)?;
    let name = OsString::from_vec(b"installer \xff.exe".to_vec());
    let src = dir.path().join("private");
    fs::create_dir(&src)?;
    let file = src.join(&name);
    fs::write(&file, "file")?;
    let input = s.input(&p, &file, false)?;
    assert_eq!(input, Path::new("/input").join(&name));
    assert!(
        s.binds
            .iter()
            .all(|m| m.source != src && m.source != p.data && m.source != b.root())
    );
    let args = vec![
        "/bin/echo".into(),
        input.into(),
        OsString::from(""),
        "a b".into(),
        "☃".into(),
        "'\"".into(),
        "--ro-bind".into(),
        name,
    ];
    s.set_command(args.clone());
    let cmd = s.command()?;
    let actual = cmd
        .get_args()
        .skip_while(|arg| *arg != "--")
        .skip(1)
        .collect::<Vec<_>>();
    assert_eq!(actual, args);
    assert!(cmd.get_args().any(|a| a == "--unshare-net"));
    assert!(cmd.get_args().any(|a| a == "--disable-userns"));
    let mut s = Sandbox::new(&p, &b, &b.config, false)?;
    s.input(&p, &file, true)?;
    assert!(
        s.binds
            .iter()
            .any(|m| m.source == src && m.mode == Mode::Read)
    );
    symlink(&file, src.join("linked"))?;
    assert!(s.input(&p, &src.join("linked"), false).is_err());
    Ok(())
}

#[test]
#[ignore = "requires working Bubblewrap with user namespaces"]
fn readonly_runtime_and_pinned_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (p, mut b) = setup(dir.path())?;
    b.config.network.enabled = true;
    let mut s = Sandbox::new(&p, &b, &b.config, false)?;
    let root = dir.path().join("runtime");
    fs::create_dir(&root)?;
    fs::write(root.join("file"), "original")?;
    s.bind(&root, Path::new("/opt/proton"), Mode::Read)?;
    s.set_command(vec!["/bin/sh".into()]);
    let mut cmd = s.command()?;
    let moved = dir.path().join("renamed");
    fs::rename(&root, &moved)?;
    symlink(&p.config, &root)?;
    let mut child = cmd.stdin(Stdio::piped()).spawn()?;
    child.stdin.take().unwrap().write_all(b"test \"$(cat /opt/proton/file)\" = original || exit 15\nif echo bad >/opt/proton/file; then exit 16; fi\nexit 0\n")?;
    assert!(child.wait()?.success());
    assert_eq!(fs::read(moved.join("file"))?, b"original");
    assert!(!p.config.join("file").exists());
    Ok(())
}

#[test]
#[ignore = "requires Bubblewrap to deliberately reject a mount"]
fn mount_failure_prevents_execution() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (p, mut b) = setup(dir.path())?;
    b.config.network.enabled = true;
    let mut s = Sandbox::new(&p, &b, &b.config, false)?;
    s.setup.extend([
        "--ro-bind".into(),
        dir.path().join("absent").into(),
        "/mount".into(),
    ]);
    let host = dir.path().join("ran");
    s.set_command(vec![
        "/usr/bin/touch".into(),
        host.clone().into(),
        "/home/player/ran".into(),
    ]);
    let out = s.command()?.output()?;
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("absent"));
    assert!(!host.exists());
    assert!(!b.root().join("home/ran").exists());
    Ok(())
}
