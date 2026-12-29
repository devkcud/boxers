use crate::{
    boxes,
    config::{self, Backend, Config, Runner},
    permissions,
    platform::{self, Paths, binary, pin},
    runners::umu,
    runtime,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    env,
    ffi::CString,
    fs::{self, File},
    io::Read,
    os::unix::{ffi::OsStrExt, fs::FileTypeExt},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
    pub required: bool,
}

impl Check {
    fn new(name: &str, required: bool, result: Result<String>) -> Self {
        Self {
            name: name.to_owned(),
            required,
            ok: result.is_ok(),
            detail: result
                .unwrap_or_else(|e| format!("{e:#}"))
                .escape_debug()
                .to_string(),
        }
    }

    fn test(name: &str, required: bool, ok: bool, yes: &str, no: &str) -> Self {
        Self {
            name: name.to_owned(),
            required,
            ok,
            detail: if ok { yes } else { no }.into(),
        }
    }
}

pub fn probe(offline: bool, nested: bool) -> Result<()> {
    ensure!(platform::uid() != 0, "use an unprivileged desktop session");
    let bwrap = binary("bwrap")?;
    let test = binary("true")?;
    let mut cmd = Command::new(&bwrap);
    cmd.env_clear().current_dir("/");
    for level in 0..=usize::from(nested) {
        if level == 1 {
            cmd.arg(&bwrap);
        }
        cmd.args([
            "--unshare-user",
            "--unshare-pid",
            "--unshare-uts",
            "--unshare-ipc",
            "--new-session",
            "--die-with-parent",
            "--cap-drop",
            "ALL",
            "--clearenv",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--chdir",
            "/",
        ]);
        if !nested {
            cmd.arg("--disable-userns");
        }
        if offline && level == 0 {
            cmd.arg("--unshare-net");
        }
        if nested && level == 0 {
            cmd.arg("--ro-bind").arg(&bwrap).arg(&bwrap);
        }
        for dir in ["/lib", "/lib64", "/usr/lib", "/usr/lib64"] {
            if Path::new(dir).is_dir() {
                cmd.args(["--ro-bind", dir, dir]);
            }
        }
        cmd.arg("--ro-bind").arg(&test).arg(&test).arg("--");
    }
    let out = cmd
        .arg(test)
        .output()
        .context("cannot execute Bubblewrap")?;
    ensure!(
        out.status.success(),
        "Bubblewrap probe failed ({}). Check namespace limits, LSM and container restrictions. {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

fn arch() -> bool {
    fs::read_to_string("/etc/os-release")
        .is_ok_and(|s| s.lines().any(|v| matches!(v, "ID=arch" | "ID=\"arch\"")))
}

fn hint(message: &str, package: &str) -> String {
    if arch() {
        format!("{message}. Arch Linux package command: pacman -S --needed {package}")
    } else {
        message.to_owned()
    }
}

fn bwrap_version() -> Result<String> {
    let bin = binary("bwrap").context(hint("Install Bubblewrap", "bubblewrap"))?;
    let version = Command::new(&bin).env_clear().arg("--version").output()?;
    let help = Command::new(bin).env_clear().arg("--help").output()?;
    let flags = String::from_utf8_lossy(&help.stdout);
    ensure!(
        version.status.success()
            && help.status.success()
            && ["--ro-bind-fd", "--bind-fd", "--disable-userns"]
                .iter()
                .all(|flag| flags.contains(flag)),
        "upgrade Bubblewrap for descriptor binds and --disable-userns support"
    );
    Ok(String::from_utf8(version.stdout)?.trim().to_owned())
}

fn configured(paths: &Paths, name: Option<&str>) -> Result<Config> {
    let cfg: Config = if let Some(name) = name {
        let b = boxes::find(paths, name)?;
        for dir in boxes::GUEST_DIRS {
            ensure!(
                pin(&b.root().join(dir))?.metadata()?.is_dir(),
                "invalid box directory"
            );
        }
        b.config
    } else {
        boxes::list(paths)?;
        config::global(&paths.global())?.try_into()?
    };
    for mount in &cfg.mounts {
        permissions::source(paths, &mount.source)?;
        let meta = pin(&mount.source)?.metadata()?;
        ensure!(meta.is_file() || meta.is_dir(), "invalid mount source");
    }
    Ok(cfg)
}

fn socket(path: &Path) -> bool {
    pin(path)
        .and_then(|fd| Ok(fd.metadata()?))
        .is_ok_and(|m| m.file_type().is_socket())
}

fn x11(display: &str) -> Option<PathBuf> {
    let display = display.strip_prefix(':')?;
    let numeric = |value: &str| !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit());
    let number = match display.split_once('.') {
        Some((number, screen)) if numeric(screen) => number,
        _ => display,
    };
    numeric(number).then(|| PathBuf::from(format!("/tmp/.X11-unix/X{number}")))
}

fn graphics_libs(bits: u8) -> bool {
    let dirs = [
        "/usr/lib",
        "/usr/lib32",
        "/usr/lib64",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/i386-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib/arm-linux-gnueabihf",
        "/lib",
        "/lib32",
        "/lib64",
    ];
    ["libvulkan.so.1", "libGL.so.1"].iter().all(|lib| {
        dirs.iter().any(|dir| {
            let mut elf = [0; 5];
            File::open(Path::new(dir).join(lib))
                .and_then(|mut file| file.read_exact(&mut elf))
                .is_ok()
                && &elf[..4] == b"\x7fELF"
                && elf[4] == if bits == 64 { 2 } else { 1 }
        })
    })
}

fn render_node() -> bool {
    fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix("renderD"))
                .is_some_and(|n| n.parse::<u32>().is_ok())
                && entry.file_type().is_ok_and(|ty| ty.is_char_device())
                && CString::new(entry.path().as_os_str().as_bytes()).is_ok_and(|p| unsafe {
                    libc::access(p.as_ptr(), libc::R_OK | libc::W_OK) == 0
                })
        })
}

