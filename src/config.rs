use crate::{
    error::Error,
    permissions::{self, Mount},
    platform::atomic,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use toml::Value;

pub type Env = BTreeMap<String, String>;

#[derive(clap::ValueEnum, Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Runner {
    #[default]
    Proton,
    Wine,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Wayland,
    X11,
    Headless,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Identity {
    pub name: String,
    pub runner: Runner,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Runtime {
    pub version: String,
}
impl Default for Runtime {
    fn default() -> Self {
        Self {
            version: "GE-Proton".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Network {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Graphics {
    pub backend: Backend,
    pub gpu: bool,
}
impl Default for Graphics {
    fn default() -> Self {
        Self {
            backend: Backend::Wayland,
            gpu: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Audio {
    pub enabled: bool,
}
impl Default for Audio {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Devices {
    pub controllers: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: i64,
    #[serde(default, rename = "box")]
    pub identity: Identity,
    #[serde(default)]
    pub runner: Runtime,
    #[serde(default)]
    pub network: Network,
    #[serde(default)]
    pub graphics: Graphics,
    #[serde(default)]
    pub audio: Audio,
    #[serde(default)]
    pub devices: Devices,
    #[serde(default)]
    pub environment: Env,
    #[serde(default)]
    pub mounts: Vec<Mount>,
}

pub fn name(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 64
            && !value.starts_with(['.', '-'])
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        Error::Name
    );
    Ok(())
}

pub fn validate_env(env: &Env) -> Result<()> {
    for (key, value) in env {
        ensure!(
            key.len() <= 128
                && key.starts_with(|c: char| c.is_ascii_uppercase())
                && key
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                && ![
                    "LD_",
                    "DYLD_",
                    "XDG_",
                    "STEAM_",
                    "UMU_",
                    "PRESSURE_VESSEL_",
                    "PYTHON",
                    "DBUS_",
                    "SSH_",
                    "GPG_",
                    "PULSE_",
                    "PIPEWIRE_",
                    "BASH_",
                    "GIT_"
                ]
                .iter()
                .any(|s| key.starts_with(s))
                && !matches!(
                    key.as_str(),
                    "HOME"
                        | "USER"
                        | "LOGNAME"
                        | "PATH"
                        | "DISPLAY"
                        | "XAUTHORITY"
                        | "WAYLAND_DISPLAY"
                        | "WAYLAND_SOCKET"
                        | "WINEPREFIX"
                        | "WINESERVER"
                        | "WINELOADER"
                        | "WINEDLLPATH"
                        | "PROTONPATH"
                        | "PROTON_VERB"
                        | "GAMEID"
                        | "STORE"
                        | "TMPDIR"
                        | "SHELL"
                        | "ENV"
                        | "IFS"
                        | "PROTON_ENABLE_WAYLAND"
                        | "PROTON_USE_WAYLAND"
                        | "HTTP_PROXY"
                        | "HTTPS_PROXY"
                        | "ALL_PROXY"
                )
                && !value.contains('\0'),
            Error::Environment(key.clone())
        );
    }
    Ok(())
}

pub fn controller(path: &Path) -> Result<()> {
    permissions::clean(path)?;
    let num = path
        .to_str()
        .and_then(|s| s.strip_prefix("/dev/input/js"))
        .unwrap_or("");
    ensure!(
        !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()),
        Error::Path(path.into())
    );
    Ok(())
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, Error::Schema(self.schema_version));
        let version = &self.runner.version;
        if version.starts_with('/') {
            permissions::clean(Path::new(version))?
        } else {
            ensure!(
                crate::runtime::valid_version(version),
                "invalid Proton version"
            );
        }
        for (i, path) in self.devices.controllers.iter().enumerate() {
            controller(path)?;
            ensure!(
                !self.devices.controllers[..i].contains(path),
                "duplicate controller"
            );
        }
        validate_env(&self.environment)?;
        permissions::validate(&self.mounts)
    }
}

pub fn defaults() -> Value {
    Value::Table(toml::Table::from_iter([(
        "schema_version".into(),
        Value::Integer(1),
    )]))
}

pub fn parse(data: &str) -> Result<Value> {
    let doc: Value = toml::from_str(data)?;
    let version = doc
        .get("schema_version")
        .and_then(Value::as_integer)
        .context("missing integer schema_version")?;
    ensure!(version == 1, Error::Schema(version));
    let cfg: Config = doc.clone().try_into()?;
    cfg.validate()?;
    Ok(doc)
}

pub fn global(path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(defaults());
    }
    let doc = parse(&fs::read_to_string(path)?)?;
    ensure!(
        doc.get("box").and_then(|b| b.get("name")).is_none(),
        "global defaults cannot set box.name"
    );
    Ok(doc)
}

fn merge(target: &mut Value, src: &Value) {
    if let (Some(t), Some(s)) = (target.as_table_mut(), src.as_table()) {
        for (key, val) in s {
            if let Some(old) = t.get_mut(key) {
                merge(old, val);
            } else {
                t.insert(key.clone(), val.clone());
            }
        }
    } else {
        *target = src.clone();
    }
}

pub fn resolve(global: &Value, local: &Value) -> Result<Config> {
    let mut doc = global.clone();
    merge(&mut doc, local);
    let cfg: Config = doc.try_into()?;
    cfg.validate()?;
    name(&cfg.identity.name)?;
    Ok(cfg)
}

pub fn set(doc: &mut Value, key: &str, value: impl Serialize) -> Result<()> {
    let (section, field) = key.split_once('.').context("expected section.field")?;
    let table = doc
        .as_table_mut()
        .context("expected config table")?
        .entry(section)
        .or_insert_with(|| Value::Table(toml::Table::new()));
    table
        .as_table_mut()
        .context("expected section table")?
        .insert(field.into(), Value::try_from(value)?);
    Ok(())
}

pub fn save(path: &Path, doc: &Value) -> Result<()> {
    let text = toml::to_string_pretty(doc)?;
    parse(&text)?;
    atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layers_and_schema() -> Result<()> {
        let global = parse("schema_version=1\n[network]\nenabled=true\n[graphics]\ngpu=false")?;
        let mut local = defaults();
        set(&mut local, "box.name", "game")?;
        set(&mut local, "network.enabled", false)?;
        let cfg = resolve(&global, &local)?;
        assert!(!cfg.network.enabled && !cfg.graphics.gpu);
        for bad in [
            "schema_version=2",
            "[box]\nname='game'",
            "schema_version=1\n[audio]\nmicrophone=false",
            "schema_version=1\n[network]\nenabled='false'",
        ] {
            assert!(parse(bad).is_err());
        }
        Ok(())
    }
    #[test]
    fn input_validation() {
        for bad in ["", ".", "..", "../game", "a/b", "-n", "a\nb"] {
            assert!(name(bad).is_err());
        }
        for key in [
            "LD_PRELOAD",
            "PATH",
            "XDG_RUNTIME_DIR",
            "SSH_AUTH_SOCK",
            "WINEPREFIX",
            "A=B",
        ] {
            assert!(validate_env(&Env::from([(key.into(), "x".into())])).is_err());
        }
    }

    #[test]
    fn documented_examples_parse() -> Result<()> {
        let global = parse(include_str!("../examples/config.toml"))?;
        let local = parse(include_str!("../examples/box.toml"))?;
        let cfg = resolve(&global, &local)?;
        assert!(!cfg.network.enabled);
        assert_eq!(cfg.identity.runner, Runner::Wine);
        Ok(())
    }
}
