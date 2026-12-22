//! The "network card" of the in-app stack: two queues of raw IP packets.

use std::collections::VecDeque;

use smoltcp::phy::{DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::time::Instant;
use tokio::sync::mpsc;

pub(crate) struct Device {
    pub(crate) inbound: VecDeque<Vec<u8>>,
    outbound: mpsc::Sender<Vec<u8>>,
    /// Set when the tunnel could not take another packet, so the driver waits
    /// for room and does not spin.
    pub(crate) blocked: bool,
    mtu: usize,
}

impl Device {
    pub(crate) fn new(outbound: mpsc::Sender<Vec<u8>>, mtu: usize) -> Self {
        Self {
            inbound: VecDeque::new(),
            outbound,
            blocked: false,
            mtu,
        }
    }

    pub(crate) fn outbound(&self) -> mpsc::Sender<Vec<u8>> {
        self.outbound.clone()
    }

    fn permit(&mut self) -> Option<mpsc::Permit<'_, Vec<u8>>> {
        match self.outbound.try_reserve() {
            Ok(permit) => Some(permit),
            Err(_) => {
                self.blocked = true;
                None
            }
        }
    }
}

impl smoltcp::phy::Device for Device {
    type RxToken<'a> = Received;
    type TxToken<'a> = Slot<'a>;

    fn receive(&mut self, _now: Instant) -> Option<(Received, Slot<'_>)> {
        // Every received packet may need an answer, so take it only when there
        // is room to send one.
        if self.inbound.is_empty() || self.outbound.capacity() == 0 {
            self.blocked |= !self.inbound.is_empty();
            return None;
        }
        let packet = self.inbound.pop_front()?;
        Some((Received(packet), Slot(self.permit()?)))
    }

    fn transmit(&mut self, _now: Instant) -> Option<Slot<'_>> {
        self.permit().map(Slot)
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = self.mtu;
        caps
    }
}

pub(crate) struct Received(Vec<u8>);

impl RxToken for Received {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

pub(crate) struct Slot<'a>(mpsc::Permit<'a, Vec<u8>>);

impl TxToken for Slot<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        self.0.send(packet);
        result
    }
}
