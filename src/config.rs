use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const USER_PRESET_PREFIX: &str = "user:";
pub const MAX_USER_PRESETS: usize = 512;
const PRESET_KEYS: &[&str] = &[
    "effects",
    "particle_count",
    "particle_size",
    "lifetime",
    "gravity",
    "glow_intensity",
    "trail_length",
    "colors",
    "rotation_speed",
    "mouse_speed_influence",
    "max_particles",
    "fps_limit",
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    StarTrail,
    FallingStars,
    Sparkle,
    ClickBurst,
    CometTrail,
    MagicDust,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileConfig {
    pub enabled: Option<bool>,
    pub preset: Option<String>,
    pub effects: Option<Vec<Effect>>,
    pub particle_count: Option<f32>,
    pub particle_size: Option<f32>,
    pub lifetime: Option<f32>,
    pub gravity: Option<f32>,
    pub glow_intensity: Option<f32>,
    pub trail_length: Option<f32>,
    pub colors: Option<Vec<String>>,
    pub rotation_speed: Option<f32>,
    pub mouse_speed_influence: Option<f32>,
    pub max_particles: Option<usize>,
    pub fps_limit: Option<u32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub saved_presets: BTreeMap<String, SavedPreset>,
}

/// Complete snapshots, independent of future built-in defaults. Enabled is
/// deliberately global; selecting a saved style must not start effects.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedPreset {
    pub effects: Vec<Effect>,
    pub particle_count: f32,
    pub particle_size: f32,
    pub lifetime: f32,
    pub gravity: f32,
    pub glow_intensity: f32,
    pub trail_length: f32,
    pub colors: Vec<String>,
    pub rotation_speed: f32,
    pub mouse_speed_influence: f32,
    pub max_particles: usize,
    pub fps_limit: u32,
}

impl SavedPreset {
    fn from_config(config: &Config) -> Result<Self> {
        let mut value = serde_json::to_value(config)?;
        let object = value.as_object_mut().context("Нужен объект настроек")?;
        object.remove("enabled");
        object.remove("preset");
        object.insert(
            "colors".into(),
            serde_json::json!(
                config
                    .colors
                    .iter()
                    .map(|c| {
                        format!(
                            "#{:02X}{:02X}{:02X}",
                            (c[0] * 255.).round() as u8,
                            (c[1] * 255.).round() as u8,
                            (c[2] * 255.).round() as u8
                        )
                    })
                    .collect::<Vec<_>>()
            ),
        );
        Ok(serde_json::from_value(value)?)
    }

    fn resolve(&self) -> Result<Config> {
        // Keep non-finite TOML floats intact for validation. A JSON roundtrip
        // would turn NaN/Inf into null and accidentally restore a default.
        FileConfig {
            effects: Some(self.effects.clone()),
            particle_count: Some(self.particle_count),
            particle_size: Some(self.particle_size),
            lifetime: Some(self.lifetime),
            gravity: Some(self.gravity),
            glow_intensity: Some(self.glow_intensity),
            trail_length: Some(self.trail_length),
            colors: Some(self.colors.clone()),
            rotation_speed: Some(self.rotation_speed),
            mouse_speed_influence: Some(self.mouse_speed_influence),
            max_particles: Some(self.max_particles),
            fps_limit: Some(self.fps_limit),
            ..Default::default()
        }
        .resolve()
    }
}

fn validate_preset_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.trim() == name
            && name.chars().count() <= 64
            && !name.chars().any(char::is_control),
        "Имя пресета: 1..64 символа, без управляющих символов и пробелов по краям"
    );
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct Config {
    pub enabled: bool,
    pub preset: String,
    pub effects: Vec<Effect>,
    pub particle_count: f32,
    pub particle_size: f32,
    pub lifetime: f32,
    pub gravity: f32,
    pub glow_intensity: f32,
    pub trail_length: f32,
    pub colors: Vec<[f32; 3]>,
    pub rotation_speed: f32,
    pub mouse_speed_influence: f32,
    pub max_particles: usize,
    pub fps_limit: u32,
}

pub fn preset_name(name: &str) -> Result<&'static str> {
    match name.to_lowercase().replace([' ', '_'], "-").as_str() {
        "osu" | "osu!" | "osu!-classic" | "osu-classic" => Ok("osu-classic"),
        "dreamy" => Ok("dreamy"),
        "cyber-neon" => Ok("cyber-neon"),
        "minimal" => Ok("minimal"),
        "custom" => Ok("custom"),
        _ => bail!("Неизвестный пресет: {name}"),
    }
}

