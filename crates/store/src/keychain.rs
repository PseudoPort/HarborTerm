//! Passwords go here and never into our own files. The calls can block while
//! the system asks the person.

use keyring::{Entry, Error};

const SERVICE: &str = "HarborTerm";

/// `None` also stands for a keychain that cannot be read. We then ask again.
pub fn read(name: &str) -> Option<String> {
    Entry::new(SERVICE, name).ok()?.get_password().ok()
}

pub fn write(name: &str, secret: &str) -> Result<(), String> {
    Entry::new(SERVICE, name)
        .and_then(|entry| entry.set_password(secret))
        .map_err(|error| error.to_string())
}

/// It is fine when there is nothing to forget.
pub fn forget(name: &str) -> Result<(), String> {
    match Entry::new(SERVICE, name).and_then(|entry| entry.delete_credential()) {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
