use crate::{
    boxes::BoxDir,
    config,
    platform::{self, Paths},
    runners::{Overrides, Request, Target},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap, ffi::OsString, fs, io::Write, os::unix::ffi::OsStringExt, path::PathBuf,
};

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(untagged)]
pub enum Argument {
    Text(String),
    Bytes(Vec<u8>),
}

impl From<OsString> for Argument {
    fn from(s: OsString) -> Self {
        match s.into_string() {
            Ok(text) => Self::Text(text),
            Err(bytes) => Self::Bytes(bytes.into_vec()),
        }
    }
}

impl Argument {
    fn os(&self) -> OsString {
        match self {
            Self::Text(s) => s.into(),
            Self::Bytes(v) => OsString::from_vec(v.clone()),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub executable: Argument,
    pub arguments: Vec<Argument>,
    pub cwd: Option<Argument>,
    pub icon: Option<String>,
    pub options: Overrides,
}

impl App {
    pub fn validate(&self) -> Result<()> {
        if let Some(icon) = &self.icon {
            config::name(icon)?;
        }
        config::validate_env(&self.options.environment)?;
        ensure!(!self.executable.os().is_empty(), "missing executable");
        Ok(())
    }

    pub fn request(&self, extra: &[OsString]) -> Request {
        let mut arguments: Vec<_> = self.arguments.iter().map(Argument::os).collect();
        arguments.extend_from_slice(extra);
        Request {
            target: Target::Program(self.executable.os().into()),
            arguments,
            cwd: self.cwd.as_ref().map(|v| v.os().into()),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Apps {
    schema_version: u32,
    pub apps: BTreeMap<String, App>,
}

impl Apps {
    pub fn load(b: &BoxDir) -> Result<Self> {
        let path = b.root().join("apps.toml");
        if !path.try_exists()? {
            return Ok(Self {
                schema_version: 1,
                apps: BTreeMap::new(),
            });
        }
        ensure!(
            platform::pin(&path)?.metadata()?.is_file(),
            "invalid shortcut database"
        );
        let data: Self = toml::from_str(&fs::read_to_string(path)?)?;
        ensure!(data.schema_version == 1, "unsupported shortcuts version");
        for (name, app) in &data.apps {
            config::name(name)?;
            app.validate()?;
        }
        Ok(data)
    }

    pub fn save(&self, b: &BoxDir) -> Result<()> {
        platform::atomic(
            &b.root().join("apps.toml"),
            toml::to_string_pretty(self)?.as_bytes(),
        )
    }

    pub fn add(&mut self, b: &BoxDir, name: &str, app: App) -> Result<()> {
        config::name(name)?;
        app.validate()?;
        ensure!(!self.apps.contains_key(name), "shortcut already exists");
        self.apps.insert(name.into(), app);
        self.save(b)
    }
}

fn desktop(p: &Paths, b: &BoxDir, name: &str, app: &App) -> Result<(PathBuf, String)> {
    config::name(name)?;
    app.validate()?;
    let id = b.id();
    let path = p.desktop.join(format!("boxers-{id}-{name}.desktop"));
    let icon = app.icon.as_deref().unwrap_or("application-x-executable");
    Ok((
        path,
        format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec=boxers app run {id} {name} --by-id\nIcon={icon}\nTerminal=false\nCategories=Game;\n"
        ),
    ))
}

pub fn export(p: &Paths, b: &BoxDir, name: &str, app: &App) -> Result<()> {
    let (path, text) = desktop(p, b, name, app)?;
    fs::create_dir_all(&p.desktop)?;
    platform::pin(&p.desktop)?;
    let mut f = tempfile::NamedTempFile::new_in(&p.desktop)?;
    f.write_all(text.as_bytes())?;
    f.persist_noclobber(path)
        .context("cannot create desktop file, shortcut is saved")?;
    Ok(())
}

pub fn unexport(p: &Paths, b: &BoxDir, name: &str, app: &App) -> Result<()> {
    let (path, text) = desktop(p, b, name, app)?;
    if path.try_exists()? {
        let meta = platform::pin(&path)?.metadata()?;
        if meta.is_file() && meta.len() == text.len() as u64 && fs::read(&path)? == text.as_bytes()
        {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}