impl FileConfig {
    pub fn resolve(&self) -> Result<Config> {
        use Effect::*;
        ensure!(
            self.saved_presets.len() <= MAX_USER_PRESETS,
            "Допустимо до {MAX_USER_PRESETS} своих пресетов"
        );
        for (name, preset) in &self.saved_presets {
            validate_preset_name(name)?;
            preset
                .resolve()
                .with_context(|| format!("Пресет «{name}»"))?;
        }
        let selected = self.preset.as_deref().unwrap_or("osu-classic");
        let saved = if let Some(name) = selected.strip_prefix(USER_PRESET_PREFIX) {
            Some(
                self.saved_presets
                    .get(name)
                    .with_context(|| format!("Нет своего пресета «{name}»"))?,
            )
        } else {
            None
        };
        let name = if saved.is_some() {
            "custom"
        } else {
            preset_name(selected)?
        };
        let mut c = Config {
            enabled: self.enabled.unwrap_or(true),
            preset: name.into(),
            effects: vec![StarTrail, Sparkle, ClickBurst],
            particle_count: 65.,
            particle_size: 8.,
            lifetime: 0.65,
            gravity: 75.,
            glow_intensity: 0.7,
            trail_length: 0.28,
            colors: vec![hex("#54DFFF")?, hex("#55FFE0")?, hex("#F1FDFF")?],
            rotation_speed: 1.8,
            mouse_speed_influence: 0.7,
            max_particles: 900,
            fps_limit: 60,
        };
        match name {
            "dreamy" => {
                c.effects = vec![StarTrail, FallingStars, Sparkle, ClickBurst, MagicDust];
                c.colors = vec![hex("#FF8EDB")?, hex("#65FFE4")?, hex("#DDD5FF")?];
                c.lifetime = 1.5;
                c.gravity = 34.;
                c.glow_intensity = 1.1;
                c.particle_count = 48.;
                c.rotation_speed = 0.65;
            }
            "cyber-neon" => {
                c.effects = vec![StarTrail, Sparkle, ClickBurst, CometTrail, MagicDust];
                c.colors = vec![hex("#20EAFF")?, hex("#FF42BC")?, hex("#B3FFFA")?];
                c.glow_intensity = 1.5;
                c.particle_count = 95.;
                c.trail_length = 0.38;
            }
            "minimal" => {
                c.effects = vec![StarTrail, ClickBurst];
                c.particle_count = 22.;
                c.particle_size = 4.;
                c.glow_intensity = 0.;
                c.lifetime = 0.4;
                c.max_particles = 160;
            }
            "custom" => {
                c.effects = vec![
                    StarTrail,
                    FallingStars,
                    Sparkle,
                    ClickBurst,
                    CometTrail,
                    MagicDust,
                ]
            }
            _ => {}
        }
        if let Some(saved) = saved {
            c = saved.resolve()?;
            c.enabled = self.enabled.unwrap_or(true);
            c.preset = selected.to_owned();
        }
        macro_rules! apply { ($($f:ident),*) => { $(if let Some(v) = self.$f { c.$f = v; })* }; }
        apply!(
            particle_count,
            particle_size,
            lifetime,
            gravity,
            glow_intensity,
            trail_length,
            rotation_speed,
            mouse_speed_influence,
            max_particles,
            fps_limit
        );
        if let Some(v) = &self.effects {
            c.effects = v.clone();
        }
        if let Some(v) = &self.colors {
            c.colors = v.iter().map(|s| hex(s)).collect::<Result<_>>()?;
        }
        for (name, value, low, high) in [
            ("particle_count", c.particle_count, 0., 600.),
            ("particle_size", c.particle_size, 1., 40.),
            ("lifetime", c.lifetime, 0.1, 5.),
            ("gravity", c.gravity, -500., 1500.),
            ("glow_intensity", c.glow_intensity, 0., 3.),
            ("trail_length", c.trail_length, 0.05, 1.5),
            ("rotation_speed", c.rotation_speed, 0., 12.),
            ("mouse_speed_influence", c.mouse_speed_influence, 0., 3.),
        ] {
            ensure!(
                value.is_finite() && (low..=high).contains(&value),
                "{name}: допустимо {low}..{high}"
            );
        }
        ensure!(
            (16..=10000).contains(&c.max_particles),
            "max_particles: допустимо 16..10000"
        );
        ensure!(
            (15..=240).contains(&c.fps_limit),
            "fps_limit: допустимо 15..240"
        );
        ensure!(
            !c.colors.is_empty() && c.colors.len() <= 16,
            "colors: нужно 1..16 цветов"
        );
        ensure!(c.effects.len() <= 6, "effects: слишком много эффектов");
        for (i, e) in c.effects.iter().enumerate() {
            ensure!(!c.effects[..i].contains(e), "effects: повторяющийся эффект");
        }
        Ok(c)
    }
}

