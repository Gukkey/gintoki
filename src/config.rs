use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    let base = directories::ProjectDirs::from("com", "gintoki", "gintoki")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&base);
    base
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub refract_key: Option<String>,
    #[serde(default = "default_refresh_days")]
    pub discord_refresh_days: u32,
    #[serde(default)]
    pub last_discord_refresh: Option<String>,
    #[serde(default = "default_poll_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_targets")]
    pub enabled_targets: Vec<String>,
    #[serde(default)]
    pub start_hidden_to_tray: bool,
}

fn default_refresh_days() -> u32 {
    7
}
fn default_poll_secs() -> u64 {
    5
}
fn default_targets() -> Vec<String> {
    vec!["refract".to_string()]
}

impl Default for Config {
    fn default() -> Self {
        Self {
            refract_key: None,
            discord_refresh_days: default_refresh_days(),
            last_discord_refresh: None,
            poll_interval_secs: default_poll_secs(),
            enabled_targets: default_targets(),
            start_hidden_to_tray: false,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        let base = directories::ProjectDirs::from("com", "gintoki", "gintoki")
            .map(|d| d.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("config.json")
    }

    pub fn load() -> Self {
        let p = Self::path();
        if let Ok(s) = std::fs::read_to_string(&p) {
            serde_json::from_str(&s).unwrap_or_default()
        } else {
            Self::default()
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let p = Self::path();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}
