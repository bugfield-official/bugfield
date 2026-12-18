//! The game gate: one task per connection. It reads frames and passes them to the game in
//! order, and writes what the game queued in the session's outbox, numbering frames (seq) as
//! it writes so they leave in order whoever queued them.
//!
//! Limits ([gate], config::GateSettings): connections in all and per address; a connection
//! that sends nothing for `idle_s` is closed, and so is one that sends more frames than its
//! allowance (a burst, refilled each second). This computer's own connections (bots, tools
//! replaying sessions, local play) have no allowance, as they count toward no address's share.
//! Logging in within `login_within_s` is the game's rule (game::Game::round), as only the game
//! knows when a login succeeded.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::limits::{Slot, Slots, next_connection};
use crate::config::GateSettings;
use crate::game::{Event, Outbox, Outgoing, SessionId};
use crate::log;
use crate::log::Log;
use crate::proto::{Head, frame, parse_frame};

/// What a connection's buffers start at; they grow with the frames (up to proto::MAX_BODY).
const START_BUFFER: usize = 4096;

pub async fn serve(
    listener: TcpListener,
    events: mpsc::Sender<Event>,
    log: Log,
    settings: GateSettings,
) {
    let next = Arc::new(AtomicU64::new(1));
    let slots = Slots::new(settings.connections, settings.per_address);
    loop {
        let (sock, peer, slot) = next_connection(&listener, &slots, &log, "gate").await;
        let sid = next.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(connection(
            sock,
            peer,
            sid,
            events.clone(),
            log.clone(),
            settings.clone(),
            slot,
        ));
    }
}

/// The frames a connection may still send: `burst` at once, refilled at `per_second`.
pub struct Allowance {
    left: f64,
    burst: f64,
    per_second: f64,
    at: Instant,
}

impl Allowance {
    pub fn new(burst: u32, per_second: u32, now: Instant) -> Self {
        Self {
            left: f64::from(burst),
            burst: f64::from(burst),
            per_second: f64::from(per_second),
            at: now,
        }
    }

    /// Takes one more frame at `now`, if the allowance holds it.
    pub fn take(&mut self, now: Instant) -> bool {
        let refill = now.saturating_duration_since(self.at).as_secs_f64() * self.per_second;
        self.left = (self.left + refill).min(self.burst);
        self.at = now;
        if self.left < 1.0 {
            return false;
        }
        self.left -= 1.0;
        true
    }

    /// The allowance of a connection from `peer`: none for this computer's own.
    pub fn for_peer(peer: IpAddr, settings: &GateSettings, now: Instant) -> Option<Self> {
        (!peer.to_canonical().is_loopback())
            .then(|| Self::new(settings.burst, settings.per_second, now))
    }
}

fn encode(o: Outgoing, seq: &mut u32, out: &mut Vec<u8>) {
    let seq = if o.numbered {
        *seq += 1;
        Some(*seq)
    } else {
        None
    };
    out.extend_from_slice(&frame(
        Head {
            packet_id: o.packet_id,
            msg_id: o.msg_id,
            seq,
        },
        &o.body,
    ));
}

async fn connection(
    sock: TcpStream,
    peer: SocketAddr,
    sid: SessionId,
    events: mpsc::Sender<Event>,
    log: Log,
    settings: GateSettings,
    _slot: Slot,
) {
    let _ = sock.set_nodelay(true);
    let (outbox, mut rx) = Outbox::new();
    if events
        .send(Event::Connected {
            sid,
            peer: peer.to_string(),
            outbox,
        })
        .await
        .is_err()
    {
        return;
    }
    let (mut rd, mut wr) = sock.into_split();
    let (mut inbuf, mut outbuf, mut seq) = (
        Vec::with_capacity(START_BUFFER),
        Vec::with_capacity(START_BUFFER),
        0u32,
    );
    // Idle counts from the last read: what the server sends meanwhile does not keep it open.
    let idle = Duration::from_secs(settings.idle_s);
    let mut read_by = tokio::time::Instant::now() + idle;
    let mut allowance = Allowance::for_peer(peer.ip(), &settings, Instant::now());
    let closed = |why: &str| log!(log, "gate-close-why", peer = peer.to_string(), why = why);
    'conn: loop {
        inbuf.reserve(START_BUFFER);
        tokio::select! {
            n = tokio::time::timeout_at(read_by, rd.read_buf(&mut inbuf)) => {
                match n {
                    Err(_) => {
                        closed("idle");
                        break;
                    }
                    Ok(Ok(0) | Err(_)) => break,
                    Ok(Ok(_)) => read_by = tokio::time::Instant::now() + idle,
                }
                let mut used = 0;
                loop {
                    match parse_frame(&inbuf[used..]) {
                        Ok(Some((head, body, n))) => {
                            used += n;
                            if allowance.as_mut().is_some_and(|a| !a.take(Instant::now())) {
                                closed("too many frames");
                                break 'conn;
                            }
                            if events.send(Event::Frame { sid, head, body }).await.is_err() {
                                break 'conn;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            log!(log, "gate-bad-frame", peer = peer.to_string(), why = e.to_string());
                            break 'conn;
                        }
                    }
                }
                inbuf.drain(..used);
            }
            out = rx.recv() => {
                let Some(o) = out else { break };          // The game closed the session
                outbuf.clear();
                encode(o, &mut seq, &mut outbuf);
                while let Ok(o) = rx.try_recv() {          // Everything already queued, one write
                    encode(o, &mut seq, &mut outbuf);
                }
                if wr.write_all(&outbuf).await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = wr.shutdown().await;
    let _ = events.send(Event::Closed { sid }).await;
}
