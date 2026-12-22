//! The settings page, and what the app says about itself.

use harborterm_store::{Settings, Theme};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::App;
use crate::updates;
use crate::web::{Web, web_address};

/// The page and every window follow it by themselves.
pub fn show_theme(app: &AppHandle, theme: Theme) {
    app.set_theme(match theme {
        Theme::System => None,
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
    });
}

#[tauri::command]
pub fn settings(app: State<'_, App>) -> Result<Settings, String> {
    app.store.settings().map_err(|e| e.to_string())
}

/// Returns them as they are now, because some numbers have limits.
#[tauri::command]
pub fn save_settings(
    handle: AppHandle,
    app: State<'_, App>,
    settings: Settings,
) -> Result<Settings, String> {
    let saved = app.store.save_settings(settings);
    let saved = saved.map_err(|e| e.to_string())?;
    show_theme(&handle, saved.theme);
    Ok(saved)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    version: String,
    website: &'static str,
    can_update: bool,
}

const WEBSITE: &str = env!("CARGO_PKG_REPOSITORY");

#[tauri::command]
pub fn about(handle: AppHandle) -> About {
    About {
        version: handle.package_info().version.to_string(),
        website: WEBSITE,
        can_update: updates::are_possible(&handle),
    }
}

/// The page cannot choose the address.
#[tauri::command]
pub async fn open_website(handle: AppHandle) -> Result<(), String> {
    handle.open_browser(&web_address(WEBSITE)?)
}
