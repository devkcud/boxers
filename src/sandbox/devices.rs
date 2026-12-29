use super::{Mode, Sandbox};
use crate::{
    config::{Backend, Config},
    platform::{Paths, uid},
};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

impl Sandbox {
    pub(super) fn devices(&mut self, p: &Paths, cfg: &Config) -> Result<()> {
        let host = p.run.parent().context("invalid runtime dir")?;
        let guest = PathBuf::from(format!("/run/user/{}", uid()));
        match cfg.graphics.backend {
            Backend::Wayland => {
                let display = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
                ensure!(
                    display.starts_with("wayland-") && !display.contains('/'),
                    "expected local WAYLAND_DISPLAY"
                );
                self.bind(&host.join(&display), &guest.join("wayland-0"), Mode::Socket)
                    .context("missing Wayland socket, select --headless or explicitly use --x11")?;
                self.env
                    .insert("WAYLAND_DISPLAY".into(), "wayland-0".into());
                self.env.insert("PROTON_ENABLE_WAYLAND".into(), "1".into());
                self.env.insert("XDG_SESSION_TYPE".into(), "wayland".into());
            }
            Backend::X11 => {
                let display = env::var("DISPLAY").context("missing DISPLAY")?;
                let raw = display
                    .strip_prefix(':')
                    .context("only local X11 displays supported")?;
                let num = raw.split('.').next().unwrap_or_default();
                ensure!(
                    raw.split('.').count() <= 2
                        && raw
                            .split('.')
                            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
                    "invalid local DISPLAY"
                );
                let sock = PathBuf::from(format!("/tmp/.X11-unix/X{num}"));
                self.bind(&sock, &sock, Mode::Socket)?;
                self.env.insert("DISPLAY".into(), display);
                self.env.insert("XDG_SESSION_TYPE".into(), "x11".into());
                let auth = env::var_os("XAUTHORITY")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| p.home.join(".Xauthority"));
                if auth.try_exists()? {
                    let target = guest.join("Xauthority");
                    self.bind(&auth, &target, Mode::Read)?;
                    ensure!(
                        self.binds.last().unwrap().file.metadata()?.is_file(),
                        "invalid Xauthority"
                    );
                    self.env
                        .insert("XAUTHORITY".into(), target.display().to_string());
                }
            }
            Backend::Headless => {}
        }
        if cfg.audio.enabled {
            let src = host.join("pulse/native");
            if src.try_exists()? {
                let dst = guest.join("pulse/native");
                self.bind(&src, &dst, Mode::Socket)?;
                self.env
                    .insert("PULSE_SERVER".into(), format!("unix:{}", dst.display()));
            } else {
                tracing::warn!("no PulseAudio compatibility socket, audio unavailable");
            }
        }
        if !cfg.graphics.gpu || !self.gpu()? {
            self.env.insert("LIBGL_ALWAYS_SOFTWARE".into(), "1".into());
            if cfg.graphics.gpu {
                tracing::warn!("no accessible render node, requesting software rendering");
            }
        }
        for path in &cfg.devices.controllers {
            self.bind(path, path, Mode::Device)?;
        }
        Ok(())
    }

    fn gpu(&mut self) -> Result<bool> {
        let mut found = false;
        let Ok(dir) = fs::read_dir("/dev/dri") else {
            return Ok(false);
        };
        for item in dir {
            let item = item?;
            let name = item.file_name();
            let Some(num) = name
                .to_str()
                .and_then(|s| s.strip_prefix("renderD"))
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            if num < 128
                || fs::OpenOptions::new()
                    .write(true)
                    .read(true)
                    .open(item.path())
                    .is_err()
            {
                continue;
            }
            self.bind(&item.path(), &item.path(), Mode::Device)?;
            found = true;
            let dev = item.metadata()?.rdev();
            let link = PathBuf::from(format!(
                "/sys/dev/char/{}:{}",
                libc::major(dev),
                libc::minor(dev)
            ));
            if let Ok(node) = link.canonicalize()
                && let Some(card) = node.parent().and_then(Path::parent)
                && card.starts_with("/sys/devices")
                && card.components().count() > 3
            {
                if !self.binds.iter().any(|m| m.target == card) {
                    self.bind(card, card, Mode::Read)?;
                }
                for dest in [link, Path::new("/sys/class/drm").join(&name)] {
                    self.setup.extend([
                        "--symlink".into(),
                        node.as_os_str().into(),
                        dest.into_os_string(),
                    ]);
                }
            }
        }
        Ok(found)
    }
}
