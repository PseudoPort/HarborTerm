//! Notices that the computer has slept or is on another network.

use std::net::{IpAddr, Ipv6Addr, UdpSocket};
use std::time::{Duration, SystemTime};

/// How late a look can be before the computer must have been asleep.
const LATE: Duration = Duration::from_secs(10);

/// The computer's own addresses on the way to the rest of the world. They
/// change with the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surroundings([Option<IpAddr>; 2]);

impl Surroundings {
    /// This only asks the system for the way. It sends nothing.
    pub fn now() -> Self {
        let address = |own: &str, far: &str| {
            let socket = UdpSocket::bind(own).ok()?;
            socket.connect(far).ok()?;
            Some(socket.local_addr().ok()?.ip())
        };
        // Both are only for examples, so nobody has them.
        Self([
            address("0.0.0.0:0", "192.0.2.1:9"),
            address("[::]:0", "[2001:db8::1]:9").map(network_part),
        ])
    }

    fn are_offline(&self) -> bool {
        self.0 == [None; 2]
    }
}

/// The rest of an IPv6 address changes every day, on the same network.
fn network_part(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(address) => {
            let bits = address.to_bits() >> 64 << 64;
            Ipv6Addr::from_bits(bits).into()
        }
        address => address,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    WokeUp,
    Network,
}

pub(crate) struct Watcher {
    last_look: SystemTime,
    surroundings: Surroundings,
}

impl Watcher {
    /// How often to call [`Watcher::look`].
    pub(crate) const EVERY: Duration = Duration::from_secs(2);

    pub(crate) fn new() -> Self {
        Self {
            last_look: SystemTime::now(),
            surroundings: Surroundings::now(),
        }
    }

    pub(crate) fn look(&mut self) -> Option<Change> {
        self.compare(SystemTime::now(), Surroundings::now())
    }

    fn compare(&mut self, now: SystemTime, surroundings: Surroundings) -> Option<Change> {
        let passed = now.duration_since(self.last_look).unwrap_or_default();
        self.last_look = now;
        let before = std::mem::replace(&mut self.surroundings, surroundings);
        if passed > Self::EVERY + LATE {
            return Some(Change::WokeUp);
        }
        // Without any network, there is nothing to try.
        (before != surroundings && !surroundings.are_offline()).then_some(Change::Network)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_and_another_network_are_noticed() {
        let at = |address: &str| Surroundings([address.parse().ok(), None]);
        let start = SystemTime::now();
        let mut watcher = Watcher {
            last_look: start,
            surroundings: at("192.0.2.10"),
        };
        let mut look =
            |seconds, address| watcher.compare(start + Duration::from_secs(seconds), at(address));
        assert_eq!(look(2, "192.0.2.10"), None);
        assert_eq!(look(5, "198.51.100.3"), Some(Change::Network));
        assert_eq!(look(7, "none"), None);
        assert_eq!(look(9, "198.51.100.3"), Some(Change::Network));
        assert_eq!(look(3600, "198.51.100.3"), Some(Change::WokeUp));
        assert_eq!(look(3602, "198.51.100.3"), None);
        // Somebody has set the clock back.
        assert_eq!(look(10, "198.51.100.3"), None);
    }

    #[test]
    fn the_changing_part_of_an_address_does_not_count() {
        let network = |address: &str| network_part(address.parse().unwrap());
        assert_eq!(
            network("2001:db8:1:2:aaaa::1"),
            network("2001:db8:1:2:bbbb::2")
        );
        assert_ne!(network("2001:db8:1:2::1"), network("2001:db8:1:3::1"));
        assert_eq!(network("192.0.2.1"), "192.0.2.1".parse::<IpAddr>().unwrap());
    }
}
