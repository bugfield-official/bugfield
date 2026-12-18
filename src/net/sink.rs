//! Ports the game sends to but nothing answers (client error log, pay): logged. A few
//! connections at a time ([`CONNECTIONS`], [`PER_ADDRESS`]); one silent for [`IDLE`] is closed.

use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

use super::limits::{Slots, next_connection};
use crate::log;
use crate::log::Log;

/// Connections held at once, in all and from one address (this computer's not counted).
pub const CONNECTIONS: usize = 64;
pub const PER_ADDRESS: usize = 4;
/// A connection that sends nothing this long is closed.
pub const IDLE: Duration = Duration::from_secs(30);
/// Bytes read at a time.
const READ: usize = 4096;
/// Bytes of a connection logged (with [log] requests); the rest is only counted.
const LOGGED: usize = 4096;

pub async fn serve(listener: TcpListener, name: &'static str, log: Log) {
    let slots = Slots::new(CONNECTIONS, PER_ADDRESS);
    loop {
        let (mut sock, peer, slot) = next_connection(&listener, &slots, &log, name).await;
        let log = log.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let (mut buf, mut total) = (vec![0u8; READ], 0usize);
            while let Ok(Ok(n)) = tokio::time::timeout(IDLE, sock.read(&mut buf)).await {
                if n == 0 {
                    break;
                }
                if log.requests() && total < LOGGED {
                    log!(
                        log,
                        "tcp-data",
                        at = name,
                        peer = peer.to_string(),
                        n = n,
                        head = hex::encode(&buf[..n.min(256)])
                    );
                }
                total += n;
            }
            log!(
                log,
                "tcp-close",
                at = name,
                peer = peer.to_string(),
                total = total
            );
        });
    }
}
