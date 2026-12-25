//! Gachapons (turntables): what draws cost and give (each outfit piece unlocked on its own, slot
//! 0 open), the bonus once the themed pieces are won, and the history of this turntable's draws,
//! newest first, a page at a time.

use std::collections::BTreeMap;

use bugfield::gamedata::turntables::Turntable;
use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, System};
use prost::Message;

use crate::common::{
    Client, game_data, give, held, held_in, login, login_pack, next_named, outfits, server_with,
};

/// The rows of the client's record window.
const PAGE: usize = 5;

/// A gachapon running now.
fn running() -> &'static Turntable {
    (game_data().turntables.open(unix_now()).next()).expect("a gachapon runs until service ends")
}

/// The price of the first single draw.
fn first() -> (u32, i64) {
    (game_data().turntables.first_cost).expect("TurntableFirstOneNeed")
}

/// Store a player's gachapon with so many left of each piece (themed or not), its first price
/// used up or not.
fn stored(db: &Db, pid: u32, t: &Turntable, first_price: bool, left: impl Fn(bool) -> i32) {
    let items = (t.pieces.iter())
        .map(|p| {
            let item = pb::TurntableItem {
                index: p.index,
                item_id: p.item_id,
                item_num: p.item_num,
                remain_count: left(p.is_special),
                is_special: p.is_special,
            };
            (p.index, item)
        })
        .collect();
    let state = pb::PlayerActivityTurntable {
        activity_id: t.activity,
        single_discount: first_price,
        items,
        ..Default::default()
    };
    let id = t.activity.into();
    db.put_record(pid, System::Turntables, 0, id, &state.encode_to_vec())
        .unwrap();
}

/// What a draw brought: the reply, and unless refused the bag's changes and the new state.
struct Drawn {
    rsp: pb::ActivityTurntableDrawRsp,
    pack: pb::PackNotice,
    state: pb::PlayerActivityTurntable,
}

impl Drawn {
    fn left(&self, special: Option<bool>) -> i32 {
        (self.state.items.values())
            .filter(|i| special.is_none_or(|s| i.is_special == s))
            .map(|i| i.remain_count)
            .sum()
    }
}

async fn ask(c: &mut Client, activity_id: u32, draw_times: u32) -> pb::ActivityTurntableDrawRsp {
    c.send(&pb::ActivityTurntableDrawReq {
        activity_id,
        draw_times,
    })
    .await;
    next_named(c, "ActivityTurntableDrawRsp").await.msg()
}

async fn draw(c: &mut Client, activity_id: u32, draw_times: u32) -> Drawn {
    let rsp = ask(c, activity_id, draw_times).await;
    assert_eq!(rsp.status, Status::Ok as i32, "{draw_times} draws");
    // The bag's changes and the state come in either order.
    let (mut pack, mut state) = (None, None);
    while pack.is_none() || state.is_none() {
        let f = c.recv_one().await;
        match f.name {
            "PackNotice" => pack = Some(f.msg()),
            "ActivityTurntableDataNotice" => {
                state = f.msg::<pb::ActivityTurntableDataNotice>().activities.pop()
            }
            _ => {}
        }
    }
    Drawn {
        rsp,
        pack: pack.unwrap(),
        state: state.unwrap(),
    }
}

async fn history(c: &mut Client, activity_id: u32, page: u32) -> pb::ActivityTurntableRecordRsp {
    c.send(&pb::ActivityTurntableRecordReq { activity_id, page })
        .await;
    next_named(c, "ActivityTurntableRecordRsp").await.msg()
}

/// The first single draw has its own price; a 10-draw costs ten coins, also as the very first,
/// and leaves that price for later. A drawn part unlocks that part, nothing more of its set.
#[tokio::test]
async fn draws_are_paid_and_given() {
    let (t, first) = (running(), first());
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        give(db, pid, first.0, first.1);
        give(db, pid, t.cost.0, t.cost.1 * 11);
        stored(db, pid, t, true, |_| 1000); // The themed pieces do not run out here
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // (draws, the item paid and what is left of it, the first price still to come)
    for (times, paid, left, discount) in [
        (10, t.cost.0, t.cost.1, true),
        (1, first.0, 0, false),
        (1, t.cost.0, 0, false),
    ] {
        let d = draw(&mut c, t.activity, times).await;
        assert_eq!(d.rsp.reward_indexes.len(), times as usize);
        assert_eq!(d.rsp.rewards.len(), times as usize, "one entry a draw");
        let ids: Vec<u32> = (d.rsp.rewards.iter())
            .map(|r| r.main_item.as_ref().unwrap().item_id)
            .collect();
        let pieces: Vec<u32> = (d.rsp.reward_indexes.iter())
            .map(|i| d.state.items[i].item_id)
            .collect();
        assert_eq!(ids, pieces, "in the order drawn");
        assert_eq!(held_in(&d.pack, paid), left, "{times} draws");
        assert_eq!(d.state.single_discount, discount, "{times} draws");
        // A part drawn twice adds a dye slot instead.
        let mut parts: Vec<u32> = (d.rsp.rewards.iter())
            .filter_map(|r| r.main_item.as_ref())
            .filter(|m| matches!(m.item, Some(pb::item_info::Item::Outfit(_))))
            .map(|m| m.item_id)
            .collect();
        parts.sort_unstable();
        parts.dedup();
        let mut got: Vec<u32> = outfits(&d.pack).into_iter().map(|(id, _)| id).collect();
        got.sort_unstable();
        assert_eq!(got, parts, "{times} draws");
    }
}

