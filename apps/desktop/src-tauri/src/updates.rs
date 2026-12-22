//! Looks for a newer HarborTerm, and installs it when the person wants that.
//!
//! An update has to be signed with the key that belongs to `pubkey` in
//! `tauri.conf.json`. Without such a key, the app never looks for one.

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::Mutex;

use crate::App;

/// The newer version that the app has found.
#[derive(Default)]
pub struct Updates(Mutex<Option<Update>>);

#[derive(Serialize)]
pub struct NewVersion {
    version: String,
    notes: String,
}

/// Apps that somebody has built without a key get no updates.
pub fn are_possible(app: &AppHandle) -> bool {
    let settings = app.config().plugins.0.get("updater");
    let key = settings.and_then(|settings| settings["pubkey"].as_str());
    key.is_some_and(|key| !key.is_empty())
}

#[tauri::command]
pub async fn look_for_update(
    handle: AppHandle,
    app: State<'_, App>,
) -> Result<Option<NewVersion>, String> {
    if !are_possible(&handle) {
        return Err("This HarborTerm was built without updates.".into());
    }
    let explain = |error| format!("HarborTerm could not look for a new version: {error}");
    let updater = handle.updater().map_err(explain)?;
    let update = updater.check().await.map_err(explain)?;
    let found = update.as_ref().map(|update| NewVersion {
        version: update.version.clone(),
        notes: update.body.clone().unwrap_or_default(),
    });
    *app.updates.0.lock().await = update;
    Ok(found)
}

/// Ends with a restart of the app. `progress` gets numbers from 0 to 1.
#[tauri::command]
pub async fn install_update(
    handle: AppHandle,
    app: State<'_, App>,
    progress: Channel<f64>,
) -> Result<(), String> {
    // A second click waits here, and then there is nothing left to do.
    let mut found = app.updates.0.lock().await;
    let update = found.as_ref().ok_or("There is no new version.")?;
    let explain = |error| format!("HarborTerm could not install the new version: {error}");

    let mut received = 0;
    let count = |bytes: usize, all: Option<u64>| {
        received += bytes;
        if let Some(all) = all.filter(|all| *all > 0) {
            let _ = progress.send(received as f64 / all as f64);
        }
    };
    let package = update.download(count, || {}).await.map_err(explain)?;
    if cfg!(windows) {
        // The installer ends this program before it could say goodbye.
        app.close().await;
    }
    update.install(package).map_err(explain)?;
    *found = None;
    // Unlike `restart`, this lets the app say goodbye first.
    handle.request_restart();
    Ok(())
}
