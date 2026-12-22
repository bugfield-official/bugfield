//! What every listener shares: how many connections it holds, in all and from one address, and
//! accepting the next one without ever stopping. A failed accept is logged and waited out
//! (some failures, such as too many open files, repeat until a connection closes, so the wait
//! keeps the loop from spinning); a connection over a limit is closed at once, and how many
//! were turned away is logged at most every [`REPORT_EVERY`].

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::net::{TcpListener, TcpStream};

use crate::auth::rules::Limiter;
use crate::log;
use crate::log::Log;

/// How long a failed accept is waited out.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
/// How often turned-away connections are reported.
pub const REPORT_EVERY: Duration = Duration::from_secs(10);

/// The address a limit counts a peer under: an IPv4 address (an IPv4-mapped IPv6 one read as
/// IPv4) as it is, an IPv6 address by its /64 network, since one machine is normally handed a
/// whole /64 and could otherwise come from a new address each time.
pub fn address_key(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => {
            let network = u128::from(v6) & !((1u128 << 64) - 1);
            IpAddr::V6(network.into())
        }
        v4 => v4,
    }
}

/// A listener's connection limits, per [`address_key`]. Loopback addresses count only toward
/// the total: they are this computer (bots, tools, local play).
pub struct Slots {
    total: usize,
    per_address: usize,
    open: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    all: usize,
    by_address: HashMap<IpAddr, usize>,
    turned_away: u64,
    reported: Option<Instant>,
}

/// A connection's place, given back when it is dropped.
pub struct Slot {
    slots: Arc<Slots>,
    address: Option<IpAddr>,
}

impl Slots {
    pub fn new(total: usize, per_address: usize) -> Arc<Self> {
        Arc::new(Slots {
            total,
            per_address,
            open: Mutex::default(),
        })
    }

    /// A place for a connection from `address`, if one is free.
    pub fn take(self: &Arc<Self>, address: IpAddr) -> Option<Slot> {
        let counted = (!address.to_canonical().is_loopback()).then(|| address_key(address));
        let mut open = self.open.lock().expect("never held across a panic");
        let over_share = counted
            .is_some_and(|a| open.by_address.get(&a).copied().unwrap_or(0) >= self.per_address);
        if open.all >= self.total || over_share {
            open.turned_away += 1;
            return None;
        }
        open.all += 1;
        if let Some(a) = counted {
            *open.by_address.entry(a).or_default() += 1;
        }
        Some(Slot {
            slots: self.clone(),
            address: counted,
        })
    }

    /// Connections held now: in all, and counted under `address`'s key.
    pub fn held(&self, address: IpAddr) -> (usize, usize) {
        let open = self.open.lock().expect("never held across a panic");
        let key = address_key(address);
        (open.all, open.by_address.get(&key).copied().unwrap_or(0))
    }

    /// The connections turned away since the last report, when one is due.
    fn report(&self) -> Option<u64> {
        let mut open = self.open.lock().expect("never held across a panic");
        let due = open.reported.is_none_or(|at| at.elapsed() >= REPORT_EVERY);
        if open.turned_away == 0 || !due {
            return None;
        }
        open.reported = Some(Instant::now());
        Some(std::mem::take(&mut open.turned_away))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = self.slots.open.lock().expect("never held across a panic");
        open.all -= 1;
        if let Some(a) = self.address
            && let Some(n) = open.by_address.get_mut(&a)
        {
            *n -= 1;
            if *n == 0 {
                open.by_address.remove(&a);
            }
        }
    }
}

/// The next connection `slots` has room for. Never returns an error: the listener's service
/// goes on whatever accepting meets.
pub async fn next_connection(
    listener: &TcpListener,
    slots: &Arc<Slots>,
    log: &Log,
    at: &'static str,
) -> (TcpStream, SocketAddr, Slot) {
    loop {
        match listener.accept().await {
            Ok((sock, peer)) => {
                if let Some(slot) = slots.take(peer.ip()) {
                    return (sock, peer, slot);
                }
                if let Some(n) = slots.report() {
                    log!(log, "connections-turned-away", at = at, n = n);
                }
            }
            Err(e) => {
                log!(log, "accept-error", at = at, why = e.to_string());
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

/// How many of the Photo Wall's pictures an address ([`address_key`]) is given a minute. This
/// computer's own reads are not counted.
pub struct Reads(Mutex<Limiter>);

impl Reads {
    pub fn new(a_minute: usize) -> Self {
        Self(Limiter::new(a_minute, Duration::from_secs(60)).into())
    }

    /// Counts a read; false when the address has had its minute's.
    pub fn take(&self, address: IpAddr, now: Instant) -> bool {
        let address = address_key(address);
        if address.is_loopback() {
            return true;
        }
        let mut reads = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = address.to_string();
        let allowed = reads.allows(&key, now);
        if allowed {
            reads.record(&key, now);
        }
        allowed
    }
}
