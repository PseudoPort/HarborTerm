mod dialer;
mod files;
#[cfg(target_os = "macos")]
mod menu;
mod pane;
mod questions;
mod settings;
mod sharing;
mod shells;
mod updates;
mod vpns;
mod web;

use std::path::PathBuf;
use std::sync::Arc;

use harborterm_core::{HostAddress, Route, Way, pick_route};
use harborterm_ssh::KnownHosts;
use harborterm_store::{Host, Store};
use serde::Serialize;
use tauri::webview::PageLoadEvent;
use tauri::{Manager, RunEvent, State, WebviewWindowBuilder, WindowEvent};

use crate::dialer::Ways;
use crate::shells::Shells;
use crate::updates::Updates;
use crate::vpns::Vpns;

/// The name that Tauri gives to the window in `tauri.conf.json`.
const MAIN: &str = "main";

struct App {
    store: Arc<Store>,
    shells: Shells,
    vpns: Arc<Vpns>,
    updates: Updates,
}

impl App {
    /// Says goodbye to every host and gateway.
    async fn close(&self) {
        self.shells.close_all();
        self.vpns.close().await;
    }
}

#[derive(Serialize)]
struct AddressPreview {
    address: HostAddress,
    route: Route,
}

/// Reads an address and says which way it would connect. Opens nothing.
#[tauri::command]
fn preview_address(app: State<'_, App>, input: &str) -> Result<AddressPreview, String> {
    let address = HostAddress::parse(input).map_err(|e| e.to_string())?;
    let route = pick_route(first_host(&address), &app.vpns.scopes());
    Ok(AddressPreview { address, route })
}

#[tauri::command]
fn list_hosts(app: State<'_, App>) -> Result<Vec<Host>, String> {
    app.store.hosts().map_err(|e| e.to_string())
}

/// The hosts that are behind a VPN, with the number of the VPN.
#[tauri::command]
fn hosts_behind_vpns(app: State<'_, App>) -> Result<Vec<(i64, i64)>, String> {
    let vpns = app.vpns.scopes();
    let hosts = app.store.hosts().map_err(|e| e.to_string())?;
    let behind = hosts.iter().filter_map(|host| {
        let vpn = match host.way {
            Way::Direct => None,
            Way::Vpn(vpn) => Some(vpn),
            Way::Automatic => match pick_route(first_host(&host.target().ok()?), &vpns) {
                Route::Vpn { id, .. } => Some(id),
                Route::Direct => None,
            },
        };
        Some((host.id?, vpn?))
    });
    Ok(behind.collect())
}

/// The first one on the way. Only this one needs a route.
fn first_host(address: &HostAddress) -> &str {
    let first = address.jump_hosts.first().map(|hop| &hop.host);
    first.unwrap_or(&address.host)
}

#[tauri::command]
fn save_host(app: State<'_, App>, host: Host) -> Result<Host, String> {
    app.store.save_host(host).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_host(app: State<'_, App>, id: i64) -> Result<(), String> {
    app.store.delete_host(id).map_err(|e| e.to_string())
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
    let known_hosts = Arc::new(known_hosts);
    let store = Arc::new(Store::open(&folder.join("hosts.db"))?);
    let vpns = Arc::new(Vpns::new(
        store.clone(),
        known_hosts.clone(),
        Arc::new(app.handle().clone()),
    ));
    app.manage(App {
        store,
        shells: Shells::new(known_hosts, Arc::new(Ways(vpns.clone()))),
        vpns,
        updates: Updates::default(),
    });

    // A window that turns dark after it has opened would flash.
    settings::show_theme(app.handle(), app.state::<App>().store.settings()?.theme);
    #[cfg(target_os = "macos")]
    menu::show(app)?;
    // The page asks for its hosts at once, so the window comes last.
    for window in &app.config().app.windows {
        WebviewWindowBuilder::from_config(app, window)?.build()?;
    }
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(set_up)
        .on_page_load(|webview, page| {
            // A page that loads again has forgotten its terminals.
            if webview.label() == MAIN && page.event() == PageLoadEvent::Started {
                webview.state::<App>().shells.close_all();
            }
        })
        .invoke_handler(tauri::generate_handler![
            preview_address,
            list_hosts,
            hosts_behind_vpns,
            save_host,
            delete_host,
            settings::settings,
            settings::save_settings,
            settings::about,
            settings::open_website,
            updates::look_for_update,
            updates::install_update,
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
            vpns::list_vpns,
            vpns::save_vpn,
            vpns::delete_vpn,
            vpns::watch_vpns,
            vpns::connect_vpn,
            vpns::disconnect_vpn,
            vpns::answer_vpn,
        ])
        .build(tauri::generate_context!())
        .expect("HarborTerm could not start")
        .run(|app, event| match event {
            // The window of a sign-in must not keep the app alive.
            RunEvent::WindowEvent { label, event, .. }
                if label == MAIN && matches!(event, WindowEvent::Destroyed) =>
            {
                app.exit(0);
            }
            // The window is already gone, so nobody notices the wait.
            RunEvent::Exit => {
                tauri::async_runtime::block_on(app.state::<App>().close());
            }
            _ => {}
        });
}
