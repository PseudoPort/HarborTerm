use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use harborterm_core::address::{Hop, parse_jump_hosts};
use harborterm_core::{AddressError, HostAddress};
use rusqlite::{Connection, Row, named_params};
use serde::{Deserialize, Serialize};

/// One step per version. Add new ones at the end, and never change an old one.
const STEPS: [&str; 1] = ["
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
"];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error("Jump host: {0}")]
    JumpHost(AddressError),
    #[error("The list of hosts cannot be used: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("The list of hosts comes from a newer HarborTerm. Update this one first.")]
    TooNew,
    #[error("This host is not in the list any more.")]
    Gone,
}

/// A host as the person fills it in. Empty text means "not set".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    /// Missing until it is saved.
    pub id: Option<i64>,
    pub name: String,
    pub group: String,
    /// `user@host:port`, or a whole `ssh` command before it is saved.
    pub address: String,
    pub key_file: String,
    /// In the form of `ssh -J`.
    pub jump_hosts: String,
    /// Runs in place of the normal shell.
    pub command: String,
    /// Seconds between two signs of life. 0 sends none.
    pub keep_alive: u32,
}

impl Host {
    /// Where it connects to. The fields count before the options of a pasted
    /// command.
    pub fn target(&self) -> Result<HostAddress, Error> {
        let mut address = HostAddress::parse(&self.address)?;
        let key_file = self.key_file.trim();
        if !key_file.is_empty() {
            address.identity_file = Some(key_file.to_owned());
        }
        let jump_hosts = parse_jump_hosts(&self.jump_hosts).map_err(Error::JumpHost)?;
        if !jump_hosts.is_empty() {
            address.jump_hosts = jump_hosts;
        }
        Ok(address)
    }

    /// Checks the fields and puts the options of a pasted command into them.
    fn tidy(self) -> Result<Self, Error> {
        let target = self.target()?;
        let name = match self.name.trim() {
            "" => target.host.clone(),
            name => name.to_owned(),
        };
        let jump_hosts: Vec<_> = target.jump_hosts.iter().map(Hop::to_string).collect();
        Ok(Self {
            id: self.id,
            name,
            group: self.group.trim().to_owned(),
            key_file: target.identity_file.unwrap_or_default(),
            jump_hosts: jump_hosts.join(", "),
            command: self.command.trim().to_owned(),
            keep_alive: self.keep_alive,
            address: Hop {
                user: target.user,
                host: target.host,
                port: target.port,
            }
            .to_string(),
        })
    }
}

pub struct Hosts {
    database: Mutex<Connection>,
}

impl Hosts {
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
        // Every change is one statement, so a panic leaves nothing half done.
        self.database.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// All of them, with the ones without a group first.
    pub fn all(&self) -> Result<Vec<Host>, Error> {
        let database = self.database();
        let mut query = database.prepare(
            "SELECT * FROM host ORDER BY folder COLLATE NOCASE, name COLLATE NOCASE, id",
        )?;
        let hosts = query.query_map([], read)?.collect::<Result<_, _>>()?;
        Ok(hosts)
    }

    /// Adds it, or changes the one with the same number.
    pub fn save(&self, host: Host) -> Result<Host, Error> {
        let mut host = host.tidy()?;
        let database = self.database();
        let mut statement = database.prepare(match host.id {
            None => {
                "INSERT INTO host VALUES (:id, :name, :folder, :address, :key_file,
                    :jump_hosts, :command, :keep_alive)"
            }
            Some(_) => {
                "UPDATE host SET name = :name, folder = :folder, address = :address,
                    key_file = :key_file, jump_hosts = :jump_hosts, command = :command,
                    keep_alive = :keep_alive WHERE id = :id"
            }
        })?;
        let changed = statement.execute(named_params! {
            ":id": host.id,
            ":name": host.name,
            ":folder": host.group,
            ":address": host.address,
            ":key_file": host.key_file,
            ":jump_hosts": host.jump_hosts,
            ":command": host.command,
            ":keep_alive": host.keep_alive,
        })?;
        if changed == 0 {
            return Err(Error::Gone);
        }
        host.id.get_or_insert(database.last_insert_rowid());
        Ok(host)
    }

    pub fn delete(&self, id: i64) -> Result<(), Error> {
        self.database()
            .execute("DELETE FROM host WHERE id = ?", [id])?;
        Ok(())
    }
}

fn read(row: &Row<'_>) -> rusqlite::Result<Host> {
    Ok(Host {
        id: row.get("id")?,
        name: row.get("name")?,
        group: row.get("folder")?,
        address: row.get("address")?,
        key_file: row.get("key_file")?,
        jump_hosts: row.get("jump_hosts")?,
        command: row.get("command")?,
        keep_alive: row.get("keep_alive")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str, group: &str, address: &str) -> Host {
        Host {
            name: name.into(),
            group: group.into(),
            address: address.into(),
            keep_alive: 30,
            ..Host::default()
        }
    }

    #[test]
    fn hosts_stay_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("hosts.db");
        let hosts = Hosts::open(&file).unwrap();
        let web = hosts.save(host("web", "", "deploy@web-01")).unwrap();
        let app = hosts.save(host("app", "Office", "app-02")).unwrap();
        let nas = hosts.save(host("NAS", "", "nas.example.net")).unwrap();
        drop(hosts);

        let hosts = Hosts::open(&file).unwrap();
        assert_eq!(
            hosts.all().unwrap(),
            [nas.clone(), web.clone(), app.clone()]
        );

        let changed = Host {
            name: "web server".into(),
            ..web.clone()
        };
        assert_eq!(hosts.save(changed.clone()).unwrap(), changed);

        hosts.delete(app.id.unwrap()).unwrap();
        assert!(matches!(hosts.save(app), Err(Error::Gone)));
        assert_eq!(hosts.all().unwrap(), [nas, changed]);
    }

    #[test]
    fn a_pasted_command_fills_the_fields() {
        let folder = tempfile::tempdir().unwrap();
        let hosts = Hosts::open(&folder.path().join("hosts.db")).unwrap();
        let command = "ssh -p 2222 -i ~/.ssh/id_work -J jump@bastion,gate deploy@Web-01";
        let saved = hosts.save(host(" ", "", command)).unwrap();
        assert_eq!(saved.name, "web-01");
        assert_eq!(saved.address, "deploy@web-01:2222");
        assert_eq!(saved.key_file, "~/.ssh/id_work");
        assert_eq!(saved.jump_hosts, "jump@bastion, gate");
        assert_eq!(
            saved.target().unwrap(),
            HostAddress::parse(command).unwrap()
        );
    }

    #[test]
    fn mistakes_are_not_saved() {
        let folder = tempfile::tempdir().unwrap();
        let hosts = Hosts::open(&folder.path().join("hosts.db")).unwrap();
        assert!(hosts.save(host("web", "", "web 01")).is_err());
        let jump = Host {
            jump_hosts: "a,,b".into(),
            ..host("web", "", "web-01")
        };
        assert!(hosts.save(jump).is_err());
        assert!(hosts.all().unwrap().is_empty());
    }

    #[test]
    fn a_list_from_a_newer_app_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("hosts.db");
        let database = Connection::open(&file).unwrap();
        database.pragma_update(None, "user_version", 99).unwrap();
        drop(database);
        assert!(matches!(Hosts::open(&file), Err(Error::TooNew)));
    }
}
