use serde::{Deserialize, Serialize};

/// The kinds of VPN gateway that OpenConnect can talk to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Protocol {
    #[default]
    AnyConnect,
    GlobalProtect,
    Fortinet,
    Pulse,
    Juniper,
    F5,
    Array,
}
