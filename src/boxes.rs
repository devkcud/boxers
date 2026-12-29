use crate::{
    config::{self, Config, Runner},
    error::Error,
    platform::{Paths, pin, private},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};
use toml::Value;
use uuid::Uuid;

pub const GUEST_DIRS: [&str; 6] = ["prefix", "home", "applications", "imports", "data", "cache"];

#[derive(Debug)]
pub struct BoxDir {
    id: String,
    root: PathBuf,
    pub local: Value,
    pub config: Config,
}

impl BoxDir {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn name(&self) -> &str {
        &self.config.identity.name
    }
    pub fn save(&mut self, paths: &Paths) -> Result<()> {
        let cfg = config::resolve(&config::global(&paths.global())?, &self.local)?;
        for m in &cfg.mounts {
            crate::permissions::source(paths, &m.source)?;
        }
        config::save(&self.root.join("config.toml"), &self.local)?;
        self.config = cfg;
        Ok(())
    }

    pub fn rename(&mut self, paths: &Paths, name: &str) -> Result<()> {
        unused(paths, name)?;
        config::set(&mut self.local, "box.name", name)?;
        self.save(paths)
    }

    pub fn duplicate(&self, paths: &Paths, name: &str) -> Result<Self> {
        unused(paths, name)?;
        let _guard = crate::platform::lease(&self.root, false)?;
        let mut local = self.local.clone();
        config::set(&mut local, "box.name", name)?;
        build(paths, local, Some(&self.root))
    }

    pub fn destroy(self) -> Result<()> {
        ensure!(
            self.root.file_name() == Some(self.id.as_ref())
                && pin(&self.root)?.metadata()?.is_dir(),
            "invalid box root"
        );
        let _guard = crate::platform::lease(&self.root, false)?;
        fs::remove_dir_all(&self.root)?;
        Ok(())
    }
}

pub fn list(paths: &Paths) -> Result<Vec<BoxDir>> {
    let global = config::global(&paths.global())?;
    let mut boxes = Vec::new();
    for entry in fs::read_dir(paths.boxes())? {
        let entry = entry?;
        let id = entry.file_name().to_string_lossy().into_owned();
        if !Uuid::try_parse(&id).is_ok_and(|u| u.to_string() == id) {
            continue;
        }
        let root = entry.path();
        private(&root)?;
        let path = root.join("config.toml");
        ensure!(pin(&path)?.metadata()?.is_file(), Error::Path(path));
        let local = config::parse(&fs::read_to_string(&path)?)
            .with_context(|| format!("invalid {path:?}"))?;
        let cfg = config::resolve(&global, &local)?;
        boxes.push(BoxDir {
            id,
            root,
            local,
            config: cfg,
        });
    }
    boxes.sort_by(|a, b| a.name().cmp(b.name()));
    ensure!(
        !boxes.windows(2).any(|p| p[0].name() == p[1].name()),
        "duplicate box names"
    );
    Ok(boxes)
}

pub fn find(paths: &Paths, name: &str) -> Result<BoxDir> {
    config::name(name)?;
    list(paths)?
        .into_iter()
        .find(|b| b.name() == name)
        .ok_or_else(|| Error::Missing(name.into()).into())
}

pub fn find_by_id(paths: &Paths, id: &str) -> Result<BoxDir> {
    list(paths)?
        .into_iter()
        .find(|b| b.id() == id)
        .context("unknown box ID")
}

fn unused(paths: &Paths, name: &str) -> Result<()> {
    config::name(name)?;
    ensure!(
        !list(paths)?.iter().any(|b| b.name() == name),
        Error::Duplicate(name.into())
    );
    Ok(())
}

pub fn create(
    paths: &Paths,
    name: &str,
    runner: Option<Runner>,
    version: Option<&str>,
) -> Result<BoxDir> {
    unused(paths, name)?;
    let mut local = config::defaults();
    config::set(&mut local, "box.name", name)?;
    if let Some(r) = runner {
        config::set(&mut local, "box.runner", r)?;
    }
    if let Some(v) = version {
        ensure!(
            runner != Some(Runner::Wine),
            "--proton requires a Proton box"
        );
        config::set(&mut local, "box.runner", Runner::Proton)?;
        config::set(&mut local, "runner.version", v)?;
    }
    let cfg = config::resolve(&config::global(&paths.global())?, &local)?;
    config::set(&mut local, "box.runner", cfg.identity.runner)?;
    if cfg.identity.runner == Runner::Proton {
        let mut version = cfg.runner.version;
        if version == "GE-Proton"
            && let Some(r) = crate::runtime::installed(&paths.proton())?
                .into_iter()
                .find(|r| r.managed)
        {
            version = r.version;
        }
        config::set(&mut local, "runner.version", version)?;
    }
    build(paths, local, None)
}

fn build(paths: &Paths, local: Value, src: Option<&Path>) -> Result<BoxDir> {
    let config = config::resolve(&config::global(&paths.global())?, &local)?;
    let id = Uuid::new_v4().to_string();
    let root = paths.boxes().join(&id);
    let tmp = tempfile::Builder::new()
        .prefix(".create-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(paths.boxes())?;
    for name in GUEST_DIRS {
        let dir = tmp.path().join(name);
        private(&dir)?;
        if let Some(old) = src {
            let from = old.join(name);
            ensure!(pin(&from)?.metadata()?.is_dir(), Error::Path(from));
            copy(&from, &dir)?;
        }
    }
    if let Some(old) = src {
        let apps = old.join("apps.toml");
        if apps.try_exists()? {
            ensure!(pin(&apps)?.metadata()?.is_file(), Error::Path(apps));
            fs::copy(apps, tmp.path().join("apps.toml"))?;
        }
    }
    config::save(&tmp.path().join("config.toml"), &local)?;
    fs::rename(tmp.path(), &root)?;
    Ok(BoxDir {
        id,
        root,
        local,
        config,
    })
}

fn copy(src: &Path, dst: &Path) -> Result<()> {
    for item in fs::read_dir(src)? {
        let item = item?;
        let to = dst.join(item.file_name());
        let ty = item.file_type()?;
        if ty.is_dir() {
            private(&to)?;
            copy(&item.path(), &to)?;
        } else if ty.is_symlink() {
            symlink(fs::read_link(item.path())?, to)?;
        } else if ty.is_file() {
            fs::copy(item.path(), to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle_and_hostile_links() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let paths = Paths {
            home: home.into(),
            data: home.join("data"),
            config: home.join("config"),
            state: home.join("state"),
            cache: home.join("cache"),
            run: home.join("run"),
            desktop: home.join("desktop"),
        };
        paths.init()?;
        let mut b = create(&paths, "a", Some(Runner::Wine), None)?;
        let root = b.root().to_owned();
        b.rename(&paths, "new")?;
        assert_eq!(find(&paths, "new")?.root(), root);
        assert!(create(&paths, "new", None, None).is_err());
        let secret = home.join("sentinel");
        fs::write(&secret, "safe")?;
        symlink(home, root.join("prefix/z:"))?;
        let clone = b.duplicate(&paths, "clone")?;
        assert!(clone.root().join("prefix/z:").is_symlink());
        clone.destroy()?;
        fs::remove_dir_all(root.join("prefix"))?;
        symlink(home, root.join("prefix"))?;
        assert!(b.duplicate(&paths, "attack").is_err());
        b.destroy()?;
        assert_eq!(fs::read_to_string(secret)?, "safe");
        Ok(())
    }
}
