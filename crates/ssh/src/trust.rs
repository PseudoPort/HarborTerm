//! Which key belongs to which host.

use std::fs;
use std::io;
use std::path::PathBuf;

use russh::keys::known_hosts::known_host_keys_path;
use russh::keys::{Algorithm, PublicKey};

use crate::Error;

/// Our own list, and the one of the `ssh` command. We only write to our own.
/// When both know a host, ours counts.
#[derive(Debug)]
pub struct KnownHosts {
    own: PathBuf,
    shared: Option<PathBuf>,
}

impl KnownHosts {
    pub fn new(own: impl Into<PathBuf>, shared: Option<PathBuf>) -> Self {
        Self {
            own: own.into(),
            shared,
        }
    }

    pub(crate) fn keys(&self, host: &str, port: u16) -> Result<Vec<PublicKey>, Error> {
        let own = known_host_keys_path(host, port, &self.own)
            .map_err(|error| Error::KnownHosts(io::Error::other(error)))?;
        let keys = match &self.shared {
            Some(shared) if own.is_empty() => {
                // Something in this file that we cannot read must not lock the
                // person out. We then ask, as for a new host.
                known_host_keys_path(host, port, shared).unwrap_or_default()
            }
            _ => own,
        };
        Ok(keys.into_iter().map(|(_, key)| key).collect())
    }

    /// Replaces every older key of this host.
    pub(crate) fn save(&self, host: &str, port: u16, key: &PublicKey) -> Result<(), Error> {
        let name = match port {
            22 => host.to_owned(),
            _ => format!("[{host}]:{port}"),
        };
        self.replace(&name, key).map_err(Error::KnownHosts)
    }

    fn replace(&self, name: &str, key: &PublicKey) -> io::Result<()> {
        let old = match fs::read_to_string(&self.own) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            old => old?,
        };
        let mut text: String = old
            .lines()
            .filter(|line| !line.is_empty() && line.split(' ').next() != Some(name))
            .flat_map(|line| [line, "\n"])
            .collect();
        let key = key.to_openssh().map_err(io::Error::other)?;
        text.push_str(&format!("{name} {key}\n"));

        if let Some(folder) = self.own.parent() {
            fs::create_dir_all(folder)?;
        }
        // A full disk must not leave half a list behind.
        let new = self.own.with_extension("new");
        fs::write(&new, text)?;
        fs::rename(&new, &self.own)
    }
}

/// Puts the kinds of key that we know for a host first. A host with two keys
/// then shows the one that we can compare.
pub(crate) fn known_first(all: &[Algorithm], known: &[PublicKey]) -> Vec<Algorithm> {
    let is_known = |algorithm: &&Algorithm| {
        known.iter().any(|key| match (key.algorithm(), algorithm) {
            (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
            (known, algorithm) => known == **algorithm,
        })
    };
    let (mut first, rest): (Vec<_>, Vec<_>) = all.iter().partition(is_known);
    first.extend(rest);
    first.into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use russh::keys::PrivateKey;

    use super::*;

    fn key() -> PublicKey {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        key.public_key().clone()
    }

    #[test]
    fn a_saved_key_is_found_again_and_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let hosts = KnownHosts::new(folder.path().join("a/known_hosts"), None);
        let (one, two, other) = (key(), key(), key());
        assert!(hosts.keys("web", 22).unwrap().is_empty());

        hosts.save("web", 22, &one).unwrap();
        hosts.save("web", 2222, &other).unwrap();
        assert_eq!(hosts.keys("web", 22).unwrap(), [one]);
        hosts.save("web", 22, &two).unwrap();
        assert_eq!(hosts.keys("web", 22).unwrap(), [two]);
        assert_eq!(hosts.keys("web", 2222).unwrap(), [other]);
    }

    #[test]
    fn our_own_list_counts_before_the_shared_one() {
        let folder = tempfile::tempdir().unwrap();
        let shared = folder.path().join("shared");
        let (old, new) = (key(), key());
        KnownHosts::new(&shared, None)
            .save("web", 22, &old)
            .unwrap();
        let before = fs::read_to_string(&shared).unwrap();

        let hosts = KnownHosts::new(folder.path().join("own"), Some(shared.clone()));
        assert_eq!(hosts.keys("web", 22).unwrap(), [old]);
        hosts.save("web", 22, &new).unwrap();
        assert_eq!(hosts.keys("web", 22).unwrap(), [new]);
        assert_eq!(fs::read_to_string(&shared).unwrap(), before);
    }

    #[test]
    fn a_strange_line_in_the_shared_list_locks_nobody_out() {
        let folder = tempfile::tempdir().unwrap();
        let shared = folder.path().join("shared");
        fs::write(&shared, "web ssh-future AAAA\n").unwrap();
        let hosts = KnownHosts::new(folder.path().join("own"), Some(shared.clone()));
        assert!(hosts.keys("web", 22).unwrap().is_empty());

        // Our own list is different: nothing else writes to it.
        assert!(KnownHosts::new(shared, None).keys("web", 22).is_err());
    }

    #[test]
    fn known_kinds_of_key_come_first() {
        let rsa = |hash| Algorithm::Rsa { hash };
        let all = [Algorithm::Dsa, rsa(None), Algorithm::Ed25519];
        assert_eq!(
            known_first(&all, &[key()]),
            [Algorithm::Ed25519, Algorithm::Dsa, rsa(None)]
        );
        assert_eq!(known_first(&all, &[]), all);
    }
}
