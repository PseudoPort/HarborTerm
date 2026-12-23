//! The menu at the top of a Mac.
//!
//! In the ready-made one, Cmd+W closes the window with every terminal in it.
//! The page knows these keys as well and mostly gets them first. An entry only
//! runs when somebody clicks it, or when the page did not see the key.

use tauri::menu::{
    HELP_SUBMENU_ID, Menu, MenuEvent, MenuItem, PredefinedMenuItem as Ready, Submenu,
    WINDOW_SUBMENU_ID,
};
use tauri::{AppHandle, Emitter, Manager};

use crate::{MAIN, settings};

const ABOUT: &str = "about";
const SETTINGS: &str = "settings";
const CLOSE: &str = "closePane";
const CLOSE_WINDOW: &str = "closeWindow";
const WEBSITE: &str = "website";

pub fn show(app: &tauri::App) -> tauri::Result<()> {
    let app = app.handle();
    // The other names are actions of the page, in `shortcuts.ts`.
    let entry =
        |action: &str, text: &str, key: &str| MenuItem::with_id(app, action, text, true, Some(key));
    let line = || Ready::separator(app);

    let name = &app.package_info().name;
    let program = Submenu::with_items(
        app,
        name,
        true,
        &[
            &MenuItem::with_id(app, ABOUT, format!("About {name}"), true, None::<&str>)?,
            &line()?,
            &entry(SETTINGS, "Settings…", "Cmd+,")?,
            &line()?,
            &Ready::services(app, None)?,
            &line()?,
            &Ready::hide(app, None)?,
            &Ready::hide_others(app, None)?,
            &Ready::show_all(app, None)?,
            &line()?,
            &Ready::quit(app, None)?,
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &entry("newTab", "New Tab", "Cmd+T")?,
            &entry("newLocal", "New Local Terminal", "Cmd+N")?,
            &entry("findHost", "Find a Host", "Cmd+K")?,
            &line()?,
            &entry(CLOSE, "Close", "Cmd+W")?,
            &entry(CLOSE_WINDOW, "Close Window", "Cmd+Shift+W")?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &Ready::undo(app, None)?,
            &Ready::redo(app, None)?,
            &line()?,
            &Ready::cut(app, None)?,
            &Ready::copy(app, None)?,
            &Ready::paste(app, None)?,
            &Ready::select_all(app, None)?,
            &line()?,
            &entry("search", "Find in the Terminal", "Cmd+F")?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &entry("splitRight", "Split Right", "Cmd+D")?,
            &entry("splitDown", "Split Down", "Cmd+Shift+D")?,
            &line()?,
            &entry("biggerText", "Larger Text", "Cmd+=")?,
            &entry("smallerText", "Smaller Text", "Cmd+-")?,
            &entry("normalText", "Normal Text", "Cmd+0")?,
            &line()?,
            &Ready::fullscreen(app, None)?,
        ],
    )?;
    let window = Submenu::with_id_and_items(
        app,
        WINDOW_SUBMENU_ID,
        "Window",
        true,
        &[
            &Ready::minimize(app, None)?,
            &Ready::maximize(app, None)?,
            &line()?,
            &entry("nextTab", "Next Tab", "Ctrl+Tab")?,
            &entry("previousTab", "Previous Tab", "Ctrl+Shift+Tab")?,
        ],
    )?;
    let website = format!("{name} on GitHub");
    let help = Submenu::with_id_and_items(
        app,
        HELP_SUBMENU_ID,
        "Help",
        true,
        &[&MenuItem::with_id(
            app,
            WEBSITE,
            website,
            true,
            None::<&str>,
        )?],
    )?;

    let menu = Menu::with_items(app, &[&program, &file, &edit, &view, &window, &help])?;
    app.set_menu(menu)?;
    app.on_menu_event(run);
    Ok(())
}

fn run(app: &AppHandle, event: MenuEvent) {
    let action = event.id().as_ref();
    if action == WEBSITE {
        drop(tauri::async_runtime::spawn(settings::open_website(
            app.clone(),
        )));
        return;
    }
    // It only fails when the window is already gone.
    drop(send(app, action));
}

fn send(app: &AppHandle, action: &str) -> tauri::Result<()> {
    let windows = app.webview_windows();
    let Some(main) = windows.get(MAIN) else {
        return Ok(());
    };
    // The sign-in of a VPN has a window of its own, with nothing but a page in it.
    let sign_in = windows
        .values()
        .find(|window| window.label() != MAIN && window.is_focused().unwrap_or(false));
    match (action, sign_in) {
        (CLOSE | CLOSE_WINDOW, Some(window)) => window.close(),
        // Nobody sees what it would close.
        (CLOSE | CLOSE_WINDOW, None) if main.is_minimized()? => Ok(()),
        (CLOSE_WINDOW, None) => main.close(),
        (action, sign_in) => {
            main.unminimize()?;
            if sign_in.is_some() {
                main.set_focus()?;
            }
            // The settings say more than the small window of the system would.
            let action = if action == ABOUT { SETTINGS } else { action };
            app.emit_to(MAIN, "menu", action)
        }
    }
}
