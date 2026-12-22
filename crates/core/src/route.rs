//! Decides from the address alone whether a host is behind a VPN.
//!
//! The list of networks and names belongs to the VPN profile, never to a host.
//! This is only the first question in the plan ("Is the address behind a VPN?").
//! Trying the direct way first while the VPN is off comes with the dialer.

use std::net::IpAddr;

use ipnet::IpNet;
use serde::Serialize;

/// What one VPN profile says is behind it.
#[derive(Debug, Clone, Default)]
pub struct VpnScope {
    pub name: String,
    pub networks: Vec<IpNet>,
    /// `corp.example` covers itself and every name under it.
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Route {
    Direct,
    Vpn { name: String, reason: RouteReason },
}

/// The part of the profile that matched, so the screen can say why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum RouteReason {
    Network(String),
    Domain(String),
}

/// The most exact match wins. Between equal matches, the first profile wins.
pub fn pick_route(host: &str, vpns: &[VpnScope]) -> Route {
    let found = match host.parse::<IpAddr>() {
        Ok(ip) => match_network(ip.to_canonical(), vpns),
        Err(_) => match_domain(host, vpns),
    };
    match found {
        Some((vpn, reason)) => Route::Vpn {
            name: vpn.name.clone(),
            reason,
        },
        None => Route::Direct,
    }
}

fn match_network(ip: IpAddr, vpns: &[VpnScope]) -> Option<(&VpnScope, RouteReason)> {
    let mut best: Option<(&VpnScope, &IpNet)> = None;
    for vpn in vpns {
        for net in vpn.networks.iter().filter(|net| net.contains(&ip)) {
            if best.is_none_or(|(_, b)| net.prefix_len() > b.prefix_len()) {
                best = Some((vpn, net));
            }
        }
    }
    best.map(|(vpn, net)| (vpn, RouteReason::Network(net.to_string())))
}

fn match_domain<'a>(host: &str, vpns: &'a [VpnScope]) -> Option<(&'a VpnScope, RouteReason)> {
    let host = clean_name(host);
    let mut best: Option<(&VpnScope, String)> = None;
    for vpn in vpns {
        for domain in vpn.domains.iter().map(|d| clean_name(d)) {
            let covers = !domain.is_empty()
                && host
                    .strip_suffix(domain.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
            if covers && best.as_ref().is_none_or(|(_, b)| domain.len() > b.len()) {
                best = Some((vpn, domain));
            }
        }
    }
    best.map(|(vpn, domain)| (vpn, RouteReason::Domain(domain)))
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

    fn vpn(name: &str, networks: &[&str], domains: &[&str]) -> VpnScope {
        VpnScope {
            name: name.into(),
            networks: networks.iter().map(|n| n.parse().unwrap()).collect(),
            domains: domains.iter().map(|d| (*d).into()).collect(),
        }
    }

    fn through(route: Route) -> (String, RouteReason) {
        match route {
            Route::Vpn { name, reason } => (name, reason),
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
        let vpns = [vpn("Office", &["10.20.0.0/16"], &[])];
        let (name, reason) = through(pick_route("10.20.4.11", &vpns));
        assert_eq!(name, "Office");
        assert_eq!(reason, RouteReason::Network("10.20.0.0/16".into()));
        assert_eq!(pick_route("10.21.4.11", &vpns), Route::Direct);
        // The same IPv4 address, written the IPv6 way.
        through(pick_route("::ffff:10.20.4.11", &vpns));
    }

    #[test]
    fn the_smaller_network_wins() {
        let vpns = [
            vpn("Office", &["10.0.0.0/8"], &[]),
            vpn("Lab", &["10.30.0.0/16"], &[]),
        ];
        assert_eq!(through(pick_route("10.30.2.8", &vpns)).0, "Lab");
        assert_eq!(through(pick_route("10.31.2.8", &vpns)).0, "Office");
    }

    #[test]
    fn names() {
        let vpns = [vpn("Office", &[], &["*.Corp.example."])];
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
        let vpns = [vpn("Office", &[], &["", ".", "*."])];
        assert_eq!(pick_route("web-01", &vpns), Route::Direct);
    }
}
