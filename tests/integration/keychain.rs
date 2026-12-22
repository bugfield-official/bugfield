use bugfield::proto::{Status, pb};

use crate::common::{login, login_pack, next_named, server};

fn totals(p: &pb::PackNotice) -> Vec<(u32, i64)> {
    p.items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => (i.item_id, b.num),
            _ => (i.item_id, -1),
        })
        .collect()
}

#[tokio::test]
async fn the_keychain_gives_items_then_waits() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let now = bugfield::log::unix_now();

    c.send(&pb::SupplyBoxInfoReq::default()).await;
    let info = next_named(&mut c, "SupplyBoxInfoRsp")
        .await
        .msg::<pb::SupplyBoxInfoRsp>();
    assert!(
        info.next_reward_time <= now + 1,
        "a new player's keychain is ready"
    );

    // A claim: the items in the reply, then a PackNotice with the new totals.
    c.send(&pb::SupplyBoxRewardReq::default()).await;
    let got = c.recv(2).await;
    let rsp = got[0].msg::<pb::SupplyBoxRewardRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    let next = rsp.next_reward_time;
    assert!(
        (now + 600 - 1..=now + 1800 + 1).contains(&next),
        "10-30 minutes on"
    );
    let gained: Vec<(u32, i64)> = rsp
        .items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => (i.item_id, b.num),
            _ => panic!("a stack"),
        })
        .collect();
    assert!(!gained.is_empty());
    let pack = got[1].msg::<pb::PackNotice>();
    assert_eq!(totals(&pack), gained, "the player had none: totals = gains");

    // Too early: OK, the same time, nothing.
    c.send(&pb::SupplyBoxRewardReq::default()).await;
    let early = next_named(&mut c, "SupplyBoxRewardRsp")
        .await
        .msg::<pb::SupplyBoxRewardRsp>();
    assert_eq!(
        (early.status, early.next_reward_time),
        (Status::Ok as i32, next)
    );
    assert!(early.items.is_empty());
    assert!(c.silent(300).await, "no PackNotice when nothing changed");

    // After a new login: the items are in the bag, the keychain still waits.
    drop(c);
    let (mut c, notices) = login(srv.gate, p, token).await;
    let pack = login_pack(&notices);
    let have: Vec<(u32, i64)> = totals(&pack)
        .into_iter()
        .filter(|(id, _)| gained.iter().any(|(g, _)| g == id))
        .collect();
    assert_eq!(have.len(), gained.len());
    for (id, n) in &gained {
        assert!(have.contains(&(*id, *n)), "item {id} x{n} kept: {have:?}");
    }
    c.send(&pb::SupplyBoxInfoReq::default()).await;
    let info = next_named(&mut c, "SupplyBoxInfoRsp")
        .await
        .msg::<pb::SupplyBoxInfoRsp>();
    assert_eq!(info.next_reward_time, next);
}