fn hex(s: &str) -> Result<[f32; 3]> {
    ensure!(
        s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|c| c.is_ascii_hexdigit()),
        "Неверный цвет {s}: нужен #RRGGBB"
    );
    Ok([
        u8::from_str_radix(&s[1..3], 16)? as f32 / 255.,
        u8::from_str_radix(&s[3..5], 16)? as f32 / 255.,
        u8::from_str_radix(&s[5..7], 16)? as f32 / 255.,
    ])
}

pub fn path() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .context("Нет HOME или XDG_CONFIG_HOME")?;
    Ok(base.join("starry-cursor/config.toml"))
}

pub fn load(path: &Path) -> Result<(FileConfig, Config)> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("Чтение {}", path.display()))?;
    let file: FileConfig = toml::from_str(&text).context("Ошибка config.toml")?;
    let config = file.resolve()?;
    Ok((file, config))
}

pub fn initialize(path: &Path) -> Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().context("Нет каталога конфигурации")?)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut f) => f.write_all(include_bytes!("../config/config.toml"))?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Snapshot {
    pub path: PathBuf,
    pub revision: String,
    pub file: FileConfig,
    pub resolved: Config,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub revision: String,
    #[serde(default)]
    pub set: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub reset: bool,
    #[serde(default)]
    pub preset_action: Option<PresetAction>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PresetAction {
    Save {
        name: String,
        #[serde(default)]
        overwrite: bool,
    },
    Delete {
        name: String,
    },
    Rename {
        name: String,
        new_name: String,
    },
}

pub fn saved_preset_changes(name: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut changes = serde_json::Map::new();
    for key in PRESET_KEYS {
        changes.insert((*key).into(), serde_json::Value::Null);
    }
    changes.insert(
        "preset".into(),
        serde_json::json!(format!("{USER_PRESET_PREFIX}{name}")),
    );
    changes
}

fn revision(text: &str) -> String {
    // Conflict detection, not authentication; the file is local to this user.
    format!(
        "{:016x}",
        text.bytes()
            .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64)
                .wrapping_mul(0x100000001b3))
    )
}

fn snapshot_text(path: &Path, text: &str) -> Result<Snapshot> {
    let file: FileConfig = toml::from_str(text).context("Ошибка config.toml")?;
    let resolved = file.resolve()?;
    Ok(Snapshot {
        path: path.to_owned(),
        revision: revision(text),
        file,
        resolved,
        backup: None,
    })
}

pub fn snapshot(path: &Path) -> Result<Snapshot> {
    snapshot_text(path, &std::fs::read_to_string(path)?)
}

fn lock(path: &Path) -> Result<std::fs::File> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path.with_extension("lock"))?;
    ensure!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0,
        "Не удалось заблокировать конфигурацию"
    );
    Ok(file)
}

