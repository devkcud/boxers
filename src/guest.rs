use anyhow::{Context, Result, ensure};
use signal_hook::iterator::Signals;
use std::{
    env, os::unix::process::ExitStatusExt, path::Path, process::Command, thread, time::Duration,
};

pub fn is_helper() -> bool {
    std::process::id() == 2 && env::current_exe().is_ok_and(|p| p == Path::new("/opt/boxers-wine"))
}

pub fn wait_for_wine() -> Result<i32> {
    ensure!(
        is_helper()
            && env::var("WINEPREFIX").as_deref() == Ok("/prefix")
            && std::fs::read_to_string("/proc/1/comm")?.trim() == "bwrap",
        "missing Bubblewrap supervisor"
    );
    let mut args = env::args_os().skip(1);
    let exe = args.next().context("missing Wine command")?;
    ensure!(
        matches!(
            exe.to_str(),
            Some("/usr/bin/wine" | "/bin/wine" | "/usr/bin/winetricks" | "/bin/winetricks")
        ),
        "unknown Wine command"
    );
    let mut signals = Signals::new([libc::SIGHUP, libc::SIGTERM, libc::SIGINT, libc::SIGQUIT])?;
    if !Path::new("/prefix/system.reg").try_exists()? {
        let init = Command::new(boxers::platform::binary("wine")?)
            .args(["wineboot.exe", "--init"])
            .current_dir("/home/player")
            .status()?;
        ensure!(init.success(), "Wine prefix initialization failed ({init})");
    }
    let mut child = Command::new(exe).args(args).spawn()?;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        for signal in signals.pending() {
            unsafe {
                libc::kill(child.id() as i32, signal);
            }
        }
        thread::sleep(Duration::from_millis(25));
    };
    let flush = Command::new(boxers::platform::binary("wineserver")?)
        .arg("-w")
        .status()?;
    ensure!(
        flush.success() || !status.success(),
        "wineserver failed while saving prefix"
    );
    Ok(status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}
