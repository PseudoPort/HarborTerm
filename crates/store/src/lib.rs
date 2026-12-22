//! Saved hosts, VPNs and settings, and passwords in the keychain of the system.

mod hosts;
pub mod keychain;
mod settings;
mod vpns;

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use harborterm_core::AddressError;
use rusqlite::Connection;

pub use hosts::Host;
pub use settings::{Settings, Theme};
pub use vpns::{Forward, VpnProfile};

/// One step per version. Add new ones at the end, and never change an old one.
const STEPS: [&str; 3] = [
    "
    CREATE TABLE host (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        folder TEXT NOT NULL,
        address TEXT NOT NULL,
        key_file TEXT NOT NULL,
        jump_hosts TEXT NOT NULL,
        command TEXT NOT NULL,
        keep_alive INTEGER NOT NULL
    ) STRICT;
",
    "
    CREATE TABLE vpn (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        profile TEXT NOT NULL
    ) STRICT;
    ALTER TABLE host ADD COLUMN way INTEGER;
",
    "
    CREATE TABLE settings (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        content TEXT NOT NULL
    ) STRICT;
",
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error("Jump host: {0}")]
    JumpHost(AddressError),
    #[error("The gateway needs a name such as vpn.example.com, or an https:// address.")]
    Gateway,
    #[error("Port {0} cannot be used here. Every port needs a number of its own.")]
    Port(u16),
    #[error("The saved hosts cannot be used: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("The saved hosts come from a newer HarborTerm. Update this one first.")]
    TooNew,
    #[error("This host is not in the list any more.")]
    Gone,
    #[error("This VPN is not in the list any more.")]
    VpnGone,
}

pub struct Store {
    database: Mutex<Connection>,
}

impl Store {
    pub fn open(file: &Path) -> Result<Self, Error> {
        let mut database = Connection::open(file)?;
        let version: u16 = database.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let steps = STEPS.get(version.into()..).ok_or(Error::TooNew)?;
        let change = database.transaction()?;
        for step in steps {
            change.execute_batch(step)?;
        }
        change.pragma_update(None, "user_version", STEPS.len() as i64)?;
        change.commit()?;
        Ok(Self {
            database: Mutex::new(database),
        })
    }

    fn database(&self) -> MutexGuard<'_, Connection> {
        // Every change is one statement or one transaction, so a panic leaves
        // nothing half done.
        self.database.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
