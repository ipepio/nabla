//! Phone preferences never round-trip through the remote protocol.
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MobileSettings {
    pub language: String,
    pub theme: String,
    pub text_size: String,
    pub notifications: bool,
    pub app_lock: bool,
    pub voice: VoicePreferences,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VoicePreferences {
    pub stt_model: String,
    pub tts_model: String,
    pub tts_voice: String,
    pub tts_speed: f32,
    pub auto_read: bool,
}

impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            stt_model: String::new(),
            tts_model: String::new(),
            tts_voice: String::new(),
            tts_speed: 1.0,
            auto_read: false,
        }
    }
}
impl Default for MobileSettings {
    fn default() -> Self {
        Self {
            language: "system".into(),
            theme: "system".into(),
            text_size: "normal".into(),
            notifications: false,
            app_lock: false,
            voice: VoicePreferences::default(),
        }
    }
}

pub fn stt_supported(id: &str) -> bool {
    matches!(id, "moonshine-tiny-es" | "moonshine-tiny-en")
}

impl MobileSettings {
    fn validate(&self) -> Result<(), String> {
        let v = &self.voice;
        if !matches!(self.language.as_str(), "system" | "en" | "es")
            || !matches!(self.theme.as_str(), "system" | "light" | "dark")
            || !matches!(self.text_size.as_str(), "small" | "normal" | "large")
            || !(0.5..=2.0).contains(&v.tts_speed)
            || (!v.stt_model.is_empty() && !stt_supported(&v.stt_model))
            || !crate::phone_catalog::valid_selection(&v.tts_model, &v.tts_voice)
        {
            return Err("Unsupported phone preference or voice".into());
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let prefs: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        prefs.validate()?;
        Ok(prefs)
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let parent = path.parent().ok_or("Missing app directory")?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, bytes)
            .and_then(|_| fs::rename(tmp, path))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_device_local_atomic_and_fail_closed() {
        let root = std::env::temp_dir().join(format!("nabla-mobile-prefs-{}", std::process::id()));
        let path = root.join("settings.json");
        let mut prefs = MobileSettings::load(&path).unwrap();
        assert_eq!(prefs.language, "system");
        prefs.theme = "dark".into();
        prefs.app_lock = true;
        prefs.save(&path).unwrap();
        assert!(MobileSettings::load(&path).unwrap().app_lock);
        assert!(MobileSettings::load(&root).is_err());
        prefs.voice.tts_speed = 9.0;
        assert!(prefs.save(&path).is_err());
        assert_eq!(MobileSettings::load(&path).unwrap().voice.tts_speed, 1.0);
        std::fs::write(&path, "{").unwrap();
        assert!(MobileSettings::load(&path).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn phonon_persists_only_with_its_own_packs() {
        let mut settings = MobileSettings::default();
        settings.voice.tts_model = "phonon-40m-es".into();
        settings.voice.tts_voice = "b6FvJAiokjdqIti4".into();
        assert!(settings.validate().is_ok());
        settings.voice.tts_voice = "ef_dora".into();
        assert!(settings.validate().is_err());
        settings.voice.tts_model = "kokoro-82m".into();
        assert!(settings.validate().is_ok());
        settings.voice.tts_voice = "b6FvJAiokjdqIti4".into();
        assert!(settings.validate().is_err());
    }

    #[test]
    fn reject_invalid_model_and_preferences() {
        for input in [
            r#"{"voice":{"sttModel":"../escape"}}"#,
            r#"{"theme":"dim"}"#,
            r#"{"language":"fr"}"#,
            r#"{"textSize":"xl"}"#,
            r#"{"voice":{"ttsVoice":"ef_dora"}}"#,
        ] {
            let settings: MobileSettings = serde_json::from_str(input).unwrap();
            assert!(settings.validate().is_err(), "{input}");
        }
        let encoded = serde_json::to_value(MobileSettings::default()).unwrap();
        assert_eq!(encoded["voice"]["autoRead"], false);
        assert_eq!(encoded["textSize"], "normal");
    }
}
