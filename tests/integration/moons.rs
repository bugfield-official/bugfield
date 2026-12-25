//! Field moons: 5 of currency 124 per pickup, each moon once a day, listed back.

use bugfield::proto::{Status, pb};

use crate::common::{Client, enter_field, login, next_named, server};

const MOON: u32 = 11_003_100; // A moon that gives 124 x5

async fn collect(c: &mut Client, moon_id: u32) -> pb::CollectMoonRsp {
    c.send(&pb::CollectMoonReq { moon_id }).await;
    next_named(c, "CollectMoonRsp").await.msg()
}

#[tokio::test]
async fn a_moon_is_picked_up_once_a_day() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    let r = collect(&mut c, MOON).await;
    assert_eq!((r.status, r.moon_id), (Status::Ok as i32, MOON));
    let got: Vec<_> = r
        .rewards
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect();
    assert_eq!(got, [(124, 5)]);
    assert_eq!(collect(&mut c, MOON).await.status, Status::BadReq as i32);

    c.send(&pb::GetCollectMoonInfoReq { scene_id: 1 }).await;
    let info = next_named(&mut c, "GetCollectMoonInfoRsp")
        .await
        .msg::<pb::GetCollectMoonInfoRsp>();
    assert_eq!(info.collected_moon_ids, [MOON]);
}

/// Only a moon of the game pays: not a made-up number, and not a pot.
#[tokio::test]
async fn an_unknown_moon_pays_nothing() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    for id in [0, 1, 11_001_999, 11_101_001, 11_201_001, 1001] {
        let r = collect(&mut c, id).await;
        assert_eq!(r.status, Status::CfgNotFound as i32, "{id}");
        assert!(r.rewards.is_empty(), "{id}");
    }
    c.send(&pb::GetCollectMoonInfoReq { scene_id: 1 }).await;
    let info: pb::GetCollectMoonInfoRsp = next_named(&mut c, "GetCollectMoonInfoRsp").await.msg();
    assert!(info.collected_moon_ids.is_empty(), "nothing was kept");
}
