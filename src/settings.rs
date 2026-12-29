//! Device preferences are available before sign-in. They contain no identity or tokens.
use crate::{connection::data_dir, profiles::private_dir};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub microinteractions: bool,
    pub motion: bool,
    pub sounds: bool,
    pub volume: f32,
    pub auto_download: bool,
    pub auto_update: bool,
    pub headless: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            microinteractions: true,
            motion: true,
            sounds: false,
            volume: 0.5,
            auto_download: true,
            auto_update: true,
            headless: true,
        }
    }
}

fn preferences(root: &Path, update: Option<&Settings>) -> Result<Settings, String> {
    let path = root.join("preferences.sqlite3");
    if update.is_none() && !path.try_exists().map_err(|_| "preferences_unavailable")? {
        return Ok(Settings::default());
    }
    private_dir(root)?;
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "preferences_unavailable")?;
    db.busy_timeout(std::time::Duration::from_millis(100))
        .map_err(|_| "preferences_unavailable")?;
    db.execute_batch("PRAGMA trusted_schema=OFF;
        CREATE TABLE IF NOT EXISTS preferences (id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL) STRICT;")
        .map_err(|_| "preferences_unavailable")?;
    let prefs = if let Some(settings) = update {
        settings.clone()
    } else {
        let json: Option<String> = db
            .query_row("SELECT body FROM preferences WHERE id=1", [], |r| r.get(0))
            .optional()
            .map_err(|_| "preferences_unavailable")?;
        match json {
            Some(raw) => serde_json::from_str(&raw).map_err(|_| "invalid_preferences")?,
            None => Settings::default(),
        }
    };
    if !(0.0..=1.0).contains(&prefs.volume) {
        return Err("invalid_preferences".into());
    }
    if update.is_some() {
        db.execute(
            "INSERT INTO preferences VALUES(1,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            [serde_json::to_string(&prefs).map_err(|_| "invalid_preferences")?],
        )
        .map_err(|_| "preferences_unavailable")?;
    }
    Ok(prefs)
}

pub fn load() -> Result<Settings, String> {
    preferences(&data_dir()?, None)
}

pub fn save(prefs: &Settings) -> Result<(), String> {
    preferences(&data_dir()?, Some(prefs)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::tests::Workspace;

    #[test]
    fn loads_silently_and_preserves_choices_across_restart() {
        let root = Workspace::new();
        let defaults = preferences(&root.0, None).unwrap();
        assert!(!defaults.sounds && defaults.auto_download && defaults.auto_update);
        assert!(!root.0.join("preferences.sqlite3").exists());
        let custom = Settings {
            motion: false,
            sounds: true,
            headless: false,
            volume: 0.24,
            auto_download: false,
            auto_update: false,
            microinteractions: false,
        };
        preferences(&root.0, Some(&custom)).unwrap();
        assert_eq!(preferences(&root.0, None).unwrap(), custom);
        for value in [f32::NAN, -0.1, 1.1] {
            let bad = Settings {
                volume: value,
                ..custom.clone()
            };
            assert!(preferences(&root.0, Some(&bad)).is_err());
        }
        assert_eq!(preferences(&root.0, None).unwrap(), custom);
    }
}