/// The history: newest first, as many a page as its window shows, in seconds.
#[tokio::test]
async fn the_history_lists_the_draws_page_by_page() {
    let (t, first) = (running(), first());
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        give(db, pid, first.0, first.1);
        give(db, pid, t.cost.0, t.cost.1 * 10);
        stored(db, pid, t, true, |_| 1000);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let none = history(&mut c, t.activity, 1).await;
    assert_eq!((none.status, none.records.len()), (Status::Ok as i32, 0));
    let before = unix_now();
    let mut drawn = vec![];
    for times in [1, 10] {
        drawn.extend(draw(&mut c, t.activity, times).await.rsp.reward_indexes);
    }
    let after = unix_now();
    drawn.reverse();
    let mut listed = vec![];
    for page in 1..=3 {
        let p = history(&mut c, t.activity, page).await;
        assert_eq!((p.status, p.page), (Status::Ok as i32, page));
        assert_eq!(p.total_page, 3, "11 draws, {PAGE} a page");
        assert!(p.records.len() <= PAGE, "page {page}");
        for r in &p.records {
            assert!((before..=after).contains(&r.draw_time), "{r:?}");
            assert!(r.item_id != 0 && r.item_num > 0, "{r:?}");
        }
        listed.extend(p.records.iter().map(|r| r.index));
    }
    assert_eq!(listed, drawn);
    assert!(history(&mut c, t.activity, 4).await.records.is_empty());
    let closed = history(&mut c, 7001, 1).await;
    assert_eq!(closed.status, Status::ActivityClose as i32);
}

