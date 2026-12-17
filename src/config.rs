//! Legacy ~/.config/cefiro-terminal/config.toml ([[hosts]]), imported once into
//! profiles.toml on first run.

use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub hosts: Vec<HostEntry>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct HostEntry {
    pub name: String,
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub group: Option<String>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
}

pub fn path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".config/cefiro-terminal/config.toml")
}

pub fn load() -> Result<Config, String> {
    match std::fs::read_to_string(path()) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("config.toml: {e}")),
        Err(_) => Ok(Config::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legacy_hosts() {
        let c: Config = toml::from_str(
            r#"
# comentario
[[hosts]]
name = "a"
host = "10.0.0.1"
user = "root"
group = "Lab"
"#,
        )
        .unwrap();
        assert_eq!(c.hosts[0].group.as_deref(), Some("Lab"));
        assert_eq!(c.hosts[0].port, None);
    }
}
