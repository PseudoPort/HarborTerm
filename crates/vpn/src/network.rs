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
    /// What the app needs to pick the route for a host.
    pub fn scope(&self, vpn: impl Into<String>) -> VpnScope {
        let mut domains = self.names.clone();
        for domain in self.domain.iter().flat_map(|list| list.split([' ', ','])) {
            if !domain.is_empty() && !domains.iter().any(|known| known == domain) {
                domains.push(domain.to_owned());
            }
        }
        VpnScope {
            name: vpn.into(),
            networks: self.networks.clone(),
            domains,
        }
    }

    /// A gateway that names no network wants all of the traffic.
    #[cfg_attr(not(windows), allow(dead_code))]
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

/// Gateways write a network as `10.0.0.0/8`, as `10.0.0.0/255.0.0.0` or as one
/// address.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn parse_network(text: &str) -> Option<IpNet> {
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

#[cfg(test)]
mod tests {
    use harborterm_core::{Route, RouteReason, pick_route};

    use super::*;

    fn net(text: &str) -> IpNet {
        text.parse().unwrap()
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
    fn a_gateway_that_names_no_network_gets_all_traffic() {
        let mut network = Network {
            addresses: vec!["192.0.2.1".parse().unwrap()],
            ..Default::default()
        };
        network.fill_in_defaults();
        assert_eq!(network.networks, [net("0.0.0.0/0")]);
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
        let vpns = [network.scope("Office")];
        let route = |reason| Route::Vpn {
            name: "Office".into(),
            reason,
        };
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
