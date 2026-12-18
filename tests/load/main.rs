//! Load bench for the hottest channel the game allows: the stage (scene 1000), whose channels take
//! up to 120 players picked by number (StageSceneChannelBufferPlayerNum). Run on request:
//!
//!   cargo test --release --test load -- --ignored --nocapture
//!
//! `round_cost` times the world's own work per round; `hot_channel_over_tcp` drives 120 real
//! clients through the gate and measures what they receive and how late.

#[path = "../common/mod.rs"]
#[allow(dead_code)]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bugfield::config::WorldSettings;
use bugfield::game::session::Outbox;
use bugfield::game::world::{Member, World, sync};
use bugfield::gamedata::ChannelRules;
use bugfield::proto::{Message, pb};
use common::{CHAR, Client, login, server};

const PLAYERS: u32 = 120;

/// A movement record like a client's (one moving sample, ~50 bytes).
fn record(x: i32, z: i32, stamp: i64) -> pb::PlayerRecorderData {
    pb::PlayerRecorderData {
        ping: stamp,
        char_recorder_data_lst: vec![pb::CharacterRecorderData {
            char_id: CHAR,
            data_lst: vec![pb::SyncRecorderProperty {
                sync_type: 1,
                pos: Some(pb::Vector3 {
                    x,
                    y: 52,
                    z,
                    ..Default::default()
                }),
                rot: Some(pb::Vector3 {
                    y: 4435,
                    ..Default::default()
                }),
                anime_vertical_speed: -2.2,
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// A small deterministic random walk.
struct Walk(u64);
impl Walk {
    fn next(&mut self, n: i32) -> i32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as i32
    }
}

#[test]
#[ignore]
fn round_cost() {
    let mut w = World::new(WorldSettings::default(), ChannelRules::default(), []);
    let mut inboxes = Vec::new();
    let mut walk = Walk(7);
    let mut at: Vec<(i32, i32)> = (0..PLAYERS)
        .map(|_| (walk.next(6000), walk.next(6000)))
        .collect();
    for id in 1..=PLAYERS {
        let (outbox, rx) = Outbox::new();
        let (x, z) = at[id as usize - 1];
        w.join(
            id,
            (1, 1),
            Member::new(outbox, pb::ScenePlayer::default(), Some((x, 52, z)), None),
        );
        inboxes.push(rx);
    }
    let rounds = 800;
    let (mut spent, mut notices, mut bytes) = (Duration::ZERO, 0u64, 0u64);
    for r in 0..rounds {
        // About half the channel moved since the last round (4 records/s, 8 rounds/s).
        for id in 1..=PLAYERS {
            if walk.next(2) == 0 {
                let p = &mut at[id as usize - 1];
                (p.0, p.1) = (p.0 + walk.next(81) - 40, p.1 + walk.next(81) - 40);
                let body = pb::PlayerSceneRecordReq {
                    data: Some(record(p.0, p.1, r)),
                }
                .encode_to_vec();
                w.record(
                    id,
                    &sync::records(&body).unwrap(),
                    Some(((p.0, 52, p.1), (0, 4435, 0))),
                );
            }
        }
        let t = Instant::now();
        w.round();
        spent += t.elapsed();
        for rx in &mut inboxes {
            while let Ok(o) = rx.try_recv() {
                notices += 1;
                bytes += o.body.len() as u64;
            }
        }
    }
    let per_round = spent / rounds as u32;
    let rounds_per_s = 1000 / WorldSettings::default().tick_ms;
    println!(
        "{PLAYERS} players, one stage channel: {per_round:?} per round (views worked out every 8th), \
         {:.2}% of one core at {rounds_per_s} rounds/s; {:.0} notices/s, {:.0} KB/s out before compression",
        per_round.as_secs_f64() * rounds_per_s as f64 * 100.0,
        notices as f64 / rounds as f64 * rounds_per_s as f64,
        bytes as f64 / rounds as f64 * rounds_per_s as f64 / 1024.0
    );
    assert!(w.take_broken().is_empty());
    assert!(
        per_round < Duration::from_millis(5),
        "a round must stay far below the 125 ms tick"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn hot_channel_over_tcp() {
    let names: Vec<String> = (0..PLAYERS).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let t = Instant::now();
    let (srv, players) = server(&refs).await;
    let mut clients: Vec<Client> = Vec::new();
    for (p, token) in &players {
        let (mut c, _) = login(srv.gate, p, token).await;
        c.send(&pb::ChangeSceneChannelReq {
            scene_id: 1000,
            channel_label: 1,
            ..Default::default()
        })
        .await;
        let got = c.recv(4).await;
        assert_eq!(got[0].msg::<pb::ChangeSceneChannelRsp>().channel_id, 1);
        clients.push(c);
    }
    println!("{PLAYERS} logins and stage entries: {:?}", t.elapsed());

    let epoch = Instant::now();
    let secs = 6;
    let (notices, entries, max_entries) = (
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
    );
    let delays = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    for (i, mut c) in clients.into_iter().enumerate() {
        let (notices, entries, max_entries, delays) = (
            notices.clone(),
            entries.clone(),
            max_entries.clone(),
            delays.clone(),
        );
        tasks.push(tokio::spawn(async move {
            let mut walk = Walk(i as u64 + 1);
            let (mut x, mut z) = (walk.next(6000), walk.next(6000));
            let mut next_send = Instant::now() + Duration::from_millis(walk.next(250) as u64);
            let end = Instant::now() + Duration::from_secs(secs);
            while Instant::now() < end {
                if Instant::now() >= next_send {
                    (x, z) = (x + walk.next(81) - 40, z + walk.next(81) - 40);
                    let stamp = epoch.elapsed().as_micros() as i64;
                    c.send(&pb::PlayerSceneRecordReq {
                        data: Some(record(x, z, stamp)),
                    })
                    .await;
                    next_send += Duration::from_millis(250); // 4 records a second
                }
                if let Some(f) = c.try_recv(Duration::from_millis(20)).await
                    && f.name == "PlayerSceneSyncDataNotice"
                {
                    {
                        let n: pb::PlayerSceneSyncDataNotice = f.msg();
                        notices.fetch_add(1, Ordering::Relaxed);
                        entries.fetch_add(n.data.len() as u64, Ordering::Relaxed);
                        max_entries.fetch_max(n.data.len() as u64, Ordering::Relaxed);
                        let now = epoch.elapsed().as_micros() as i64;
                        let mut d = delays.lock().unwrap();
                        for e in &n.data {
                            for r in &e.data {
                                d.push(now - r.ping);
                            }
                        }
                    }
                }
            }
            c
        }));
    }
    let mut kept = Vec::new();
    for t in tasks {
        kept.push(t.await.unwrap());
    }
    let n = notices.load(Ordering::Relaxed) as f64;
    let mut d = delays.lock().unwrap().clone();
    d.sort_unstable();
    let q = |f: f64| d[((d.len() as f64 - 1.0) * f) as usize] as f64 / 1000.0;
    println!(
        "per client: {:.1} movement notices/s, {:.1} players per notice (max {}); \
         record to delivery: median {:.0} ms, 99% {:.0} ms, max {:.0} ms ({} deliveries)",
        n / PLAYERS as f64 / secs as f64,
        entries.load(Ordering::Relaxed) as f64 / n,
        max_entries.load(Ordering::Relaxed),
        q(0.5),
        q(0.99),
        q(1.0),
        d.len()
    );
    assert!(
        max_entries.load(Ordering::Relaxed) <= u64::from(PLAYERS),
        "at most everyone in the channel (all are shown)"
    );
    assert!(
        q(0.99) < 400.0,
        "a record reaches the others within a few rounds"
    );
}
