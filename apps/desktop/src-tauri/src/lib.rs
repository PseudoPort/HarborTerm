mod files;
mod pane;
mod shells;

use std::path::PathBuf;
use std::sync::Arc;

use harborterm_core::{HostAddress, Route, pick_route};
use harborterm_ssh::KnownHosts;
use harborterm_store::{Host, Hosts};
use serde::Serialize;
use tauri::webview::PageLoadEvent;
use tauri::{Manager, State, WebviewWindowBuilder};

use crate::shells::Shells;

struct App {
    hosts: Hosts,
    shells: Shells,
}

#[derive(Serialize)]
struct AddressPreview {
    address: HostAddress,
    route: Route,
}

/// Reads an address and says which way it would connect. Opens nothing.
#[tauri::command]
fn preview_address(input: &str) -> Result<AddressPreview, String> {
    let address = HostAddress::parse(input).map_err(|e| e.to_string())?;
    // There are no VPN profiles yet, so every host goes directly.
    let route = pick_route(&address.host, &[]);
    Ok(AddressPreview { address, route })
}

#[tauri::command]
fn list_hosts(app: State<'_, App>) -> Result<Vec<Host>, String> {
    app.hosts.all().map_err(|e| e.to_string())
}

#[tauri::command]
fn save_host(app: State<'_, App>, host: Host) -> Result<Host, String> {
    app.hosts.save(host).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_host(app: State<'_, App>, id: i64) -> Result<(), String> {
    app.hosts.delete(id).map_err(|e| e.to_string())
}

/// A folder of its own keeps a test apart from the real hosts.
fn data_folder(app: &tauri::App) -> tauri::Result<PathBuf> {
    match std::env::var_os("HARBORTERM_DATA") {
        Some(folder) => Ok(folder.into()),
        None => app.path().app_data_dir(),
    }
}

fn set_up(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let folder = data_folder(app)?;
    std::fs::create_dir_all(&folder)?;
    let shared = app.path().home_dir()?.join(".ssh").join("known_hosts");
    let known_hosts = KnownHosts::new(folder.join("known_hosts"), Some(shared));
    app.manage(App {
        hosts: Hosts::open(&folder.join("hosts.db"))?,
        shells: Shells::new(Arc::new(known_hosts)),
    });

    // The page asks for its hosts at once, so the window comes last.
    for window in &app.config().app.windows {
        WebviewWindowBuilder::from_config(app, window)?.build()?;
    }
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .setup(set_up)
        .on_page_load(|webview, page| {
            // A page that loads again has forgotten its terminals.
            if page.event() == PageLoadEvent::Started {
                webview.state::<App>().shells.close_all();
            }
        })
        .invoke_handler(tauri::generate_handler![
            preview_address,
            list_hosts,
            save_host,
            delete_host,
            shells::open_shell,
            shells::close_shell,
            shells::write_shell,
            shells::resize_shell,
            shells::reconnect_shell,
            shells::shell_was_shown,
            shells::answer_shell,
            files::open_files,
            files::close_files,
            files::list_remote,
            files::create_remote_folder,
            files::list_local,
            files::create_local_folder,
            files::add_transfers,
            files::pause_transfers,
            files::answer_transfer,
            files::retry_transfer,
            files::cancel_transfer,
            files::clear_transfers,
            files::answer_files,
        ])
        .run(tauri::generate_context!())
        .expect("HarborTerm could not start");
}