fn graphics(paths: &Paths, cfg: Option<&Config>) -> Vec<Check> {
    let run = paths.run.parent().unwrap_or(Path::new("/run"));
    let wl = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_owned());
    let backend = cfg.map(|c| c.graphics.backend);
    let icd = ["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d"]
        .iter()
        .any(|dir| {
            fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .any(|item| {
                    item.path().extension().is_some_and(|ext| ext == "json")
                        && fs::read(item.path())
                            .ok()
                            .and_then(|data| {
                                serde_json::from_slice::<serde_json::Value>(&data).ok()
                            })
                            .is_some_and(|doc| doc["ICD"]["library_path"].is_string())
                })
        });
    let mut checks = vec![
        Check::test(
            "Wayland",
            backend == Some(Backend::Wayland),
            !wl.contains('/') && socket(&run.join(wl)),
            "session socket present",
            "check WAYLAND_DISPLAY and XDG_RUNTIME_DIR",
        ),
        Check::test(
            "X11",
            backend == Some(Backend::X11),
            env::var("DISPLAY")
                .ok()
                .and_then(|s| x11(&s))
                .is_some_and(|p| socket(&p)),
            "local socket present, sharing this server weakens isolation",
            "check local DISPLAY and XWayland",
        ),
        Check::test(
            "PulseAudio",
            false,
            socket(&run.join("pulse/native")),
            "socket present, clients may record audio",
            &hint(
                "start PulseAudio or PipeWire Pulse, or use --no-audio",
                "pipewire-pulse",
            ),
        ),
        Check::test(
            "GPU",
            false,
            render_node(),
            "accessible DRM render node",
            "check render-node ACLs or use --no-gpu",
        ),
        Check::test(
            "Vulkan ICD",
            false,
            icd,
            "driver manifest found, rendering untested",
            &hint(
                "install a Vulkan driver for your GPU. For AMD RADV",
                "vulkan-radeon lib32-vulkan-radeon",
            ),
        ),
    ];
    for (bits, packages) in [
        (64, "mesa vulkan-icd-loader"),
        (32, "lib32-mesa lib32-vulkan-icd-loader"),
    ] {
        checks.push(Check::test(
            &format!("{bits}-bit graphics"),
            false,
            graphics_libs(bits),
            "Vulkan and OpenGL loader libraries present",
            &hint("check Vulkan and OpenGL loader packages", packages),
        ));
    }
    checks
}

