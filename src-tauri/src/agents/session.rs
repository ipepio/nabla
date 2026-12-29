//! Sparse, subtractive changes for one indexed parent. Profiles are resolved
//! against the current global file on every read, never copied into a session.
use super::{AgentsConfig, config_path, load};
use crate::settings;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProfileOverride {
    pub name: String,
    pub disabled: bool,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub model: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Overrides {
    pub disabled: bool,
    pub profiles: Vec<ProfileOverride>,
}

/// The same basename is available in Pi's tool context and to the ACP host.
/// No path supplied by a workspace or webview participates in this lookup.
pub(crate) fn path(data: &Path, transcript: &Path) -> PathBuf {
    let mut name = transcript.file_name().unwrap_or_default().to_owned();
    name.push(".json");
    data.join("session-agents").join(name)
}

fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

impl Overrides {
    pub fn normalize(&mut self) -> Result<(), String> {
        let mut names = HashSet::new();
        for item in &mut self.profiles {
            item.name = item.name.trim().to_owned();
            if item.name.is_empty() || !names.insert(key(&item.name)) {
                return Err("Duplicate or empty subagent profile".into());
            }
            if let Some(model) = &mut item.model {
                *model = model.trim().to_owned();
                super::validate_model(model, &item.name).map_err(|e| e.to_string())?;
                if settings::parse_pi_model_pair(Some(model)).is_none()
                    || model.to_lowercase().starts_with("acp:")
                    || model.chars().any(char::is_control)
                {
                    return Err("Choose a Pi provider/model".into());
                }
            }
            if let Some(level) = &mut item.effort {
                *level = settings::parse_thinking_level(level)
                    .ok_or("Unknown reasoning effort")?
                    .to_owned();
            }
        }
        self.profiles
            .retain(|p| p.disabled || p.model.is_some() || p.effort.is_some());
        Ok(())
    }

    pub fn for_name(&self, name: &str) -> Option<&ProfileOverride> {
        let normalized = key(name);
        self.profiles.iter().find(|p| key(&p.name) == normalized)
    }

    pub fn apply(&self, mut global: AgentsConfig) -> AgentsConfig {
        if self.disabled {
            global.enabled = false;
        }
        if !global.enabled || self.profiles.is_empty() {
            return global;
        }
        // Expand templates before filtering: an all-disabled list must not
        // reactivate the global empty-store fallback.
        global.profiles = global.stored_or_default().to_vec();
        for profile in &mut global.profiles {
            if let Some(change) = self.for_name(&profile.name) {
                profile.enabled &= !change.disabled;
                if change.model.is_some() {
                    profile.model.clone_from(&change.model);
                }
                if change.effort.is_some() {
                    profile.effort.clone_from(&change.effort);
                }
            }
        }
        global
    }
}

pub(crate) fn read(data: &Path, transcript: &Path) -> Result<Overrides, String> {
    match fs::read(path(data, transcript)) {
        Ok(raw) => {
            let mut change: Overrides = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            change.normalize()?;
            Ok(change)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Overrides::default()),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn write(data: &Path, transcript: &Path, change: &Overrides) -> Result<(), String> {
    let file = path(data, transcript);
    if change == &Overrides::default() {
        return match fs::remove_file(file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let raw = serde_json::to_string_pretty(change).map_err(|e| e.to_string())?;
    settings::write_atomic(&file, &raw).map_err(|e| e.to_string())
}

pub(crate) fn effective(data: &Path, transcript: &Path) -> Result<AgentsConfig, String> {
    let global = load(&config_path(data)).map_err(|e| e.to_string())?;
    Ok(read(data, transcript)?.apply(global))
}

#[cfg(test)]
mod tests;
