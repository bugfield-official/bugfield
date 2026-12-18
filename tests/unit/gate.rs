//! The gate's frame allowance: a burst at once, refilled each second, and none for this
//! computer's own connections.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use bugfield::config::GateSettings;
use bugfield::net::gate::Allowance;

fn after(t0: Instant, ms: u64) -> Instant {
    t0 + Duration::from_millis(ms)
}

#[test]
fn the_burst_goes_at_once_and_one_more_is_refused() {
    let t0 = Instant::now();
    let mut a = Allowance::new(10, 1, t0);
    for i in 0..10 {
        assert!(a.take(t0), "{i}");
    }
    assert!(!a.take(t0), "one over the burst");
}

#[test]
fn it_refills_at_its_rate_and_never_past_the_burst() {
    let t0 = Instant::now();
    let mut a = Allowance::new(4, 2, t0);
    for _ in 0..4 {
        assert!(a.take(t0));
    }
    assert!(!a.take(after(t0, 400)), "0.8 of a frame back");
    assert!(a.take(after(t0, 500)), "one back after half a second");
    assert!(!a.take(after(t0, 500)));
    // A long quiet spell fills it to the burst, no further.
    let later = after(t0, 60_000);
    for i in 0..4 {
        assert!(a.take(later), "{i}");
    }
    assert!(!a.take(later));
}

#[test]
fn a_clock_going_back_takes_nothing_and_gives_nothing() {
    let t0 = Instant::now();
    let later = after(t0, 1000);
    let mut a = Allowance::new(1, 1, later);
    assert!(a.take(later));
    assert!(!a.take(t0), "an earlier time refills nothing");
}

#[test]
fn only_other_computers_have_an_allowance() {
    let s = GateSettings::default();
    let now = Instant::now();
    for local in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(127, 0, 10, 3)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()),
    ] {
        assert!(Allowance::for_peer(local, &s, now).is_none(), "{local}");
    }
    for other in [
        IpAddr::V4(Ipv4Addr::new(203, 0, 113, 1)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)),
        "2001:db8::1".parse().unwrap(),
    ] {
        let mut a = Allowance::for_peer(other, &s, now).expect("an allowance");
        for _ in 0..s.burst {
            assert!(a.take(now));
        }
        assert!(!a.take(now), "{other}: the settings' burst");
    }
}
