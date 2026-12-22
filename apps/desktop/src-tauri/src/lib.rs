use harborterm_core::{HostAddress, Route, pick_route};
use serde::Serialize;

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

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![preview_address])
        .run(tauri::generate_context!())
        .expect("HarborTerm could not start");
}
