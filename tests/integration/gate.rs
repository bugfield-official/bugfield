//! The gate's limits ([gate]): idle connections, logging in in time, frames per connection,
//! connections in total. Each test sets the one limit it checks to a small value.

use std::time::Duration;

use bugfield::config::{GateSettings, Settings};
use bugfield::proto::pb;
use bugfield::store::Db;

use crate::common::{Client, TestServer, login, server_on_settings, settings};

async fn server_with_gate(
    gate: GateSettings,
) -> (TestServer, Vec<(bugfield::store::PlayerRow, String)>) {
    let s = Settings { gate, ..settings() };
    server_on_settings(Db::open_in_memory().unwrap(), &["a"], s, |_, _| {}).await
}

async fn ping(c: &mut Client, ms: i64) -> bool {
    c.send(&pb::PlayerPingReq { client_time_ms: ms }).await;
    match c.try_recv(Duration::from_secs(2)).await {
        Some(f) => f.msg::<pb::PlayerPingRsp>().client_time_ms == ms,
        None => false,
    }
}

#[tokio::test]
async fn a_connection_that_sends_nothing_is_closed() {
    let (srv, players) = server_with_gate(GateSettings {
        idle_s: 1,
        ..Default::default()
    })
    .await;
    let (a, token) = &players[0];
    // One that pings more often than the limit stays.
    let (mut talking, _) = login(srv.gate, a, token).await;
    for i in 0..5 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(ping(&mut talking, i).await, "ping {i}");
    }
    // A silent one goes, logged in or not.
    let (mut silent, _) = login(srv.gate, a, token).await;
    assert!(silent.closed().await);
    let mut never = Client::connect(srv.gate).await;
    assert!(never.closed().await);
}

#[tokio::test]
async fn a_connection_must_log_in_in_time() {
    let (srv, players) = server_with_gate(GateSettings {
        login_within_s: 1,
        ..Default::default()
    })
    .await;
    let (a, token) = &players[0];
    // Pinging is not logging in.
    let mut pinging = Client::connect(srv.gate).await;
    let mut gone = false;
    for i in 0..15 {
        if !ping(&mut pinging, i).await {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(gone, "closed within the deadline and a round");
    // One that logged in stays past the deadline.
    let (mut c, _) = login(srv.gate, a, token).await;
    for i in 0..5 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(ping(&mut c, i).await, "ping {i}");
    }
}

/// The frame allowance limits only other computers' connections (unit tests: gate.rs).
///
/// This computer's own connections, such as these tests and the tools that replay sessions,
/// send as fast as they like: far past a small burst and rate, every frame is answered.
#[tokio::test]
async fn this_computers_connections_have_no_frame_allowance() {
    let (srv, _) = server_with_gate(GateSettings {
        burst: 10,
        per_second: 1,
        ..Default::default()
    })
    .await;
    let pings = |n: i64| {
        (0..n)
            .map(|i| pb::PlayerPingReq { client_time_ms: i })
            .collect::<Vec<_>>()
    };
    let mut c = Client::connect(srv.gate).await;
    c.send_together(&pings(100)).await;
    assert_eq!(c.recv(100).await.len(), 100);
    assert!(ping(&mut c, 999).await, "still open");
}

#[tokio::test]
async fn connections_past_the_total_are_closed_at_once() {
    let (srv, _) = server_with_gate(GateSettings {
        connections: 2,
        ..Default::default()
    })
    .await;
    let mut first = Client::connect(srv.gate).await;
    let mut second = Client::connect(srv.gate).await;
    assert!(ping(&mut first, 1).await && ping(&mut second, 2).await);
    let mut third = Client::connect(srv.gate).await;
    assert!(third.closed().await);
    // A closed one gives its place back.
    drop(first);
    let mut taken = false;
    for i in 0..20 {
        let mut next = Client::connect(srv.gate).await;
        if ping(&mut next, i).await {
            taken = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(taken);
    assert!(ping(&mut second, 3).await, "the others are untouched");
}
