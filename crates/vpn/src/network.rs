//! What the gateway says about the network behind it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use harborterm_core::VpnScope;
use ipnet::{IpNet, Ipv4Net, Ipv6Net};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Network {
    /// Our own addresses inside the VPN.
    pub addresses: Vec<IpAddr>,
    pub mtu: usize,
    pub dns_servers: Vec<IpAddr>,
    pub domain: Option<String>,
    /// The networks behind the VPN. Everything, when the gateway names none.
    pub networks: Vec<IpNet>,
    /// Parts of `networks` that must not go through the VPN.
    pub excluded: Vec<IpNet>,
    /// Names that only the VPN's name servers know.
    pub names: Vec<String>,
}

impl Network {
    /// What the app needs to pick the route for a host. A gateway that wants all
    /// of the traffic says nothing about where a host is, so that is left out.
    pub fn scope(&self) -> VpnScope {
        let mut domains = self.names.clone();
        for domain in self.domain.iter().flat_map(|list| list.split([' ', ','])) {
            if !domain.is_empty() && !domains.iter().any(|known| known == domain) {
                domains.push(domain.to_owned());
            }
        }
        VpnScope {
            networks: self
                .networks
                .iter()
                .filter(|net| !is_all(net))
                .copied()
                .collect(),
            excluded: self.excluded.clone(),
            domains,
        }
    }

    /// The gateway wants all of the traffic.
    pub fn is_everything(&self) -> bool {
        self.networks.iter().any(is_all)
    }

    /// A gateway that names no network wants all of the traffic.
    pub(crate) fn fill_in_defaults(&mut self) {
        if self.networks.is_empty() {
            for address in &self.addresses {
                self.networks.push(match address {
                    IpAddr::V4(_) => Ipv4Net::new_assert(Ipv4Addr::UNSPECIFIED, 0).into(),
                    IpAddr::V6(_) => Ipv6Net::new_assert(Ipv6Addr::UNSPECIFIED, 0).into(),
                });
            }
        }
        // Without this, a stack with no packet size would never send anything.
        if self.mtu < 576 {
            self.mtu = 1280;
        }
    }
}

fn is_all(network: &IpNet) -> bool {
    network.prefix_len() == 0
}

#[cfg(test)]
mod tests {
    use harborterm_core::{Route, RouteReason, pick_route};

    use super::*;

    fn net(text: &str) -> IpNet {
        text.parse().unwrap()
    }

    #[test]
    fn a_gateway_that_names_no_network_gets_all_traffic() {
        let mut network = Network {
            addresses: vec!["192.0.2.1".parse().unwrap()],
            ..Default::default()
        };
        network.fill_in_defaults();
        assert_eq!(network.networks, [net("0.0.0.0/0")]);
        assert!(network.is_everything());
        assert_eq!(network.scope().networks, []);
        assert_eq!(network.mtu, 1280);
    }

    #[test]
    fn the_app_can_pick_a_route_from_it() {
        let network = Network {
            networks: vec![net("192.0.2.0/24")],
            names: vec!["db.example".into()],
            domain: Some("corp.example".into()),
            ..Default::default()
        };
        let vpns = [(1, network.scope())];
        let route = |reason| Route::Vpn { id: 1, reason };
        assert_eq!(
            pick_route("192.0.2.10", &vpns),
            route(RouteReason::Network("192.0.2.0/24".into()))
        );
        assert_eq!(
            pick_route("one.db.example", &vpns),
            route(RouteReason::Domain("db.example".into()))
        );
        assert_eq!(
            pick_route("git.corp.example", &vpns),
            route(RouteReason::Domain("corp.example".into()))
        );
        assert_eq!(pick_route("198.51.100.1", &vpns), Route::Direct);
    }
}