fn atomic_write(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn apply_changes(
    original: &str,
    changes: serde_json::Map<String, serde_json::Value>,
) -> Result<String> {
    // Validate names and types before editing; NULL removes an explicit override.
    let mut present = changes.clone();
    if present
        .get("saved_presets")
        .is_some_and(serde_json::Value::is_null)
    {
        present.remove("saved_presets");
    }
    serde_json::from_value::<FileConfig>(serde_json::Value::Object(present))?;
    let mut document = original.parse::<toml_edit::DocumentMut>()?;
    for (key, value) in changes {
        if value.is_null() {
            document.remove(&key);
        } else {
            let table: toml::Table = [(key.clone(), toml::Value::try_from(value)?)]
                .into_iter()
                .collect();
            let parsed = toml::to_string(&table)?.parse::<toml_edit::DocumentMut>()?;
            let mut item = parsed[&key].clone();
            if let (Some(old), Some(new)) = (
                document.get(&key).and_then(toml_edit::Item::as_value),
                item.as_value_mut(),
            ) {
                *new.decor_mut() = old.decor().clone();
            }
            document[&key] = item;
        }
    }
    let text = document.to_string();
    toml::from_str::<FileConfig>(&text)?.resolve()?;
    Ok(text)
}

fn apply_preset_action(original: &str, action: PresetAction) -> Result<String> {
    let mut file: FileConfig = toml::from_str(original)?;
    let resolved = file.resolve()?;
    let mut changes = serde_json::Map::new();
    match action {
        PresetAction::Save { name, overwrite } => {
            validate_preset_name(&name)?;
            ensure!(
                overwrite || !file.saved_presets.contains_key(&name),
                "Пресет «{name}» уже есть. Подтвердите перезапись или выберите другое имя."
            );
            file.saved_presets
                .insert(name.clone(), SavedPreset::from_config(&resolved)?);
            changes = saved_preset_changes(&name);
        }
        PresetAction::Delete { name } => {
            ensure!(
                file.saved_presets.remove(&name).is_some(),
                "Нет своего пресета «{name}»"
            );
            if resolved.preset == format!("{USER_PRESET_PREFIX}{name}") {
                changes = serde_json::to_value(SavedPreset::from_config(&resolved)?)?
                    .as_object()
                    .context("Нужен объект настроек")?
                    .clone();
                changes.insert("preset".into(), serde_json::json!("custom"));
            }
        }
        PresetAction::Rename { name, new_name } => {
            validate_preset_name(&new_name)?;
            ensure!(
                name == new_name || !file.saved_presets.contains_key(&new_name),
                "Пресет «{new_name}» уже есть"
            );
            let preset = file
                .saved_presets
                .remove(&name)
                .with_context(|| format!("Нет своего пресета «{name}»"))?;
            file.saved_presets.insert(new_name.clone(), preset);
            if resolved.preset == format!("{USER_PRESET_PREFIX}{name}") {
                changes.insert(
                    "preset".into(),
                    serde_json::json!(format!("{USER_PRESET_PREFIX}{new_name}")),
                );
            }
        }
    }
    changes.insert(
        "saved_presets".into(),
        if file.saved_presets.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::to_value(file.saved_presets)?
        },
    );
    apply_changes(original, changes)
}

pub fn update(path: &Path, request: Update) -> Result<Snapshot> {
    let _lock = lock(path)?;
    let original = std::fs::read_to_string(path)?;
    ensure!(
        revision(&original) == request.revision,
        "Конфигурация изменена извне. Перечитайте файл перед сохранением."
    );
    ensure!(
        !request.reset || (request.set.is_empty() && request.preset_action.is_none()),
        "Сброс нельзя совмещать с изменениями"
    );
    let mut text = if request.reset {
        let file: FileConfig = toml::from_str(&original)?;
        let defaults = include_str!("../config/config.toml");
        if file.saved_presets.is_empty() {
            defaults.to_owned()
        } else {
            apply_changes(
                defaults,
                serde_json::json!({"saved_presets": file.saved_presets})
                    .as_object()
                    .context("Нужен объект настроек")?
                    .clone(),
            )?
        }
    } else {
        apply_changes(&original, request.set)?
    };
    if let Some(action) = request.preset_action {
        text = apply_preset_action(&text, action)?;
    }
    let mut snapshot = snapshot_text(path, &text)?;
    if request.reset {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let backup = path.with_extension(format!("toml.backup-{stamp}"));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&backup)?;
        file.write_all(original.as_bytes())?;
        file.sync_all()?;
        snapshot.backup = Some(backup);
    }
    atomic_write(path, &text)?;
    Ok(snapshot)
}