pub fn doctor(paths: &Paths, name: Option<&str>) -> Result<Vec<Check>> {
    let config = configured(paths, name);
    let cfg = config.as_ref().ok().filter(|_| name.is_some());
    let wine = cfg.is_some_and(|c| c.identity.runner == Runner::Wine);
    let proton = cfg.is_some_and(|c| c.identity.runner == Runner::Proton);
    let offline = !cfg.is_some_and(|c| c.network.enabled);
    let userns = [
        "/proc/sys/user/max_user_namespaces",
        "/proc/sys/kernel/unprivileged_userns_clone",
    ]
    .iter()
    .all(|path| !fs::read_to_string(path).is_ok_and(|s| s.trim() == "0"));
    let mut checks = vec![
        Check::test(
            "XDG directories",
            true,
            paths.init().is_ok(),
            "private, owned by current user",
            "check XDG ownership, modes and symlinks",
        ),
        Check::test(
            "Configuration",
            true,
            config.is_ok(),
            "schema and paths valid",
            "check box name, schema, settings, and mount sources",
        ),
        Check::new("Bubblewrap", true, bwrap_version()),
        Check::test(
            "Unprivileged user namespaces",
            true,
            platform::uid() != 0 && userns,
            "no disabled sysctl detected",
            "check user namespace policy and run as a desktop user",
        ),
        Check::new(
            if offline {
                "Offline namespaces"
            } else {
                "Shared-network namespaces"
            },
            !proton,
            probe(offline, false)
                .map(|_| "namespace creation succeeded, further user namespaces disabled".into()),
        ),
        Check::new(
            "Nested Bubblewrap",
            proton,
            probe(offline, true)
                .map(|_| "nested namespaces created, Pressure Vessel not executed".into()),
        ),
    ];
    for (command, package, required) in [
        ("wine", "wine", wine),
        ("umu-run", "umu-launcher", proton),
        ("winetricks", "winetricks", false),
        ("gamescope", "gamescope", false),
    ] {
        checks.push(Check::new(
            command,
            required,
            binary(command)
                .map(|p| p.display().to_string())
                .context(hint(&format!("install {package}"), package)),
        ));
    }
    let installed = runtime::installed(&paths.proton())?;
    let names = installed
        .iter()
        .map(|r| r.version.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    checks.push(Check::test(
        "Proton installations",
        false,
        !names.is_empty(),
        &names,
        "use boxers runtime install ge-proton or configure an absolute runtime path",
    ));
    let version = config
        .as_ref()
        .map(|c| c.runner.version.as_str())
        .unwrap_or("GE-Proton");
    let selected = runtime::resolve(&paths.proton(), version);
    let path = selected.as_ref().ok().or_else(|| {
        if !proton {
            installed.first().map(|r| &r.path)
        } else {
            None
        }
    });
    let slr = path
        .context("install the selected Proton version first")
        .and_then(|dir| {
            umu::find(dir, &paths.steam())
                .map(|rt| format!("{} matches {}", rt.display(), dir.display()))
        });
    checks.push(Check::new(
        "Selected Proton",
        proton,
        selected.map(|dir| dir.display().to_string()),
    ));
    checks.push(Check::new("Steam Linux Runtime", proton, slr));
    checks.extend(graphics(paths, cfg));
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_display_names_only() {
        assert_eq!(x11(":42.0").unwrap(), Path::new("/tmp/.X11-unix/X42"));
        for display in ["", ":", "localhost:1", ":1.0.0", ":1/../../x", ":1.a"] {
            assert!(x11(display).is_none());
        }
    }
}
