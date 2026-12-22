use harborterm_core::address::check_name;
use harborterm_core::{Protocol, VpnScope};
use rusqlite::{OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::{Error, Store};

/// A VPN as the person fills it in, and what the app has learned about it.
/// Empty text means "not set".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VpnProfile {
    /// Missing until it is saved.
    pub id: Option<i64>,
    pub name: String,
    /// A name, or an `https://` address.
    pub gateway: String,
    pub protocol: Protocol,
    pub user: String,
    pub group: String,
    /// The computer does not trust the gateway, but the person has accepted the
    /// certificate with this fingerprint.
    pub certificate: String,
    /// Networks and names that the person has added.
    pub added: Vec<String>,
    /// What the gateway said at the last sign-in.
    pub learned: VpnScope,

    /// Connect again after a drop, sleep or another network.
    pub reconnect: bool,
    /// Send something now and then, so that an idle session stays open.
    pub stay_active: bool,
    /// Say it before the time limit of the gateway.
    pub warn: bool,
    pub at_start: bool,

    /// Lets other programs on this computer use the VPN, on 127.0.0.1.
    pub socks: bool,
    pub socks_port: u16,
    pub forwards: Vec<Forward>,
}

/// A port on this computer that leads to a host behind the VPN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    pub port: u16,
    pub host: String,
    pub host_port: u16,
}

impl Default for VpnProfile {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            gateway: String::new(),
            protocol: Protocol::default(),
            user: String::new(),
            group: String::new(),
            certificate: String::new(),
            added: Vec::new(),
            learned: VpnScope::default(),
            reconnect: true,
            stay_active: true,
            warn: true,
            at_start: false,
            socks: false,
            socks_port: 1080,
            forwards: Vec::new(),
        }
    }
}

impl VpnProfile {
    /// Everything that is behind this VPN, as far as we know.
    pub fn scope(&self) -> VpnScope {
        let mut scope = self.learned.clone();
        for entry in &self.added {
            // Mistakes do not get into the list.
            let _ = scope.add(entry);
        }
        scope
    }

    fn tidy(mut self) -> Result<Self, Error> {
        let gateway = self.gateway.trim();
        let host = match gateway.split_once("://") {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
            Some(_) => return Err(Error::Gateway),
            None => gateway,
        };
        let host = host.split(['/', ':']).next().unwrap_or_default();
        if !gateway.contains('[') {
            check_name(host)?;
        }
        if gateway.contains(char::is_whitespace) {
            return Err(Error::Gateway);
        }
        self.name = match self.name.trim() {
            "" => host.to_owned(),
            name => name.to_owned(),
        };
        self.gateway = gateway.to_owned();
        self.user = self.user.trim().to_owned();
        self.group = self.group.trim().to_owned();
        let mut scope = VpnScope::default();
        for entry in &mut self.added {
            scope.add(entry)?;
            *entry = entry.trim().to_owned();
        }

        let mut ports = Vec::new();
        for forward in &mut self.forwards {
            forward.host = forward.host.trim().to_owned();
            check_name(&forward.host)?;
            ports.push(forward.port);
            if forward.host_port == 0 {
                return Err(Error::Port(0));
            }
        }
        if self.socks {
            ports.push(self.socks_port);
        }
        ports.sort_unstable();
        if ports.first() == Some(&0) {
            return Err(Error::Port(0));
        }
        if let Some(twice) = ports.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(Error::Port(twice[0]));
        }
        Ok(self)
    }
}

impl Store {
    pub fn vpns(&self) -> Result<Vec<VpnProfile>, Error> {
        let database = self.database();
        let mut query = database.prepare("SELECT * FROM vpn ORDER BY id")?;
        let vpns = query.query_map([], read)?.collect::<Result<_, _>>()?;
        Ok(vpns)
    }

    pub fn vpn(&self, id: i64) -> Result<VpnProfile, Error> {
        let database = self.database();
        let found = database.query_row("SELECT * FROM vpn WHERE id = ?", [id], read);
        found.optional()?.ok_or(Error::VpnGone)
    }

    /// Adds it, or changes the one with the same number.
    pub fn save_vpn(&self, profile: VpnProfile) -> Result<VpnProfile, Error> {
        let mut profile = profile.tidy()?;
        let text = serde_json::to_string(&profile).map_err(|_| Error::VpnGone)?;
        let database = self.database();
        match profile.id {
            None => {
                database.execute("INSERT INTO vpn (profile) VALUES (?)", [text])?;
                profile.id = Some(database.last_insert_rowid());
            }
            Some(id) => {
                let change = "UPDATE vpn SET profile = ? WHERE id = ?";
                if database.execute(change, (text, id))? == 0 {
                    return Err(Error::VpnGone);
                }
            }
        }
        Ok(profile)
    }

