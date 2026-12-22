use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use bugfield::net::limits::{Slots, address_key};

fn ip(last: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(203, 0, 113, last))
}

#[test]
fn an_address_holds_up_to_its_share() {
    let slots = Slots::new(10, 2);
    let held: Vec<_> = (0..2).map(|_| slots.take(ip(1)).unwrap()).collect();
    assert!(slots.take(ip(1)).is_none(), "its third");
    let other = slots.take(ip(2));
    assert!(other.is_some(), "another address still gets in");
    assert_eq!(slots.held(ip(1)), (3, 2));
    drop(held);
    assert_eq!(slots.held(ip(1)), (1, 0), "given back when dropped");
    assert!(slots.take(ip(1)).is_some());
}

#[test]
fn the_total_holds_whatever_the_addresses() {
    let slots = Slots::new(3, 2);
    let held: Vec<_> = (1..=3).map(|i| slots.take(ip(i)).unwrap()).collect();
    assert!(slots.take(ip(4)).is_none());
    assert!(
        slots.take(IpAddr::V4(Ipv4Addr::LOCALHOST)).is_none(),
        "loopback too"
    );
    drop(held);
    assert_eq!(slots.held(ip(1)), (0, 0));
    assert!(slots.take(ip(4)).is_some());
}

#[test]
fn this_computer_counts_only_toward_the_total() {
    let slots = Slots::new(5, 1);
    let local = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(127, 0, 10, 3)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ];
    let held: Vec<_> = (0..4)
        .map(|i| slots.take(local[i % local.len()]).unwrap())
        .collect();
    assert_eq!(slots.held(local[0]), (4, 0));
    let fifth = slots.take(ip(1));
    assert!(fifth.is_some(), "the fifth");
    assert!(slots.take(local[0]).is_none(), "the total is reached");
    drop(held);
}

#[test]
fn an_ipv4_address_in_ipv6_form_is_the_same_address() {
    let slots = Slots::new(10, 1);
    let mapped = IpAddr::V6(Ipv4Addr::new(203, 0, 113, 1).to_ipv6_mapped());
    let _held = slots.take(ip(1)).unwrap();
    assert!(slots.take(mapped).is_none());
    assert_eq!(slots.held(mapped), (1, 1));
}

fn v6(text: &str) -> IpAddr {
    IpAddr::V6(text.parse().unwrap())
}

#[test]
fn an_ipv6_address_counts_by_its_64_network() {
    assert_eq!(
        address_key(v6("2001:db8:1:2:aaaa:bbbb:cccc:dddd")),
        v6("2001:db8:1:2::")
    );
    assert_eq!(
        address_key(v6("2001:db8:1:2::1")),
        address_key(v6("2001:db8:1:2:ffff:ffff:ffff:ffff")),
        "the same /64"
    );
    assert_ne!(
        address_key(v6("2001:db8:1:2::1")),
        address_key(v6("2001:db8:1:3::1")),
        "the next /64"
    );
    assert_eq!(address_key(ip(7)), ip(7), "IPv4 as it is");
    let mapped = IpAddr::V6(Ipv4Addr::new(203, 0, 113, 7).to_ipv6_mapped());
    assert_eq!(address_key(mapped), ip(7), "IPv4 in IPv6 form is IPv4");
}

#[test]
fn one_64_network_shares_one_share() {
    let slots = Slots::new(10, 2);
    let held: Vec<_> = ["2001:db8::1", "2001:db8::2"]
        .iter()
        .map(|a| slots.take(v6(a)).unwrap())
        .collect();
    assert!(
        slots.take(v6("2001:db8::3")).is_none(),
        "a third address in the network"
    );
    assert!(
        slots.take(v6("2001:db8:0:1::1")).is_some(),
        "another network"
    );
    assert_eq!(slots.held(v6("2001:db8::99")), (2, 2));
    drop(held);
    assert!(slots.take(v6("2001:db8::3")).is_some());
}

#[test]
fn no_room_at_all_lets_no_one_in() {
    let slots = Slots::new(0, 5);
    assert!(slots.take(ip(1)).is_none());
    assert!(slots.take(IpAddr::V4(Ipv4Addr::LOCALHOST)).is_none());
    let slots = Slots::new(5, 0);
    assert!(slots.take(ip(1)).is_none());
    assert!(
        slots.take(IpAddr::V4(Ipv4Addr::LOCALHOST)).is_some(),
        "this computer is not held to the per-address share"
    );
}

/// Pictures given out: so many an address a minute, an IPv6 network as one; this computer's own
/// reads are free.
#[test]
fn pictures_are_given_out_within_limits() {
    use bugfield::net::limits::Reads;
    use std::time::{Duration, Instant};
    let (reads, start) = (Reads::new(2), Instant::now());
    for (address, s, given) in [
        ("192.0.2.1", 0, true),
        ("192.0.2.1", 30, true),
        ("::ffff:192.0.2.1", 31, false),
        ("192.0.2.2", 31, true),
        ("2001:db8::1", 31, true),
        ("2001:db8::2", 31, true),
        ("2001:db8::3", 31, false),
        ("192.0.2.1", 61, true),
        ("192.0.2.1", 61, false),
        ("127.0.0.1", 61, true),
        ("127.0.0.1", 61, true),
        ("127.0.0.1", 61, true),
    ] {
        let at = start + Duration::from_secs(s);
        let taken = reads.take(address.parse().unwrap(), at);
        assert_eq!(taken, given, "{address} at {s} s");
    }
}
