//! The open file browsers, and what the page can do with them.

use std::sync::Arc;

use harborterm_ssh::{Conflict, Files, Folder, Order, Queue, local};
use harborterm_store::Host;
use tauri::State;
use tauri::async_runtime::spawn_blocking;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::App;
use crate::pane::{Answer, Pane};
use crate::shells::target;

/// Dropping it stops its transfers. What was copied so far stays, and the same
/// transfer goes on from there another time.
pub struct Browser {
    pub files: Arc<Files>,
    queue: Queue,
    pub pane: Arc<Pane>,
}

impl Browser {
    /// Needs a tokio runtime.
    pub fn new(files: Files, pane: Arc<Pane>) -> Self {
        let files = Arc::new(files);
        Self {
            queue: Queue::new(files.clone(), pane.clone()),
            files,
            pane,
        }
    }
}

const GONE: &str = "These files are closed.";

#[tauri::command]
pub async fn open_files(
    app: State<'_, App>,
    host: Host,
    events: Channel<InvokeResponseBody>,
) -> Result<u32, String> {
    let pane = Arc::new(Pane::new(events));
    Ok(app.shells.open_files(target(host)?, pane))
}

#[tauri::command]
pub async fn close_files(app: State<'_, App>, files: u32) -> Result<(), String> {
    app.shells.close_files(files);
    Ok(())
}

/// Without a path, this is the home folder.
#[tauri::command]
pub async fn list_remote(app: State<'_, App>, files: u32, path: String) -> Result<Folder, String> {
    let (files, pane) = app
        .shells
        .with_files(files, |browser| {
            (browser.files.clone(), browser.pane.clone())
        })
        .ok_or(GONE)?;
    let result = files.list(&path).await;
    pane.signed_in(files.is_connected().await);
    result.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_remote_folder(
    app: State<'_, App>,
    files: u32,
    folder: String,
    name: String,
) -> Result<(), String> {
    let files = app
        .shells
        .with_files(files, |browser| browser.files.clone())
        .ok_or(GONE)?;
    let result = files.create_folder(&folder, &name).await;
    result.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_local(path: String) -> Result<Folder, String> {
    let list = spawn_blocking(move || local::list(&path)).await;
    list.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_local_folder(folder: String, name: String) -> Result<(), String> {
    let made = spawn_blocking(move || local::create_folder(&folder, &name)).await;
    made.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_transfers(
    app: State<'_, App>,
    files: u32,
    orders: Vec<Order>,
) -> Result<(), String> {
    let add = |browser: &Browser| {
        orders
            .into_iter()
            .try_for_each(|order| browser.queue.add(order).map(drop))
    };
    let result = app.shells.with_files(files, add).ok_or(GONE)?;
    result.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn pause_transfers(app: State<'_, App>, files: u32, paused: bool) {
    app.shells.with_files(files, |browser| {
        if paused {
            browser.queue.pause_all();
        } else {
            browser.queue.resume_all();
        }
    });
}

#[tauri::command]
pub fn answer_transfer(app: State<'_, App>, files: u32, transfer: u32, conflict: Conflict) {
    app.shells
        .with_files(files, |browser| browser.queue.answer(transfer, conflict));
}

#[tauri::command]
pub fn retry_transfer(app: State<'_, App>, files: u32, transfer: u32) {
    app.shells
        .with_files(files, |browser| browser.queue.retry(transfer));
}

#[tauri::command]
pub fn cancel_transfer(app: State<'_, App>, files: u32, transfer: u32) {
    app.shells
        .with_files(files, |browser| browser.queue.cancel(transfer));
}

#[tauri::command]
pub fn clear_transfers(app: State<'_, App>, files: u32) {
    app.shells
        .with_files(files, |browser| browser.queue.clear_finished());
}

/// No answer means that the person has cancelled.
#[tauri::command]
pub fn answer_files(app: State<'_, App>, files: u32, question: u32, answer: Option<Answer>) {
    app.shells
        .with_files(files, |browser| browser.pane.answer(question, answer));
}
