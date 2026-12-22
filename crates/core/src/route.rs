//! Decides from the address alone whether a host is behind a VPN.
//!
//! The list of networks and names belongs to the VPN profile, never to a host.
//! This is only the first question in the plan ("Is the address behind a VPN?").
//! Trying the direct way first while the VPN is off is the job of the dialer.

use std::net::{IpAddr, Ipv4Addr};

use ipnet::IpNet;
use serde::{Deserialize, Serialize};

use crate::AddressError;
use crate::address::check_name;

/// What one VPN profile says is behind it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VpnScope {
    pub networks: Vec<IpNet>,
    /// Parts of `networks` that are not behind it.
    pub excluded: Vec<IpNet>,
    /// `corp.example` covers itself and every name under it.
    pub domains: Vec<String>,
}

impl VpnScope {
    /// Adds what a person typed: a network, an address or a name.
    pub fn add(&mut self, entry: &str) -> Result<(), AddressError> {
        let entry = entry.trim();
        if let Some(network) = parse_network(entry) {
            self.networks.push(network);
            return Ok(());
        }
        let name = clean_name(entry);
        check_name(&name)?;
        self.domains.push(name);
        Ok(())
    }
}

/// Reads `10.0.0.0/8`, `10.0.0.0/255.0.0.0` or one address.
pub fn parse_network(text: &str) -> Option<IpNet> {
    let text = text.trim();
    let network = match text.split_once('/') {
        None => text.parse::<IpAddr>().ok()?.into(),
        Some((address, mask)) => match mask.parse::<Ipv4Addr>() {
            Ok(mask) => IpNet::with_netmask(address.parse().ok()?, mask.into()).ok()?,
            Err(_) => text.parse::<IpNet>().ok()?,
        },
    };
    Some(network.trunc())
}

/// The number of a VPN profile, and what is behind it.
pub type Vpns = [(i64, VpnScope)];

