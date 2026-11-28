use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
        let name = preset_name(self.preset.as_deref().unwrap_or("osu-classic"))?;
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
    serde_json::from_value::<FileConfig>(serde_json::Value::Object(changes.clone()))?;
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

pub fn update(path: &Path, request: Update) -> Result<Snapshot> {
    let _lock = lock(path)?;
    let original = std::fs::read_to_string(path)?;
    ensure!(
        revision(&original) == request.revision,
        "Конфигурация изменена извне. Перечитайте файл перед сохранением."
    );
    ensure!(
        !request.reset || request.set.is_empty(),
        "Сброс нельзя совмещать с изменениями"
    );
    let text = if request.reset {
        include_str!("../config/config.toml").to_owned()
    } else {
        apply_changes(&original, request.set)?
    };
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
        ] {
            assert!(apply_changes("preset='dreamy'", value.as_object().unwrap().clone()).is_err());
        }
    }
}
