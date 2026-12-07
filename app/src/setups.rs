//! Named setups: whole settings saved as TOML in `~/.config/ripple/setups/`.

use ripple_engine::Settings;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Longest setup name, in characters.
const MAX_NAME: usize = 80;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupInfo {
    pub name: String,
    /// Local time, RFC 3339.
    pub modified: String,
}

/// The file for setup `name` in `dir`. Names are plain words: letters,
/// digits, spaces and `- _ . ( ) + ,`, not starting with a dot, so a name
/// can never reach outside `dir`.
pub fn setup_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    let ok_char = |c: char| c.is_alphanumeric() || " -_.()+,".contains(c);
    if name.is_empty()
        || name.chars().count() > MAX_NAME
        || name.starts_with('.')
        || !name.chars().all(ok_char)
    {
        return Err(format!(
            "invalid setup name {name:?}: use letters, digits, spaces and - _ . ( ) + ,"
        ));
    }
    Ok(dir.join(format!("{name}.toml")))
}

/// Setups in `dir`, newest first.
pub fn list(dir: &Path) -> Vec<SetupInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(std::time::SystemTime, SetupInfo)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "toml") {
                return None;
            }
            let name = p.file_stem()?.to_string_lossy().into_owned();
            setup_path(dir, &name).ok()?;
            let modified = e.metadata().and_then(|m| m.modified()).ok()?;
            let local: chrono::DateTime<chrono::Local> = modified.into();
            Some((
                modified,
                SetupInfo {
                    name,
                    modified: local.to_rfc3339(),
                },
            ))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    out.into_iter().map(|(_, i)| i).collect()
}

/// Save `settings` as setup `name`, without the window-specific
/// `display.columns` and `theme`.
pub fn save(dir: &Path, name: &str, settings: &Settings) -> Result<(), String> {
    let path = setup_path(dir, name)?;
    let mut value = toml::Value::try_from(settings).map_err(|e| e.to_string())?;
    if let Some(t) = value.as_table_mut() {
        t.remove("theme");
        if let Some(d) = t.get_mut("display").and_then(toml::Value::as_table_mut) {
            d.remove("columns");
        }
    }
    let text = toml::to_string_pretty(&value).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Load setup `name`, keeping `current`'s `display.columns` and `theme`.
/// The result is normalised.
pub fn load(dir: &Path, name: &str, current: &Settings) -> Result<Settings, String> {
    let path = setup_path(dir, name)?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("setup {name:?}: {e}"))?;
    let mut s: Settings = toml::from_str(&text).map_err(|e| format!("setup {name:?}: {e}"))?;
    s.display.columns = current.display.columns;
    s.theme = current.theme;
    Ok(s.normalized())
}

pub fn delete(dir: &Path, name: &str) -> Result<(), String> {
    let path = setup_path(dir, name)?;
    std::fs::remove_file(&path).map_err(|e| format!("setup {name:?}: {e}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ripple_engine::settings::{DecoderKind, Theme, TriggerType};

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ripple-setups-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn names_cannot_escape_the_directory() {
        let dir = Path::new("/x/setups");
        for bad in [
            "",
            "   ",
            "..",
            ".hidden",
            "../evil",
            "a/b",
            "a\\b",
            "/etc/passwd",
            "nul\0byte",
            "line\nbreak",
            "~",
            "$HOME",
            &"x".repeat(81),
        ] {
            assert!(setup_path(dir, bad).is_err(), "{bad:?} accepted");
        }
        for good in ["UART 9600", "probe-comp_1", "Bode (RC) v1.2", "Ünïcode"] {
            let p = setup_path(dir, good).unwrap();
            assert_eq!(p.parent(), Some(dir), "{good:?}");
        }
        assert_eq!(
            setup_path(dir, " padded ").unwrap(),
            dir.join("padded.toml")
        );
    }

    #[test]
    fn sigrok_lane_survives_toml() {
        use ripple_engine::settings::SigrokValue;
        let mut s = Settings::default();
        let d = &mut s.decoders[0];
        d.kind = DecoderKind::Sigrok;
        d.sigrok.decoder = "uart".into();
        d.sigrok.channels.insert("rx".into(), 1);
        d.sigrok
            .options
            .insert("baudrate".into(), SigrokValue::Int(9600));
        d.sigrok
            .options
            .insert("parity".into(), SigrokValue::Str("even".into()));
        d.sigrok
            .options
            .insert("sample_point".into(), SigrokValue::Float(62.5));
        d.sigrok.stack = "midi".into();
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.decoders[0], s.decoders[0], "{text}");
    }

    #[test]
    fn save_list_load_delete() {
        let dir = temp_dir("roundtrip");
        let mut s = Settings::default();
        s.timebase.sec_per_div = 2e-4;
        s.trigger.kind = TriggerType::Pulse;
        s.decoders[1].enabled = true;
        s.decoders[1].kind = DecoderKind::Spi;
        s.decoders[1].threshold = [Some(1.4), None];
        s.display.columns = 999;
        s.theme = Theme::Light;
        save(&dir, "first", &s).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        save(&dir, "second", &Settings::default()).unwrap();
        let text = std::fs::read_to_string(dir.join("first.toml")).unwrap();
        assert!(
            !text.contains("columns") && !text.contains("theme"),
            "{text}"
        );

        let names: Vec<String> = list(&dir).into_iter().map(|i| i.name).collect();
        assert_eq!(names, ["second", "first"]);

        let mut current = Settings::default();
        current.display.columns = 1234;
        let loaded = load(&dir, "first", &current).unwrap();
        let mut want = s.clone();
        want.display.columns = 1234;
        want.theme = current.theme;
        assert_eq!(loaded, want.normalized());

        delete(&dir, "first").unwrap();
        assert!(load(&dir, "first", &current).is_err());
        assert!(delete(&dir, "../first").is_err());
        assert_eq!(list(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
