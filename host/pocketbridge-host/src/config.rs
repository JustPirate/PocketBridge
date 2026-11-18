use crate::tui::theme::ThemePreset;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BorderStyle {
    Plain,
    Rounded,
    Thick,
    Double,
}

impl BorderStyle {
    pub fn all() -> &'static [BorderStyle] {
        &[
            BorderStyle::Plain,
            BorderStyle::Rounded,
            BorderStyle::Thick,
            BorderStyle::Double,
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            BorderStyle::Plain => "Plain (Standard)",
            BorderStyle::Rounded => "Rounded (Modern)",
            BorderStyle::Thick => "Thick (Bold)",
            BorderStyle::Double => "Double (High Contrast)",
        }
    }

    pub fn next(&self) -> BorderStyle {
        match self {
            BorderStyle::Plain => BorderStyle::Rounded,
            BorderStyle::Rounded => BorderStyle::Thick,
            BorderStyle::Thick => BorderStyle::Double,
            BorderStyle::Double => BorderStyle::Plain,
        }
    }

    pub fn prev(&self) -> BorderStyle {
        match self {
            BorderStyle::Plain => BorderStyle::Double,
            BorderStyle::Rounded => BorderStyle::Plain,
            BorderStyle::Thick => BorderStyle::Rounded,
            BorderStyle::Double => BorderStyle::Thick,
        }
    }

    pub fn to_ratatui(&self) -> ratatui::widgets::BorderType {
        match self {
            BorderStyle::Plain => ratatui::widgets::BorderType::Plain,
            BorderStyle::Rounded => ratatui::widgets::BorderType::Rounded,
            BorderStyle::Thick => ratatui::widgets::BorderType::Thick,
            BorderStyle::Double => ratatui::widgets::BorderType::Double,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppearanceConfig {
    pub theme: ThemePreset,
    pub border_style: BorderStyle,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemePreset::DefaultLinux,
            border_style: BorderStyle::Rounded,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectivityConfig {
    pub adb_port: u16,
    pub rpc_port: u16,
    pub auto_reconnect: bool,
    pub ping_interval_secs: u64,
}

impl Default for ConnectivityConfig {
    fn default() -> Self {
        Self {
            adb_port: 5037,
            rpc_port: pocketbridge_core::DEFAULT_PORT,
            auto_reconnect: true,
            ping_interval_secs: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InferenceConfig {
    pub default_models_dir: String,
    pub default_context_size: u64,
    pub safety_margin_ram_mb: u64,
}

impl Default for InferenceConfig {
    fn default() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        let default_pocketbridge_models = format!("{home}/.pocketbridge/models");

        // Dynamically find first existing standard models dir, or default to ~/.pocketbridge/models
        let mut candidates = vec![
            PathBuf::from(&default_pocketbridge_models),
            PathBuf::from("models"),
        ];

        // Check user mount roots dynamically
        if let Ok(user) = std::env::var("USER") {
            for prefix in ["/run/media", "/media"] {
                if let Ok(entries) = std::fs::read_dir(format!("{prefix}/{user}")) {
                    for entry in entries.flatten() {
                        let sub = entry.path().join("models");
                        if sub.is_dir() {
                            candidates.push(sub);
                        }
                    }
                }
            }
        }

        let dir = candidates
            .into_iter()
            .find(|p| p.exists() && p.is_dir())
            .map(|p| p.display().to_string())
            .unwrap_or(default_pocketbridge_models);

        Self {
            default_models_dir: dir,
            default_context_size: 2048,
            safety_margin_ram_mb: 512,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SchedulerPoliciesConfig {
    pub battery_cutoff_pct: u8,
    pub reject_severe_thermal: bool,
    pub speedup_margin: f64,
}

impl Default for SchedulerPoliciesConfig {
    fn default() -> Self {
        Self {
            battery_cutoff_pct: 15,
            reject_severe_thermal: true,
            speedup_margin: 1.15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    pub default_log_level: String,
    pub log_persistence: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            default_log_level: "Info".to_string(),
            log_persistence: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AppConfig {
    pub appearance: AppearanceConfig,
    pub connectivity: ConnectivityConfig,
    pub inference: InferenceConfig,
    pub scheduler: SchedulerPoliciesConfig,
    pub logging: LoggingConfig,
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home)
            .join(".pocketbridge")
            .join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        Self::load_from_path(&path).unwrap_or_default()
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)?;
        let config: Self = serde_json::from_str(&content)?;
        Ok(config)
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path();
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        let content = serde_json::to_string_pretty(self)?;
        pocketbridge_core::StorageGuard::validate_write_destination(
            path,
            content.len() as u64,
            50,
        )?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_config_defaults_and_roundtrip() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("config.json");

        let default_config = AppConfig::default();
        assert_eq!(default_config.appearance.theme, ThemePreset::DefaultLinux);
        assert_eq!(
            default_config.connectivity.rpc_port,
            pocketbridge_core::DEFAULT_PORT
        );
        assert_eq!(default_config.inference.default_context_size, 2048);
        assert_eq!(default_config.scheduler.battery_cutoff_pct, 15);
        assert!(default_config.scheduler.reject_severe_thermal);

        default_config.save_to_path(&config_path).unwrap();
        assert!(config_path.exists());

        let loaded = AppConfig::load_from_path(&config_path).unwrap();
        assert_eq!(loaded, default_config);
    }

    #[test]
    fn test_config_modifications_and_persistence() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("nested").join("sub").join("pb_config.json");

        let mut config = AppConfig::default();
        config.appearance.theme = ThemePreset::TokyoNight;
        config.appearance.border_style = BorderStyle::Thick;
        config.connectivity.adb_port = 5038;
        config.connectivity.auto_reconnect = false;
        config.inference.default_context_size = 4096;
        config.scheduler.speedup_margin = 1.25;
        config.logging.default_log_level = "Debug".to_string();

        config.save_to_path(&config_path).unwrap();

        let loaded = AppConfig::load_from_path(&config_path).unwrap();
        assert_eq!(loaded.appearance.theme, ThemePreset::TokyoNight);
        assert_eq!(loaded.appearance.border_style, BorderStyle::Thick);
        assert_eq!(loaded.connectivity.adb_port, 5038);
        assert!(!loaded.connectivity.auto_reconnect);
        assert_eq!(loaded.inference.default_context_size, 4096);
        assert_eq!(loaded.scheduler.speedup_margin, 1.25);
        assert_eq!(loaded.logging.default_log_level, "Debug");
    }

    #[test]
    fn test_border_style_cycle() {
        let b = BorderStyle::Plain;
        assert_eq!(b.next(), BorderStyle::Rounded);
        assert_eq!(b.next().next(), BorderStyle::Thick);
        assert_eq!(b.next().next().next(), BorderStyle::Double);
        assert_eq!(b.next().next().next().next(), BorderStyle::Plain);
        assert_eq!(b.prev(), BorderStyle::Double);
    }

    #[test]
    fn test_config_corrupted_json_fallback() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("corrupted.json");
        std::fs::write(&config_path, "NOT_JSON_AT_ALL {::}").unwrap();

        // Direct load_from_path returns an Err
        assert!(AppConfig::load_from_path(&config_path).is_err());

        // Safe fallback wrapper defaults to safe default AppConfig
        let fallback = AppConfig::load_from_path(&config_path).unwrap_or_default();
        assert_eq!(fallback, AppConfig::default());
    }

    #[test]
    fn test_config_empty_file_fallback() {
        let dir = tempdir().unwrap();
        let config_path = dir.path().join("empty.json");
        std::fs::write(&config_path, "").unwrap();

        let fallback = AppConfig::load_from_path(&config_path).unwrap_or_default();
        assert_eq!(fallback, AppConfig::default());
    }
}
