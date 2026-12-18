use bugfield::proto::Status;
use bugfield::proto::pb::{self, item_info::Item};

use crate::common::{OUTFIT, login, login_pack, server};

#[tokio::test]
async fn login_bag_leaves_out_battle_equipment_nobody_wears() {
    let (srv, players) = server(&["a"]).await;
    let (_c, notices) = login(srv.gate, &players[0].0, &players[0].1).await;
    let pack = login_pack(&notices);
    let ids: Vec<u32> = pack
        .items
        .iter()
        .map(|i| i.main_item.as_ref().unwrap().item_id)
        .collect();
    assert!(ids.contains(&OUTFIT));
    let kinds = pack
        .items
        .iter()
        .filter_map(|i| i.main_item.as_ref()?.item.as_ref());
    assert!(
        !kinds.clone().any(|k| matches!(k, Item::Armor(_))),
        "armor is paged"
    );
    assert_eq!(
        kinds.filter(|k| matches!(k, Item::Weapon(_))).count(),
        1,
        "only the gathering tool"
    );
}

#[tokio::test]
async fn armor_pages() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::GetArmorReq {
        start_index: 1,
        end_index: 3,
        ..Default::default()
    })
    .await;
    let rsp = c.recv_one().await.msg::<pb::GetArmorRsp>();
    assert_eq!((rsp.total_num, rsp.end_index), (5, 3));
    assert_eq!(
        rsp.armors.iter().map(|a| a.instance_id).collect::<Vec<_>>(),
        vec![101, 102]
    );
}

/// A stack stops at STACK_MAX, the most the client counts (Int32): a gain past it adds only
/// what fits, the reply lists only that, and a gain to a full stack lists nothing. Shown with
/// the handbook's 1000 gold for finding a place.
#[tokio::test]
async fn a_stack_stops_at_the_most_the_client_counts() {
    use bugfield::game::inventory::STACK_MAX;
    const GOLD: u32 = 101;
    let (srv, players) = crate::common::server_with(&["a"], |db, p| {
        crate::common::give(db, p[0].player_id, GOLD, STACK_MAX - 300);
    })
    .await;
    let (mut c, _) = crate::common::login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    crate::common::next_named(&mut c, "SceneDataNotice").await;
    let mut claim = async |flag_id| {
        c.send(&pb::ManualFlagUnlockReq { flag_id }).await;
        crate::common::reply_named(&mut c, "ManualFlagUnlockRsp").await;
        c.send(&pb::ManualFlagRewardReq { flag_id }).await;
        let r = crate::common::reply_named(&mut c, "ManualFlagRewardRsp")
            .await
            .msg::<pb::ManualFlagRewardRsp>();
        assert_eq!(r.status, Status::Ok as i32, "flag {flag_id}");
        let pack = crate::common::next_named(&mut c, "PackNotice")
            .await
            .msg::<pb::PackNotice>();
        let listed = pb::PackNotice {
            items: r.items,
            ..Default::default()
        };
        (
            crate::common::held_in(&listed, GOLD),
            crate::common::held_in(&pack, GOLD),
        )
    };
    assert_eq!(claim(15101).await, (300, STACK_MAX), "300 of the 1000 fit");
    assert_eq!(
        claim(15006).await,
        (0, STACK_MAX),
        "a full stack takes none"
    );
}