/// Which way a host is reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "vpn", rename_all = "camelCase")]
pub enum Way {
    /// The address decides.
    #[default]
    Automatic,
    Direct,
    Vpn(i64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Route {
    Direct,
    Vpn { id: i64, reason: RouteReason },
}

/// The part of the profile that matched, so the screen can say why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum RouteReason {
    Network(String),
    Domain(String),
}

/// The most exact match wins. Between equal matches, the first profile wins.
pub fn pick_route(host: &str, vpns: &Vpns) -> Route {
    let found = match host.parse::<IpAddr>() {
        Ok(ip) => match_network(ip.to_canonical(), vpns),
        Err(_) => match_domain(host, vpns),
    };
    match found {
        Some((id, reason)) => Route::Vpn { id, reason },
        None => Route::Direct,
    }
}

fn match_network(ip: IpAddr, vpns: &Vpns) -> Option<(i64, RouteReason)> {
    let closest = |networks: &[IpNet]| {
        let networks = networks.iter().filter(|network| network.contains(&ip));
        networks.max_by_key(|network| network.prefix_len()).copied()
    };
    let mut best: Option<(i64, IpNet)> = None;
    for (id, vpn) in vpns {
        let Some(network) = closest(&vpn.networks) else {
            continue;
        };
        let size = network.prefix_len();
        let is_excluded = closest(&vpn.excluded).is_some_and(|not| not.prefix_len() >= size);
        if !is_excluded && best.is_none_or(|(_, best)| size > best.prefix_len()) {
            best = Some((*id, network));
        }
    }
    best.map(|(id, network)| (id, RouteReason::Network(network.to_string())))
}

fn match_domain(host: &str, vpns: &Vpns) -> Option<(i64, RouteReason)> {
    let host = clean_name(host);
    let mut best: Option<(i64, String)> = None;
    for (id, vpn) in vpns {
        for domain in vpn.domains.iter().map(|d| clean_name(d)) {
            let covers = !domain.is_empty()
                && host
                    .strip_suffix(domain.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
            if covers && best.as_ref().is_none_or(|(_, b)| domain.len() > b.len()) {
                best = Some((*id, domain));
            }
        }
    }
    best.map(|(id, domain)| (id, RouteReason::Domain(domain)))
}

/// Gateways send names as `corp.example`, `.corp.example` or `*.corp.example`.
fn clean_name(name: &str) -> String {
    name.trim()
        .trim_start_matches("*.")
        .trim_matches('.')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFFICE: i64 = 1;
    const LAB: i64 = 2;

    fn net(text: &str) -> IpNet {
        text.parse().unwrap()
    }

    fn vpn(id: i64, networks: &[&str], domains: &[&str]) -> (i64, VpnScope) {
        let scope = VpnScope {
            networks: networks.iter().map(|n| n.parse().unwrap()).collect(),
            domains: domains.iter().map(|d| (*d).into()).collect(),
            ..VpnScope::default()
        };
        (id, scope)
    }

    fn through(route: Route) -> (i64, RouteReason) {
        match route {
            Route::Vpn { id, reason } => (id, reason),
            Route::Direct => panic!("went direct"),
        }
    }

    #[test]
    fn no_vpn_means_direct() {
        assert_eq!(pick_route("web-01", &[]), Route::Direct);
        assert_eq!(pick_route("10.20.4.11", &[]), Route::Direct);
    }

    #[test]
    fn networks() {
        let vpns = [vpn(OFFICE, &["10.20.0.0/16"], &[])];
        let (id, reason) = through(pick_route("10.20.4.11", &vpns));
        assert_eq!(id, OFFICE);
        assert_eq!(reason, RouteReason::Network("10.20.0.0/16".into()));
        assert_eq!(pick_route("10.21.4.11", &vpns), Route::Direct);
        // The same IPv4 address, written the IPv6 way.
        through(pick_route("::ffff:10.20.4.11", &vpns));
    }

    #[test]
    fn the_smaller_network_wins() {
        let vpns = [
            vpn(OFFICE, &["10.0.0.0/8"], &[]),
            vpn(LAB, &["10.30.0.0/16"], &[]),
        ];
        assert_eq!(through(pick_route("10.30.2.8", &vpns)).0, LAB);
        assert_eq!(through(pick_route("10.31.2.8", &vpns)).0, OFFICE);
    }

    #[test]
    fn excluded_networks_go_directly() {
        let mut office = vpn(OFFICE, &["0.0.0.0/0", "10.5.7.0/24"], &[]);
        office.1.excluded = vec!["10.5.0.0/16".parse().unwrap()];
        let vpns = [office];
        through(pick_route("198.51.100.7", &vpns));
        assert_eq!(pick_route("10.5.1.1", &vpns), Route::Direct);
        // The person or the gateway names a part of it after all.
        through(pick_route("10.5.7.1", &vpns));
    }

    #[test]
    fn names() {
        let vpns = [vpn(OFFICE, &[], &["*.Corp.example."])];
        for host in [
            "corp.example",
            "report-01.corp.example",
            "A.B.corp.example.",
        ] {
            let (_, reason) = through(pick_route(host, &vpns));
            assert_eq!(reason, RouteReason::Domain("corp.example".into()));
        }
        // Only whole parts of a name count.
        assert_eq!(pick_route("notcorp.example", &vpns), Route::Direct);
        assert_eq!(pick_route("corp.example.net", &vpns), Route::Direct);
    }

    #[test]
    fn an_empty_name_does_not_catch_everything() {
        let vpns = [vpn(OFFICE, &[], &["", ".", "*."])];
        assert_eq!(pick_route("web-01", &vpns), Route::Direct);
    }

    #[test]
    fn reads_every_way_to_write_a_network() {
        for (text, expected) in [
            ("192.0.2.0/255.255.255.0", Some(net("192.0.2.0/24"))),
            ("192.0.2.0/24", Some(net("192.0.2.0/24"))),
            ("192.0.2.77/255.255.255.0", Some(net("192.0.2.0/24"))),
            ("192.0.2.10", Some(net("192.0.2.10/32"))),
            ("0.0.0.0/0.0.0.0", Some(net("0.0.0.0/0"))),
            ("2001:db8::/32", Some(net("2001:db8::/32"))),
            // A mask with a hole in it means nothing.
            ("192.0.2.0/255.0.255.0", None),
            ("corp.example", None),
            ("", None),
        ] {
            assert_eq!(parse_network(text), expected, "{text}");
        }
    }

    #[test]
    fn a_person_can_add_networks_and_names() {
        let mut scope = VpnScope::default();
        for entry in ["10.20.4.11/16", "10.9.8.7", " *.Corp.example ", "fd00::/8"] {
            scope.add(entry).unwrap();
        }
        let networks: Vec<_> = scope.networks.iter().map(ToString::to_string).collect();
        assert_eq!(networks, ["10.20.0.0/16", "10.9.8.7/32", "fd00::/8"]);
        assert_eq!(scope.domains, ["corp.example"]);
        for wrong in ["", "*.", "10.20.0.0/40", "two words", "a/b"] {
            assert!(scope.add(wrong).is_err(), "{wrong}");
        }
    }
}