// CLI and GUI share the same lock, validation, and comment-preserving editor.
pub fn set_key(path: &Path, key: &str, value: &str) -> Result<()> {
    let _lock = lock(path)?;
    let original = std::fs::read_to_string(path)?;
    let table: toml::Table = toml::from_str(&format!("{key} = {value}"))?;
    let changes = serde_json::to_value(table)?
        .as_object()
        .context("Нужен объект настроек")?
        .clone();
    atomic_write(path, &apply_changes(&original, changes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_valid() {
        for name in ["osu-classic", "dreamy", "cyber-neon", "minimal", "custom"] {
            FileConfig {
                preset: Some(name.into()),
                ..Default::default()
            }
            .resolve()
            .unwrap();
        }
    }
    #[test]
    fn rejects_invalid() {
        for text in [
            "lifetime = nan",
            "fps_limit = 0",
            "colors = []",
            "colors = ['#z00000']",
            "colors = ['#🦀ab']",
            "max_particles = 999999",
            "effects = ['sparkle', 'sparkle']",
            "typo = 1",
        ] {
            assert!(
                toml::from_str::<FileConfig>(text)
                    .and_then(|f| f.resolve().map_err(serde::de::Error::custom))
                    .is_err(),
                "{text}"
            );
        }
    }
    #[test]
    fn overrides_preset() {
        let f: FileConfig = toml::from_str("preset = 'dreamy'\ngravity = 123.0").unwrap();
        assert_eq!(f.resolve().unwrap().gravity, 123.);
    }
    #[test]
    fn example_valid() {
        toml::from_str::<FileConfig>(include_str!("../config/config.toml"))
            .unwrap()
            .resolve()
            .unwrap();
    }
    #[test]
    fn edits_preserve_comments_and_multiline_arrays() {
        let original =
            "# my settings\npreset = 'dreamy' # chosen\ncolors = [\n '#FF00AA',\n '#FFFFFF',\n]\n";
        let changes = serde_json::json!({"preset":"custom", "colors":["#00FFFF"], "gravity":120.0})
            .as_object()
            .unwrap()
            .clone();
        let text = apply_changes(original, changes).unwrap();
        assert!(text.contains("# my settings") && text.contains("# chosen"));
        let f: FileConfig = toml::from_str(&text).unwrap();
        assert_eq!(f.resolve().unwrap().gravity, 120.);
        assert_eq!(f.colors.unwrap(), vec!["#00FFFF"]);
    }
    #[test]
    fn removing_override_restores_preset() {
        let text = apply_changes(
            "preset='dreamy'\ngravity=200.0\n",
            serde_json::json!({"gravity":null})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
        assert_eq!(
            toml::from_str::<FileConfig>(&text)
                .unwrap()
                .resolve()
                .unwrap()
                .gravity,
            34.
        );
    }
    #[test]
    fn invalid_edit_rejected() {
        for value in [
            serde_json::json!({"gravity":9999}),
            serde_json::json!({"colors":[]}),
            serde_json::json!({"unknown":true}),
            serde_json::json!({"unknown":null}),
        ] {
            assert!(apply_changes("preset='dreamy'", value.as_object().unwrap().clone()).is_err());
        }
    }

    fn saved(text: &str, name: &str) -> String {
        apply_preset_action(
            text,
            PresetAction::Save {
                name: name.into(),
                overwrite: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn named_presets_capture_complete_style_and_keep_enabled_global() {
        let text = saved(
            "# keep me\npreset='minimal'\nenabled=false\nfps_limit=45\n",
            "Ночь ✦",
        );
        assert!(text.contains("# keep me"));
        let file: FileConfig = toml::from_str(&text).unwrap();
        let c = file.resolve().unwrap();
        assert_eq!(c.preset, "user:Ночь ✦");
        assert!(!c.enabled);
        assert_eq!(c.max_particles, 160);
        assert_eq!(c.fps_limit, 45);
        let preset = &file.saved_presets["Ночь ✦"];
        assert_eq!(preset.particle_size, 4.);
        assert_eq!(preset.colors, vec!["#54DFFF", "#55FFE0", "#F1FDFF"]);
        assert!(file.effects.is_none() && file.fps_limit.is_none());
        assert!(
            serde_json::to_value(preset)
                .unwrap()
                .get("enabled")
                .is_none()
        );
    }

    #[test]
    fn many_named_presets_are_independent_and_selectable() {
        let mut file = FileConfig::default();
        for i in 0..200 {
            let mut config = FileConfig::default().resolve().unwrap();
            config.particle_size = 1. + (i % 40) as f32;
            file.saved_presets.insert(
                format!("Стиль {i}"),
                SavedPreset::from_config(&config).unwrap(),
            );
        }
        file.preset = Some("user:Стиль 127".into());
        assert_eq!(file.resolve().unwrap().particle_size, 8.);
        assert_eq!(file.saved_presets.len(), 200);
        let restored: FileConfig = toml::from_str(&toml::to_string(&file).unwrap()).unwrap();
        assert_eq!(restored.resolve().unwrap().preset, "user:Стиль 127");
        assert_eq!(restored.saved_presets["Стиль 0"].particle_size, 1.);
    }

    #[test]
    fn named_preset_overwrite_requires_explicit_permission() {
        let original = saved("preset='dreamy'", "Мой");
        let edited = apply_changes(
            &original,
            serde_json::json!({"gravity":123.0})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
        assert!(
            apply_preset_action(
                &edited,
                PresetAction::Save {
                    name: "Мой".into(),
                    overwrite: false
                }
            )
            .is_err()
        );
        let result = apply_preset_action(
            &edited,
            PresetAction::Save {
                name: "Мой".into(),
                overwrite: true,
            },
        )
        .unwrap();
        let file: FileConfig = toml::from_str(&result).unwrap();
        assert_eq!(file.saved_presets["Мой"].gravity, 123.);
        assert_eq!(file.resolve().unwrap().gravity, 123.);
    }

    #[test]
    fn rename_and_delete_active_preset_preserve_appearance() {
        let text = saved(
            "preset='dreamy'\ncolors=['#123ABC']\nfps_limit=45\nenabled=false",
            "Мой",
        );
        let renamed = apply_preset_action(
            &text,
            PresetAction::Rename {
                name: "Мой".into(),
                new_name: "Новое имя".into(),
            },
        )
        .unwrap();
        let file: FileConfig = toml::from_str(&renamed).unwrap();
        assert_eq!(file.resolve().unwrap().preset, "user:Новое имя");
        assert!(!file.saved_presets.contains_key("Мой"));
        let deleted = apply_preset_action(
            &renamed,
            PresetAction::Delete {
                name: "Новое имя".into(),
            },
        )
        .unwrap();
        let file: FileConfig = toml::from_str(&deleted).unwrap();
        let c = file.resolve().unwrap();
        assert_eq!(c.preset, "custom");
        assert_eq!(c.gravity, 34.);
        assert_eq!(c.fps_limit, 45);
        assert!(!c.enabled);
        assert_eq!(
            SavedPreset::from_config(&c).unwrap().colors,
            vec!["#123ABC"]
        );
        assert!(file.saved_presets.is_empty());
    }

    #[test]
    fn named_preset_names_are_data_not_paths_or_toml() {
        let name = "../Мой \"стиль\".夜";
        let text = saved("preset='minimal'", name);
        let file: FileConfig = toml::from_str(&text).unwrap();
        assert!(file.saved_presets.contains_key(name));
        assert_eq!(file.resolve().unwrap().particle_size, 4.);
        for name in [
            "",
            " пробел",
            "пробел ",
            "bad\nname",
            "bad\0name",
            &"a".repeat(65),
        ] {
            assert!(
                apply_preset_action(
                    "preset='custom'",
                    PresetAction::Save {
                        name: name.into(),
                        overwrite: false
                    }
                )
                .is_err()
            );
        }
    }

    #[test]
    fn named_presets_cannot_replace_builtins_or_select_missing_names() {
        let text = saved("preset='minimal'", "dreamy");
        let selected = apply_changes(
            &text,
            serde_json::json!({"preset":"dreamy"})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
        assert_eq!(
            toml::from_str::<FileConfig>(&selected)
                .unwrap()
                .resolve()
                .unwrap()
                .gravity,
            34.
        );
        assert!(apply_changes(&text, saved_preset_changes("Нет такого")).is_err());
        let second = saved(&text, "Второй");
        assert!(
            apply_preset_action(
                &second,
                PresetAction::Rename {
                    name: "Второй".into(),
                    new_name: "dreamy".into()
                }
            )
            .is_err()
        );
        assert!(
            apply_preset_action(
                &second,
                PresetAction::Delete {
                    name: "Нет такого".into()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn named_presets_are_validated_even_when_not_selected_and_bounded() {
        let mut file = FileConfig::default();
        let mut preset = SavedPreset::from_config(&file.resolve().unwrap()).unwrap();
        for gravity in [9999., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            preset.gravity = gravity;
            file.saved_presets.insert("Invalid".into(), preset.clone());
            assert!(file.resolve().is_err());
        }
        file.saved_presets.clear();
        preset.gravity = 75.;
        for i in 0..MAX_USER_PRESETS {
            file.saved_presets
                .insert(format!("Style {i}"), preset.clone());
        }
        assert!(file.resolve().is_ok());
        file.saved_presets.insert("One too many".into(), preset);
        assert!(file.resolve().is_err());
    }
}
