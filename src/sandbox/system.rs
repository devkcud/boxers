use super::{Mode, Sandbox};
use crate::platform::uid;
use anyhow::{Result, ensure};
use std::{fs, path::Path};

impl Sandbox {
    fn resource(&mut self, name: &str) -> Result<()> {
        let path = Path::new(name);
        if path.is_symlink() && (name.starts_with("/usr/") || path.parent() == Some(Path::new("/")))
        {
            let src = fs::read_link(path)?;
            self.setup
                .extend(["--symlink".into(), src.into_os_string(), name.into()]);
        } else if path.exists() {
            self.bind(&path.canonicalize()?, path, Mode::Read)?;
        }
        Ok(())
    }

    pub(super) fn system(&mut self) -> Result<()> {
        let uid = uid();
        let gid = unsafe { libc::getegid() };
        let run = format!("/run/user/{uid}");
        self.setup.extend(
            [
                "--unshare-user",
                "--unshare-pid",
                "--unshare-ipc",
                "--unshare-uts",
                "--unshare-cgroup-try",
                "--new-session",
                "--die-with-parent",
                "--cap-drop",
                "ALL",
                "--clearenv",
                "--hostname",
                "boxers",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--tmpfs",
                "/dev/shm",
                "--dir",
                "/sys",
                "--dir",
                "/var",
                "--symlink",
                "../tmp",
                "/var/tmp",
                "--dir",
                "/mnt",
                "--dir",
                "/input",
                "--perms",
                "0700",
                "--tmpfs",
                &run,
            ]
            .map(Into::into),
        );
        if !self.online {
            self.setup.push("--unshare-net".into());
        }
        if !self.nested {
            self.setup.push("--disable-userns".into());
        } else {
            self.setup
                .extend(["--tmpfs".into(), "/opt/umu-data".into()]);
        }
        for (key, val) in [
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/home/player"),
            ("USER", "player"),
            ("LOGNAME", "player"),
            ("LANG", "C.UTF-8"),
            ("TMPDIR", "/tmp"),
            ("WINEPREFIX", "/prefix"),
            ("XDG_RUNTIME_DIR", &run),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_CACHE_HOME", "/cache"),
            ("XDG_CONFIG_HOME", "/home/player/.config"),
            ("XDG_STATE_HOME", "/home/player/.local/state"),
            ("SHELL", "/bin/sh"),
        ] {
            self.env.insert(key.into(), val.into());
        }
        for path in [
            "/usr/bin",
            "/usr/lib",
            "/usr/lib32",
            "/usr/lib64",
            "/usr/libexec",
            "/usr/sbin",
            "/bin",
            "/sbin",
            "/lib",
            "/lib32",
            "/lib64",
            "/usr/share/wine",
            "/usr/share/winetricks",
            "/usr/share/locale",
            "/usr/share/icu",
            "/usr/share/zoneinfo",
            "/usr/share/fonts",
            "/usr/share/fontconfig",
            "/usr/share/terminfo",
            "/usr/share/X11",
            "/usr/share/alsa",
            "/usr/share/vulkan",
            "/usr/share/glvnd",
            "/usr/share/egl",
            "/usr/share/drirc.d",
            "/usr/share/libdrm",
            "/usr/share/glib-2.0",
            "/usr/share/mime",
            "/usr/share/wayland",
            "/usr/share/ca-certificates",
            "/etc/ld.so.cache",
            "/etc/localtime",
            "/etc/os-release",
            "/etc/fonts",
            "/etc/vulkan",
            "/etc/alsa",
            "/var/cache/fontconfig",
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/pki/tls/certs/ca-bundle.crt",
        ] {
            self.resource(path)?;
        }
        if self.online {
            self.resource("/etc/resolv.conf")?;
            self.resource("/etc/services")?;
        }
        ensure!(uid != 0, "do not run Boxers as root");
        self.data(
            Path::new("/etc/passwd"),
            &format!(
                "root:x:0:0:root:/root:/bin/sh\nplayer:x:{uid}:{gid}:Player:/home/player:/bin/sh\n"
            ),
            false,
        )?;
        self.data(
            Path::new("/etc/group"),
            &format!("root:x:0:\nplayer:x:{gid}:player\n"),
            false,
        )?;
        self.data(
            Path::new("/etc/nsswitch.conf"),
            "passwd: files\ngroup: files\nhosts: files dns\n",
            false,
        )?;
        self.data(
            Path::new("/etc/hosts"),
            "127.0.0.1 localhost boxers\n::1 localhost\n",
            false,
        )?;
        Ok(())
    }
}
