//! The wishing trees' boxes (game::bless_trees), on the tree running when the test runs (the
//! tables date every tree; 118 runs 11-18..12-15, 119-121 until 2027-02-13) and on one that
//! closed.

use bugfield::gamedata::bless_trees::{Tree, TreeBox};
use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};

use crate::common::{Client, Frame, game_data, give, held, login, reply_named, server_with};

const OK: i32 = Status::Ok as i32;

/// The tree running now, its boxes in an order where each comes after the one it needs.
pub fn running() -> (&'static Tree, Vec<TreeBox>) {
    let now = unix_now();
    let tree = (game_data().bless_trees.open_at(now))
        .next()
        .expect("a wishing tree running now (the tables' last ends 2027-02-13)");
    let mut order: Vec<TreeBox> = vec![];
    while order.len() < tree.boxes.len() {
        let mut next: Vec<TreeBox> = (tree.boxes.values())
            .filter(|b| !order.iter().any(|o| o.id == b.id))
            .filter(|b| b.needs.is_none_or(|n| order.iter().any(|o| o.id == n)))
            .copied()
            .collect();
        assert!(!next.is_empty(), "tree {}: a box out of reach", tree.id);
        next.sort_by_key(|b| b.id);
        order.extend(next);
    }
    (tree, order)
}

/// A tree that closed already.
fn closed() -> &'static Tree {
    let now = unix_now();
    (game_data().bless_trees.trees.values())
        .find(|t| t.closes.is_some_and(|c| c < now))
        .unwrap()
}

pub async fn open(c: &mut Client, tree: u32, b: u32) -> pb::BlessTreeUnlockRsp {
    c.send(&pb::BlessTreeUnlockReq {
        def_id: tree,
        tree_id: b,
    })
    .await;
    reply_named(c, "BlessTreeUnlockRsp").await.msg()
}

async fn opened(c: &mut Client, tree: u32) -> Vec<u32> {
    c.send(&pb::BlessTreeReq { def_id: tree }).await;
    let r: pb::BlessTreeRsp = reply_named(c, "BlessTreeRsp").await.msg();
    assert_eq!((r.status, r.def_id), (OK, tree));
    r.tress.map(|t| t.tree_ids).unwrap_or_default()
}

/// The login's BlessTreeNotice: tree -> boxes opened, right before the day's gift count.
fn at_login(frames: &[Frame]) -> std::collections::HashMap<u32, Vec<u32>> {
    let i = (frames.iter())
        .position(|f| f.name == "BlessTreeNotice")
        .expect("BlessTreeNotice at login");
    assert_eq!(
        frames[i + 1].name,
        "IntimacyGiftDayCountNotice",
        "its place in the login"
    );
    let n: pb::BlessTreeNotice = frames[i].msg();
    assert_eq!(n.status, OK);
    n.tress.into_iter().map(|(k, v)| (k, v.tree_ids)).collect()
}

/// Every box of the running tree, each after the one it needs: each spends its cost and gives
/// its reward (the reply lists it), the tree lists the boxes opened, the login tells them, and
/// what is left of the cost item is the start less every cost.
#[tokio::test]
async fn every_box_of_the_running_tree_opens_in_order() {
    let (tree, order) = running();
    let cost_item = order[0].cost.0;
    let total: i64 = order
        .iter()
        .filter(|b| b.cost.0 == cost_item)
        .map(|b| b.cost.1)
        .sum();
    let (srv, players) = server_with(&["a"], |db, p| {
        give(db, p[0].player_id, cost_item, total + 7);
        for b in order.iter().filter(|b| b.cost.0 != cost_item) {
            give(db, p[0].player_id, b.cost.0, b.cost.1);
        }
    })
    .await;
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(at_login(&frames).is_empty(), "nothing opened yet");
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(opened(&mut c, tree.id).await.is_empty());
    for (i, b) in order.iter().enumerate() {
        let r = open(&mut c, tree.id, b.id).await;
        assert_eq!(
            (r.status, r.def_id, r.tree_id),
            (OK, tree.id, b.id),
            "box {}",
            b.id
        );
        let got: Vec<u32> = (r.rewards.iter())
            .filter_map(|d| d.main_item.as_ref())
            .map(|m| m.item_id)
            .collect();
        assert!(
            got.contains(&b.reward.0),
            "box {}: reward {:?} in {got:?}",
            b.id,
            b.reward
        );
        let ids: Vec<u32> = order[..=i].iter().map(|b| b.id).collect();
        assert_eq!(opened(&mut c, tree.id).await, ids, "after box {}", b.id);
    }
    drop(c);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let ids: Vec<u32> = order.iter().map(|b| b.id).collect();
    assert_eq!(
        at_login(&frames).get(&tree.id),
        Some(&ids),
        "the login tells them"
    );
    let rewarded_in_kind: i64 = (order.iter())
        .filter(|b| b.reward.0 == cost_item)
        .map(|b| b.reward.1)
        .sum();
    assert_eq!(
        held(&frames, cost_item),
        7 + rewarded_in_kind,
        "every cost paid once"
    );
}