/// Draws recorded in milliseconds are listed in seconds like the others.
#[tokio::test]
async fn draws_recorded_in_milliseconds_are_listed_in_seconds() {
    let t = running();
    let now = unix_now();
    let (srv, players) = server_with(&["a"], |db, ps| {
        for (n, draw_time) in [(1, (now - 60) * 1000 + 999), (2, now)] {
            let draw = pb::TurntableDrawRecord {
                index: n,
                item_id: t.pieces[0].item_id,
                item_num: 1,
                draw_time,
            };
            let id = i64::from(t.activity) * 1_000_000 + i64::from(n);
            db.put_record(
                ps[0].player_id,
                System::Turntables,
                1,
                id,
                &draw.encode_to_vec(),
            )
            .unwrap();
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let times: Vec<i64> = (history(&mut c, t.activity, 1).await.records.iter())
        .map(|r| r.draw_time)
        .collect();
    assert_eq!(times, [now, now - 60]);
}

/// Without the coins of every draw asked nothing is drawn, whatever the first price would pay.
#[tokio::test]
async fn draws_without_enough_coins_are_refused() {
    let (t, first) = (running(), first());
    let (srv, players) = server_with(&["a", "b"], |db, ps| {
        give(db, ps[0].player_id, first.0, first.1);
        give(db, ps[0].player_id, t.cost.0, t.cost.1 * 10 - 1);
        give(db, ps[1].player_id, t.cost.0, t.cost.1); // The first single draw takes no coin
    })
    .await;
    for (who, times) in [(0, 10), (1, 1)] {
        let (player, token) = &players[who];
        let (mut c, frames) = login(srv.gate, player, token).await;
        let before = (held(&frames, first.0), held(&frames, t.cost.0));
        let r = ask(&mut c, t.activity, times).await;
        assert_eq!(r.status, Status::ItemNotEnough as i32, "{times} draws");
        assert!(history(&mut c, t.activity, 1).await.records.is_empty());
        drop(c);
        let (_, frames) = login(srv.gate, player, token).await;
        let after = (held(&frames, first.0), held(&frames, t.cost.0));
        assert_eq!(after, before, "nothing spent");
    }
}

/// Every gachapon's rules: the draw that wins the last themed piece ends it. A 10-draw stops
/// there and keeps its other coins, and all that is left comes with the same reply as the bonus.
#[tokio::test]
async fn the_last_themed_piece_brings_everything_left() {
    let t = running();
    let coins = 500;
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        give(db, pid, t.cost.0, t.cost.1 * coins);
        // More themed pieces than ordinary ones: the end comes with some of those left or not.
        stored(db, pid, t, false, |special| if special { 4 } else { 3 });
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let special = |index: &u32| t.pieces.iter().any(|p| p.index == *index && p.is_special);
    let mut ordinary_left = 3 * t.pieces.iter().filter(|p| !p.is_special).count();
    let (mut paid, mut left) = (0, i32::MAX);
    let last = loop {
        let r = draw(&mut c, t.activity, if left < 10 { 1 } else { 10 }).await;
        let drawn = &r.rsp.reward_indexes;
        (paid, left) = (paid + drawn.len() as i64, r.left(None));
        assert_eq!(held_in(&r.pack, t.cost.0), t.cost.1 * (coins - paid));
        if r.left(Some(true)) == 0 {
            break r;
        }
        assert_eq!(r.rsp.rewards.len(), drawn.len(), "no bonus yet");
        ordinary_left -= drawn.iter().filter(|i| !special(i)).count();
    };
    let drawn = &last.rsp.reward_indexes;
    assert!(special(drawn.last().unwrap()), "ends with a themed piece");
    ordinary_left -= drawn.iter().filter(|i| !special(i)).count();
    assert_eq!(last.left(None), 0, "nothing stays in it");
    let bonus = last.rsp.rewards.len() - drawn.len();
    assert_eq!(bonus > 0, ordinary_left > 0, "{ordinary_left} left");
    let r = ask(&mut c, t.activity, 1).await;
    assert_eq!(r.status, Status::TurntableNoRewardRemain as i32, "done");
}

/// A count past the pieces left is refused at any size, nothing spent: one more than the whole
/// gachapon, and counts of 2^31 and above, which an i32 reads as negative.
#[tokio::test]
async fn draw_counts_past_the_pieces_left_are_refused() {
    let (t, first) = (running(), first());
    let all: u32 = t.pieces.iter().map(|p| p.limit_num).sum();
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, first.0, first.1);
        give(db, ps[0].player_id, t.cost.0, t.cost.1 * 10);
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let before = (held(&frames, first.0), held(&frames, t.cost.0));
    for times in [all + 1, 1 << 31, (1 << 31) + 1, u32::MAX] {
        let r = ask(&mut c, t.activity, times).await;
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

/// With every themed piece won no draw is taken, whatever is left.
#[tokio::test]
async fn a_gachapon_that_is_done_takes_no_more_draws() {
    let t = running();
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, t.cost.0, t.cost.1 * 10);
        stored(
            db,
            ps[0].player_id,
            t,
            false,
            |special| if special { 0 } else { 5 },
        );
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    for times in [1, 10] {
        let r = ask(&mut c, t.activity, times).await;
        assert_eq!(r.status, Status::TurntableNoRewardRemain as i32);
    }
    drop(c);
    let before = held(&frames, t.cost.0);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, t.cost.0), before, "nothing spent");
}

/// Drawn to its end, a gachapon has given every piece it had, drawn or as the bonus: its whole
/// outfit unlocked and nothing else, and each stack in full.
#[tokio::test]
async fn a_gachapon_drawn_out_has_given_everything() {
    let data = game_data();
    let (t, first) = (running(), first());
    let all: u32 = t.pieces.iter().map(|p| p.limit_num).sum();
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, first.0, first.1);
        give(db, ps[0].player_id, t.cost.0, t.cost.1 * i64::from(all));
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let before = login_pack(&frames);
    let (mut unlocked, mut left) = (BTreeMap::new(), all);
    while left > 0 {
        if left < 10 {
            // More draws than pieces left: refused, nothing spent.
            let r = ask(&mut c, t.activity, 10).await;
            let want = Status::TurntableNoRewardRemain as i32;
            assert_eq!(r.status, want, "10 of {left}");
        }
        let d = draw(&mut c, t.activity, if left < 10 { 1 } else { 10 }).await;
        unlocked.extend(outfits(&d.pack));
        left = d.left(None) as u32;
    }
    let r = ask(&mut c, t.activity, 1).await;
    assert_eq!(r.status, Status::TurntableNoRewardRemain as i32, "done");
    let mut set: Vec<u32> = (t.pieces.iter())
        .map(|p| p.item_id)
        .filter(|&i| data.items.tag(i) == Some(pb::EBagItemTag::Fashion as i32))
        .collect();
    set.sort_unstable();
    assert!(!set.is_empty(), "a costume set");
    assert_eq!(unlocked.keys().copied().collect::<Vec<_>>(), set);
    assert!(unlocked.values().all(|open| open == &[0]), "{unlocked:?}");
    drop(c);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_given(t, &before, &login_pack(&frames));
}

/// Every stacked piece of `t` grew by its count times its copies.
fn assert_given(t: &Turntable, before: &pb::PackNotice, after: &pb::PackNotice) {
    let mut want: BTreeMap<u32, i64> = BTreeMap::new();
    for p in &t.pieces {
        if game_data().items.tag(p.item_id) != Some(pb::EBagItemTag::Fashion as i32) {
            *want.entry(p.item_id).or_default() += i64::from(p.item_num * p.limit_num);
        }
    }
    for (item, n) in want {
        let grew = held_in(after, item) - held_in(before, item);
        assert_eq!(grew, n, "item {item}");
    }
}
