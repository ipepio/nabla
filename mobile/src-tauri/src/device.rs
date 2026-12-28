//! Device-specific consent never passes through the workstation's RPC layer.
use crate::preferences::MobileSettings;
use std::{path::PathBuf, sync::Mutex};

#[cfg(target_os = "ios")]
unsafe extern "C" {
    fn nabla_observe();
    fn nabla_haptic();
    fn nabla_level() -> u32;
    fn nabla_verified() -> bool;
    fn nabla_request(operation: u32) -> bool;
    fn nabla_notice(language: u32) -> bool;
}

pub struct Device {
    path: PathBuf,
    pub settings: Mutex<Result<MobileSettings, String>>,
}

impl Device {
    pub fn new(path: PathBuf) -> Self {
        #[cfg(target_os = "ios")]
        // SAFETY: installed once by Tauri setup. The observer retains no Rust data.
        unsafe {
            nabla_observe()
        };
        let settings = Mutex::new(MobileSettings::load(&path));
        Self { path, settings }
    }

    pub fn read(&self) -> Result<MobileSettings, String> {
        self.settings
            .lock()
            .map_err(|_| "Device settings unavailable")?
            .clone()
    }

    pub fn authorized(&self) -> Result<MobileSettings, String> {
        let prefs = self.read()?;
        if prefs.app_lock && !verified() {
            return Err("Unlock Nabla first".into());
        }
        Ok(prefs)
    }

    // Called on a blocking worker, never on the main thread. A permission prompt
    // may outlive the requesting view; recheck access immediately before commit.
    pub fn save(&self, next: MobileSettings) -> Result<(), String> {
        if next.notifications && !self.authorized()?.notifications && !request(1) {
            return Err("Notifications were not authorized".into());
        }
        let mut current = self
            .settings
            .lock()
            .map_err(|_| "Device settings unavailable")?;
        let previous = current.as_ref().map_err(Clone::clone)?;
        if (previous.app_lock || next.app_lock) && !verified() {
            return Err("Device authentication required".into());
        }
        next.save(&self.path)?;
        *current = Ok(next);
        Ok(())
    }

    #[cfg(target_os = "ios")]
    pub fn haptic(&self) -> Result<(), String> {
        self.authorized()?;
        // SAFETY: UIKit feedback is dispatched on main. No borrowed data.
        unsafe { nabla_haptic() };
        Ok(())
    }

    #[cfg(target_os = "ios")]
    pub fn level(&self) -> Result<u32, String> {
        self.authorized()?;
        // SAFETY: reads and resets a scalar atomic. No access to audio buffers.
        Ok(unsafe { nabla_level() })
    }

    pub fn notify(&self) -> Result<(), String> {
        let prefs = self.read()?;
        if !prefs.notifications {
            return Err("Notifications disabled".into());
        }
        #[cfg(target_os = "ios")]
        {
            let lang = match prefs.language.as_str() {
                "es" => 1,
                "en" => 2,
                _ => 0,
            };
            // SAFETY: only a language enum crosses the ABI; no conversation data.
            if unsafe { nabla_notice(lang) } {
                return Ok(());
            }
        }
        Err("Local notification unavailable".into())
    }
}

#[cfg(target_os = "ios")]
fn verified() -> bool {
    // SAFETY: reads the native atomic flag cleared on entry to the background.
    unsafe { nabla_verified() }
}
#[cfg(target_os = "ios")]
pub fn request(operation: u32) -> bool {
    // SAFETY: arguments and results are values. Caller runs on a blocking worker.
    unsafe { nabla_request(operation) }
}
#[cfg(not(target_os = "ios"))]
fn verified() -> bool {
    false
}
#[cfg(not(target_os = "ios"))]
pub fn request(_: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_failed_authentication_cannot_disable_a_saved_lock() {
        let path = std::env::temp_dir().join(format!("nabla-locked-{}.json", std::process::id()));
        MobileSettings {
            app_lock: true,
            ..MobileSettings::default()
        }
        .save(&path)
        .unwrap();
        let device = Device::new(path.clone());
        assert!(device.authorized().is_err());
        assert!(device.save(MobileSettings::default()).is_err());
        assert!(device.notify().is_err());
        assert!(device.read().unwrap().app_lock);
        std::fs::remove_file(path).unwrap();
    }
}
