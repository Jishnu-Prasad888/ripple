//! Where Ripple keeps its files.

use std::path::PathBuf;

fn home() -> PathBuf {
    directories::BaseDirs::new().map_or_else(|| PathBuf::from("."), |b| b.home_dir().to_path_buf())
}

/// `~/.config/ripple`
pub fn config_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "ripple").map_or_else(
        || home().join(".config/ripple"),
        |p| p.config_dir().to_path_buf(),
    )
}

pub fn settings_file() -> PathBuf {
    config_dir().join("settings.toml")
}

/// Calibration for one device, keyed by its serial number.
pub fn calibration_file(serial: &str) -> PathBuf {
    let safe: String = serial
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    config_dir()
        .join("calibration")
        .join(format!("{safe}.toml"))
}

/// `~/.config/ripple/setups`, named setups.
pub fn setups_dir() -> PathBuf {
    config_dir().join("setups")
}

/// `~/Documents/Ripple`, where captures are saved by default.
pub fn captures_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.document_dir().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| home().join("Documents"))
        .join("Ripple")
}

/// `~/Pictures/Ripple`, where screenshots go.
pub fn pictures_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.picture_dir().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| home().join("Pictures"))
        .join("Ripple")
}

/// Local timestamp for file names, e.g. `2026-12-04_22-41-07`.
pub fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
}
