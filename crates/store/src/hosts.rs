use harborterm_core::address::{Hop, parse_jump_hosts};
use harborterm_core::{HostAddress, Way};
use rusqlite::{Row, named_params};
use serde::{Deserialize, Serialize};

use crate::{Error, Store};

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
    #[serde(default)]
    pub way: Way,
}

/// In the place of a VPN's number, which starts at 1.
const DIRECT: i64 = 0;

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
            way: self.way,
            address: Hop {
                user: target.user,
                host: target.host,
                port: target.port,
            }
            .to_string(),
        })
    }
}

impl Store {
    /// All of them, with the ones without a group first.
    pub fn hosts(&self) -> Result<Vec<Host>, Error> {
        let database = self.database();
        let mut query = database.prepare(
            "SELECT * FROM host ORDER BY folder COLLATE NOCASE, name COLLATE NOCASE, id",
        )?;
        let hosts = query.query_map([], read)?.collect::<Result<_, _>>()?;
        Ok(hosts)
    }

    /// Adds it, or changes the one with the same number.
    pub fn save_host(&self, host: Host) -> Result<Host, Error> {
        let mut host = host.tidy()?;
        let database = self.database();
        let mut statement = database.prepare(match host.id {
            None => {
                "INSERT INTO host VALUES (:id, :name, :folder, :address, :key_file,
                    :jump_hosts, :command, :keep_alive, :way)"
            }
            Some(_) => {
                "UPDATE host SET name = :name, folder = :folder, address = :address,
                    key_file = :key_file, jump_hosts = :jump_hosts, command = :command,
                    keep_alive = :keep_alive, way = :way WHERE id = :id"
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
            ":way": match host.way {
                Way::Automatic => None,
                Way::Direct => Some(DIRECT),
                Way::Vpn(id) => Some(id),
            },
        })?;
        if changed == 0 {
            return Err(Error::Gone);
        }
        host.id.get_or_insert(database.last_insert_rowid());
        Ok(host)
    }

    pub fn delete_host(&self, id: i64) -> Result<(), Error> {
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
        way: match row.get("way")? {
            None => Way::Automatic,
            Some(DIRECT) => Way::Direct,
            Some(id) => Way::Vpn(id),
        },
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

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
        let store = Store::open(&file).unwrap();
        let web = store.save_host(host("web", "", "deploy@web-01")).unwrap();
        let app = store.save_host(host("app", "Office", "app-02")).unwrap();
        let nas = store.save_host(host("NAS", "", "nas.example.net")).unwrap();
        drop(store);

        let store = Store::open(&file).unwrap();
        assert_eq!(
            store.hosts().unwrap(),
            [nas.clone(), web.clone(), app.clone()]
        );

        let changed = Host {
            name: "web server".into(),
            ..web.clone()
        };
        assert_eq!(store.save_host(changed.clone()).unwrap(), changed);

        store.delete_host(app.id.unwrap()).unwrap();
        assert!(matches!(store.save_host(app), Err(Error::Gone)));
        assert_eq!(store.hosts().unwrap(), [nas, changed]);
    }

    #[test]
    fn a_pasted_command_fills_the_fields() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("hosts.db")).unwrap();
        let command = "ssh -p 2222 -i ~/.ssh/id_work -J jump@bastion,gate deploy@Web-01";
        let saved = store.save_host(host(" ", "", command)).unwrap();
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
        let store = Store::open(&folder.path().join("hosts.db")).unwrap();
        assert!(store.save_host(host("web", "", "web 01")).is_err());
        let jump = Host {
            jump_hosts: "a,,b".into(),
            ..host("web", "", "web-01")
        };
        assert!(store.save_host(jump).is_err());
        assert!(store.hosts().unwrap().is_empty());
    }

    #[test]
    fn a_list_from_a_newer_app_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("hosts.db");
        let database = Connection::open(&file).unwrap();
        database.pragma_update(None, "user_version", 99).unwrap();
        drop(database);
        assert!(matches!(Store::open(&file), Err(Error::TooNew)));
    }
}
