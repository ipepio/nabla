//! Local navigation hint, never a grant. No workspace name, session IDs or chat text.
//! Keep it separate from the strict, security-sensitive settings format for downgrades.
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::Mutex};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Position {
    peer_id: String,
    workspace_id: i64,
}

pub struct LastWorkspace {
    path: PathBuf,
    value: Mutex<Option<Position>>,
}

impl Position {
    fn valid(&self) -> bool {
        self.workspace_id > 0 && self.peer_id.parse::<nabla_remote::EndpointId>().is_ok()
    }
}

impl LastWorkspace {
    pub fn new(path: PathBuf) -> Self {
        let saved = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .filter(Position::valid);
        Self {
            path,
            value: Mutex::new(saved),
        }
    }

    pub fn access(&self, save: bool, next: Option<Position>) -> Result<Option<Position>, String> {
        let mut current = self.value.lock().map_err(|_| "Navigation unavailable")?;
        if save && *current != next {
            if next.as_ref().is_some_and(|p| !p.valid()) {
                return Err("Invalid workspace".into());
            }
            let tmp = self.path.with_extension("tmp");
            let bytes = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
            fs::write(&tmp, bytes)
                .and_then(|_| fs::rename(tmp, &self.path))
                .map_err(|e| e.to_string())?;
            *current = next;
        }
        Ok(current.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_or_missing_hint_never_breaks_launch() {
        let path = std::env::temp_dir().join(format!("nabla-position-{}.json", std::process::id()));
        fs::write(&path, "{").unwrap();
        let last = LastWorkspace::new(path.clone());
        assert_eq!(last.access(false, None).unwrap(), None);
        assert!(
            last.access(
                true,
                Some(Position {
                    peer_id: "../test".into(),
                    workspace_id: 1
                })
            )
            .is_err()
        );
        let saved = Some(Position {
            peer_id: "5866666666666666666666666666666666666666666666666666666666666666".into(),
            workspace_id: 7,
        });
        assert_eq!(last.access(true, saved.clone()).unwrap(), saved);
        assert_eq!(
            LastWorkspace::new(path.clone())
                .access(false, None)
                .unwrap(),
            saved
        );
        last.access(true, None).unwrap();
        assert!(
            LastWorkspace::new(path.clone())
                .access(false, None)
                .unwrap()
                .is_none()
        );
        fs::remove_file(path).unwrap();
    }
}
