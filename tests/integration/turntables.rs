//! Gachapons (turntables): draws cost the first-draw price then the turntable's, give their
//! pieces (each outfit piece unlocked on its own, slot 0 open), and the history lists this
//! turntable's draws newest first, a page at a time.

use std::collections::BTreeMap;

use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};

use crate::common::{Client, game_data, give, held, login, next_named, outfits, server_with};

async fn history(c: &mut Client, activity_id: u32, page: u32) -> pb::ActivityTurntableRecordRsp {
    c.send(&pb::ActivityTurntableRecordReq { activity_id, page })
        .await;
    next_named(c, "ActivityTurntableRecordRsp").await.msg()
}

#[tokio::test]
async fn draws_are_paid_given_and_listed_in_the_history() {
    let data = game_data();
    let t = (data.turntables.open(unix_now()).next()).expect("a gachapon runs until service ends");
    let first = data.turntables.first_cost.expect("TurntableFirstOneNeed");
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, first.0, first.1);
        give(db, ps[0].player_id, t.cost.0, t.cost.1 * 10);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut drawn = vec![];
    for times in [1, 10] {
        c.send(&pb::ActivityTurntableDrawReq {
            activity_id: t.activity,
            draw_times: times,
        })
        .await;
        let r = next_named(&mut c, "ActivityTurntableDrawRsp")
            .await
            .msg::<pb::ActivityTurntableDrawRsp>();
        assert_eq!(r.status, Status::Ok as i32, "{times} draws");
        assert_eq!(r.reward_indexes.len(), times as usize);
        // A drawn part unlocks that part, nothing more of its set: the bag's new outfits are
        // exactly the outfit pieces drawn.
        let mut parts: Vec<(u32, Vec<u32>)> = (r.rewards.iter())
            .filter_map(|d| d.main_item.as_ref())
            .filter(|m| matches!(m.item, Some(pb::item_info::Item::Outfit(_))))
            .map(|m| (m.item_id, vec![0]))
            .collect();
        parts.sort();
        let pack = next_named(&mut c, "PackNotice")
            .await
            .msg::<pb::PackNotice>();
        assert_eq!(outfits(&pack), parts, "{times} draws");
        drawn.extend(r.reward_indexes);
    }
    // The history: 11 draws, newest first, 10 a page.
    let p1 = history(&mut c, t.activity, 1).await;
    let p2 = history(&mut c, t.activity, 2).await;
    assert_eq!((p1.status, p1.total_page), (Status::Ok as i32, 2));
    let listed: Vec<u32> = p1
        .records
        .iter()
        .chain(&p2.records)
        .map(|r| r.index)
        .collect();
    let mut newest_first = drawn.clone();
    newest_first.reverse();
    assert_eq!(listed, newest_first);
}

/// A count past the pieces left is refused at any size, nothing spent: one more than the whole
/// gachapon, and counts of 2^31 and above, which an i32 reads as negative.
#[tokio::test]
async fn draw_counts_past_the_pieces_left_are_refused() {
    let data = game_data();
    let t = (data.turntables.open(unix_now()).next()).expect("a gachapon runs until service ends");
    let first = data.turntables.first_cost.expect("TurntableFirstOneNeed");
    let all: u32 = t.pieces.iter().map(|p| p.limit_num).sum();
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, first.0, first.1);
        give(db, ps[0].player_id, t.cost.0, t.cost.1 * 10);
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let before = (held(&frames, first.0), held(&frames, t.cost.0));
    for times in [all + 1, 1 << 31, (1 << 31) + 1, u32::MAX] {
        c.send(&pb::ActivityTurntableDrawReq {
            activity_id: t.activity,
            draw_times: times,
        })
        .await;
        let r = next_named(&mut c, "ActivityTurntableDrawRsp")
            .await
            .msg::<pb::ActivityTurntableDrawRsp>();
        assert_eq!(
            r.status,
            Status::TurntableNoRewardRemain as i32,
            "{times} draws"
        );
    }
    drop(c);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let after = (held(&frames, first.0), held(&frames, t.cost.0));
    assert_eq!(after, before, "nothing spent");
}

/// Drawn to the end, a gachapon has unlocked each outfit piece of its set, and nothing else.
#[tokio::test]
async fn a_gachapon_drawn_out_unlocks_its_outfit_pieces() {
    let data = game_data();
    let t = (data.turntables.open(unix_now()).next()).expect("a gachapon runs until service ends");
    let first = data.turntables.first_cost.expect("TurntableFirstOneNeed");
    let all: u32 = t.pieces.iter().map(|p| p.limit_num).sum();
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, first.0, first.1);
        give(db, ps[0].player_id, t.cost.0, t.cost.1 * i64::from(all));
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut unlocked = BTreeMap::new();
    let mut left = all;
    while left > 0 {
        let times = left.min(10);
        if left < 10 {
            // More draws than pieces left: refused, nothing spent.
            c.send(&pb::ActivityTurntableDrawReq {
                activity_id: t.activity,
                draw_times: 10,
            })
            .await;
            let r = next_named(&mut c, "ActivityTurntableDrawRsp")
                .await
                .msg::<pb::ActivityTurntableDrawRsp>();
            assert_eq!(
                r.status,
                Status::TurntableNoRewardRemain as i32,
                "10 of {left}"
            );
        }
        c.send(&pb::ActivityTurntableDrawReq {
            activity_id: t.activity,
            draw_times: times,
        })
        .await;
        let r = next_named(&mut c, "ActivityTurntableDrawRsp")
            .await
            .msg::<pb::ActivityTurntableDrawRsp>();
        assert_eq!(r.status, Status::Ok as i32, "{left} left");
        let pack = next_named(&mut c, "PackNotice")
            .await
            .msg::<pb::PackNotice>();
        unlocked.extend(outfits(&pack));
        left -= times;
    }
    let mut set: Vec<u32> = (t.pieces.iter())
        .map(|p| p.item_id)
        .filter(|&i| data.items.tag(i) == Some(pb::EBagItemTag::Fashion as i32))
        .collect();
    set.sort_unstable();
    set.dedup();
    // Drawn out: nothing left to draw.
    c.send(&pb::ActivityTurntableDrawReq {
        activity_id: t.activity,
        draw_times: 1,
    })
    .await;
    let r = next_named(&mut c, "ActivityTurntableDrawRsp")
        .await
        .msg::<pb::ActivityTurntableDrawRsp>();
    assert_eq!(
        r.status,
        Status::TurntableNoRewardRemain as i32,
        "drawn out"
    );
    assert!(!set.is_empty(), "a costume set");
    assert_eq!(unlocked.keys().copied().collect::<Vec<_>>(), set);
    assert!(unlocked.values().all(|open| open == &[0]), "{unlocked:?}");
}