    /// Changes it without a look at what the page has.
    pub fn change_vpn(
        &self,
        id: i64,
        change: impl FnOnce(&mut VpnProfile),
    ) -> Result<VpnProfile, Error> {
        let mut profile = self.vpn(id)?;
        change(&mut profile);
        self.save_vpn(profile)
    }

    /// Hosts with a fixed way through it pick their way by themselves again.
    pub fn delete_vpn(&self, id: i64) -> Result<(), Error> {
        let mut database = self.database();
        let change = database.transaction()?;
        change.execute("UPDATE host SET way = NULL WHERE way = ?", [id])?;
        change.execute("DELETE FROM vpn WHERE id = ?", [id])?;
        change.commit()?;
        Ok(())
    }
}

fn read(row: &Row<'_>) -> rusqlite::Result<VpnProfile> {
    let text: String = row.get("profile")?;
    let profile: VpnProfile = serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, error.into())
    })?;
    Ok(VpnProfile {
        id: row.get("id")?,
        ..profile
    })
}

#[cfg(test)]
mod tests {
    use harborterm_core::Way;

    use super::*;
    use crate::Host;

    fn office() -> VpnProfile {
        VpnProfile {
            name: " Office ".into(),
            gateway: "vpn.example.com ".into(),
            added: vec!["172.16.8.0/24".into(), " *.corp.example".into()],
            ..VpnProfile::default()
        }
    }

    #[test]
    fn vpns_stay_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("hosts.db");
        let store = Store::open(&file).unwrap();
        let mut office = store.save_vpn(office()).unwrap();
        assert_eq!(office.name, "Office");
        assert_eq!(office.gateway, "vpn.example.com");
        let lab = VpnProfile {
            gateway: "https://lab.example.com:8443/staff".into(),
            protocol: Protocol::Fortinet,
            ..VpnProfile::default()
        };
        let lab = store.save_vpn(lab).unwrap();
        assert_eq!(lab.name, "lab.example.com");

        office.learned.add("10.20.0.0/16").unwrap();
        store.save_vpn(office.clone()).unwrap();
        drop(store);
        let store = Store::open(&file).unwrap();
        assert_eq!(store.vpns().unwrap(), [office.clone(), lab.clone()]);
        let scope = store.vpn(office.id.unwrap()).unwrap().scope();
        assert_eq!(scope.networks.len(), 2);
        assert_eq!(scope.domains, ["corp.example"]);

        store.delete_vpn(lab.id.unwrap()).unwrap();
        assert!(matches!(store.save_vpn(lab), Err(Error::VpnGone)));
    }

    #[test]
    fn hosts_let_go_of_a_deleted_vpn() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("hosts.db")).unwrap();
        let id = store.save_vpn(office()).unwrap().id.unwrap();
        for way in [Way::Direct, Way::Vpn(id), Way::Automatic] {
            let host = Host {
                address: "db1".into(),
                way,
                ..Host::default()
            };
            assert_eq!(store.save_host(host).unwrap().way, way);
        }
        store.delete_vpn(id).unwrap();
        let ways: Vec<_> = store.hosts().unwrap().iter().map(|host| host.way).collect();
        assert_eq!(ways, [Way::Direct, Way::Automatic, Way::Automatic]);
    }

    #[test]
    fn mistakes_are_not_saved() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("hosts.db")).unwrap();
        let forward = |port, host: &str, host_port| Forward {
            port,
            host: host.into(),
            host_port,
        };
        let wrong: [fn(&mut VpnProfile); 5] = [
            |vpn| vpn.gateway.clear(),
            |vpn| vpn.gateway = "http://vpn.example.com".into(),
            |vpn| vpn.gateway = "vpn.example.com/my group".into(),
            |vpn| vpn.added.push("not a name".into()),
            |vpn| (vpn.socks, vpn.socks_port) = (true, 0),
        ];
        for change in wrong {
            let mut vpn = office();
            change(&mut vpn);
            assert!(store.save_vpn(vpn.clone()).is_err(), "{vpn:?}");
        }
        for forwards in [
            vec![forward(0, "db1", 5432)],
            vec![forward(15432, "db1", 0)],
            vec![forward(15432, "", 5432)],
            vec![forward(15432, "db1", 5432), forward(15432, "db2", 5432)],
        ] {
            let vpn = VpnProfile {
                forwards,
                ..office()
            };
            assert!(store.save_vpn(vpn.clone()).is_err(), "{vpn:?}");
        }
        assert!(store.vpns().unwrap().is_empty());
    }
}