/// The first box with exactly its cost opens and leaves none; with one less it is refused
/// (ITEM_NOT_ENOUGH) and nothing changes, also after logging in again.
#[tokio::test]
async fn a_box_needs_its_whole_cost() {
    let (tree, order) = running();
    let first = order[0];
    let (item, cost) = first.cost;
    let (srv, players) = server_with(&["short", "exact"], |db, p| {
        give(db, p[0].player_id, item, cost - 1);
        give(db, p[1].player_id, item, cost);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = open(&mut c, tree.id, first.id).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32);
    assert!(r.rewards.is_empty());
    drop(c);
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, item), cost - 1, "nothing spent");
    assert!(opened(&mut c, tree.id).await.is_empty(), "not opened");

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(open(&mut c, tree.id, first.id).await.status, OK);
    drop(c);
    let (_, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    let back = if first.reward.0 == item {
        first.reward.1
    } else {
        0
    };
    assert_eq!(held(&frames, item), back, "all of it spent");
}

/// Refusals, each changing nothing: a box whose box before it is not open
/// (PLAYER_BLESS_NEED_NODE), a box opened already (PLAYER_BLESS_TREE_EXIST), no such tree, no
/// such box and the empty request (CFG_NOT_FOUND), and a tree no longer running.
#[tokio::test]
async fn refused_boxes_change_nothing() {
    let (tree, order) = running();
    let first = order[0];
    let second = *order.iter().find(|b| b.needs == Some(first.id)).unwrap();
    let past = closed();
    let past_first = *past.boxes.values().find(|b| b.needs.is_none()).unwrap();
    let plenty = 10_000;
    // Give sets a count: plenty of each cost item, once even when one item pays both.
    let (srv, players) = server_with(&["a"], |db, p| {
        give(db, p[0].player_id, first.cost.0, plenty);
        if past_first.cost.0 != first.cost.0 {
            give(db, p[0].player_id, past_first.cost.0, plenty);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let status = async |c: &mut Client, t, b| open(c, t, b).await.status;
    assert_eq!(
        status(&mut c, tree.id, second.id).await,
        Status::PlayerBlessNeedNode as i32,
        "its box before is closed"
    );
    assert_eq!(status(&mut c, tree.id, first.id).await, OK);
    assert_eq!(
        status(&mut c, tree.id, first.id).await,
        Status::PlayerBlessTreeExist as i32,
        "open already"
    );
    let not_found = Status::CfgNotFound as i32;
    assert_eq!(
        status(&mut c, 999_999, first.id).await,
        not_found,
        "no such tree"
    );
    assert_eq!(status(&mut c, tree.id, 999).await, not_found, "no such box");
    assert_eq!(status(&mut c, 0, 0).await, not_found, "an empty request");
    assert_ne!(
        status(&mut c, past.id, past_first.id).await,
        OK,
        "tree {} closed",
        past.id
    );
    assert_eq!(
        opened(&mut c, tree.id).await,
        [first.id],
        "only the first opened"
    );
    assert!(
        opened(&mut c, past.id).await.is_empty(),
        "nothing in the closed tree"
    );
    drop(c);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let back = if first.reward.0 == first.cost.0 {
        first.reward.1
    } else {
        0
    };
    assert_eq!(
        held(&frames, first.cost.0),
        plenty - first.cost.1 + back,
        "one cost paid"
    );
    assert_eq!(at_login(&frames).len(), 1, "one tree with boxes");
}

/// BlessTreeReq answers OK even for the empty request or a tree never touched, with no
/// boxes.
#[tokio::test]
async fn asking_for_an_untouched_tree_lists_nothing() {
    let (tree, _) = running();
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(opened(&mut c, 0).await.is_empty(), "an empty request");
    assert!(opened(&mut c, tree.id).await.is_empty());
    assert!(opened(&mut c, 999_999).await.is_empty(), "no such tree");
}
