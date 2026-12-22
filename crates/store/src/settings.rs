use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::{Error, Store};

/// What the person has chosen for the whole app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub theme: Theme,
    /// The size of the text in the terminals, in pixels.
    pub text_size: u8,
    /// Lines that a terminal keeps above its screen.
    pub kept_lines: u32,
    /// Look for a newer HarborTerm at every start.
    pub look_for_updates: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    /// Light or dark, like the rest of the computer.
    #[default]
    System,
    Light,
    Dark,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            text_size: 13,
            kept_lines: 10_000,
            look_for_updates: true,
        }
    }
}

impl Settings {
    fn tidy(mut self) -> Self {
        self.text_size = self.text_size.clamp(8, 32);
        // A line of a wide terminal takes about 2 KB of memory.
        self.kept_lines = self.kept_lines.min(100_000);
        self
    }
}

impl Store {
    /// Settings that this version cannot read are no reason to stay closed, so
    /// they count as not set.
    pub fn settings(&self) -> Result<Settings, Error> {
        let database = self.database();
        let found: Option<String> = database
            .query_row("SELECT content FROM settings", [], |row| row.get(0))
            .optional()?;
        let settings = found.and_then(|text| serde_json::from_str::<Settings>(&text).ok());
        Ok(settings.unwrap_or_default().tidy())
    }

    pub fn save_settings(&self, settings: Settings) -> Result<Settings, Error> {
        let settings = settings.tidy();
        let text = serde_json::json!(settings).to_string();
        let change = "INSERT OR REPLACE INTO settings (id, content) VALUES (1, ?)";
        self.database().execute(change, [text])?;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_stay_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("hosts.db");
        let store = Store::open(&file).unwrap();
        assert_eq!(store.settings().unwrap(), Settings::default());
        for theme in [Theme::Light, Theme::Dark] {
            let settings = Settings {
                theme,
                text_size: 200,
                kept_lines: 500,
                look_for_updates: false,
            };
            let saved = store.save_settings(settings).unwrap();
            assert_eq!((saved.text_size, saved.kept_lines), (32, 500));
        }
        drop(store);
        let store = Store::open(&file).unwrap();
        assert_eq!(store.settings().unwrap().theme, Theme::Dark);
    }

    #[test]
    fn unknown_settings_do_not_stop_the_app() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("hosts.db")).unwrap();
        let write = |text: &str| {
            let change = "INSERT OR REPLACE INTO settings (id, content) VALUES (1, ?)";
            store.database().execute(change, [text]).unwrap();
        };
        write(r#"{"theme":"dark","later":true}"#);
        assert_eq!(store.settings().unwrap().theme, Theme::Dark);
        write(r#"{"theme":"sepia"}"#);
        assert_eq!(store.settings().unwrap(), Settings::default());
    }
}
