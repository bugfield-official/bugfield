//! The lines every request brings ([log] requests): "gate-in", "http" and "tcp-data" are written
//! with the setting on and left out with it off; everything else is logged either way.

use std::collections::BTreeSet;

use bugfield::config::LogSettings;
use bugfield::log::Log;
use bugfield::proto::pb;
use bugfield::store::{Db, StoreHandle};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::common::{Client, settings, shared_data};

/// The kinds a server logs while it gets a dispatch request, a game request (a refused login)
/// and bytes on its client log port.
async fn kinds_logged(requests: bool) -> BTreeSet<String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.log");
    let how = LogSettings {
        requests,
        ..Default::default()
    };
    let log = Log::open_with(&path, &how).unwrap();
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let mut st = settings();
    st.listen
        .insert("clientlog".into(), "127.0.0.1:0".parse().unwrap());
    let running = bugfield::server::start_with(st, shared_data(), log.clone(), store)
        .await
        .unwrap();

    for (port, sent) in [
        (
            "dispatch",
            "GET /nothing HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        ),
        ("clientlog", "a client error"),
    ] {
        let mut sock = TcpStream::connect(running.bound[port]).await.unwrap();
        sock.write_all(sent.as_bytes()).await.unwrap();
        sock.shutdown().await.unwrap();
        // The server closes once it has logged what it got.
        sock.read_to_end(&mut Vec::new()).await.unwrap();
    }
    let mut c = Client::connect(running.bound["gate"]).await;
    c.send(&pb::VerifyLoginTokenReq::default()).await;
    c.recv_one().await;

    log.flush();
    (std::fs::read_to_string(&path).unwrap().lines())
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .map(|e| e["kind"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn request_lines_are_written_only_when_wanted() {
    let per_request = ["gate-in", "http", "tcp-data"].map(String::from);
    let (on, off) = (kinds_logged(true).await, kinds_logged(false).await);
    for kind in &per_request {
        assert!(on.contains(kind), "{kind} with the setting on: {on:?}");
        assert!(!off.contains(kind), "{kind} with the setting off");
    }
    let others: BTreeSet<String> = (on.into_iter())
        .filter(|k| !per_request.contains(k))
        .collect();
    assert_eq!(off, others, "the rest is logged either way");
    for kind in ["ready", "gate-open", "tcp-close"] {
        assert!(off.contains(kind), "{kind}: {off:?}");
    }
}
