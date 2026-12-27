use crate::{AppError, Result};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct State {
    #[serde(default)]
    pub last_address: Option<String>,
    #[serde(default)]
    pub probe_status: std::collections::BTreeMap<String, String>,
}

pub fn state_path() -> PathBuf {
    if let Ok(p) = std::env::var("ADBAGENT_STATE") {
        return PathBuf::from(p);
    }
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(".config")
        });
    base.join("adbagent").join("state.json")
}

pub fn load() -> Result<State> {
    let path = state_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| AppError::new("state", format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(AppError::new("state", format!("{}: {e}", path.display()))),
    }
}

pub fn save(state: &State) -> Result<()> {
    let path = state_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| AppError::new("state", format!("{}: {e}", parent.display())))?;
    }
    let text =
        serde_json::to_string_pretty(state).map_err(|e| AppError::new("state", e.to_string()))?;
    std::fs::write(&path, text)
        .map_err(|e| AppError::new("state", format!("{}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_roundtrip() {
        let p =
            std::env::temp_dir().join(format!("adbagent-state-test-{}.json", std::process::id()));
        std::env::set_var("ADBAGENT_STATE", &p);
        let s = State {
            last_address: Some("192.0.2.10:5555".into()),
            ..Default::default()
        };
        save(&s).unwrap();
        assert_eq!(load().unwrap(), s);
        let _ = std::fs::remove_file(p);
    }
}
