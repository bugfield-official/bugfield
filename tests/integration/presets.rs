//! Plaza presets (game::presets) with the client's requests: the two slots listed, a layout
//! saved, everything taken away, the layout applied back; the refusals of empty requests
//! (apply BAD_REQ, a name ILLEGAL_LEN).

use bugfield::proto::{MsgId, Status, pb};

use crate::common::{Client, give, login, next_named, reply_named, server_with};

const STOOL: u32 = 5_040_007; // 96 points

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn put_down(c: &mut Client) -> i64 {
    let held: pb::HandingFurnitureRsp = ask(c, &pb::HandingFurnitureReq { item_id: STOOL }).await;
    let req = pb::PlaceFurnitureReq {
        furniture_item_id: STOOL,
        furniture_id: held.furniture_id,
        ..Default::default()
    };
    let placed: pb::PlaceFurnitureRsp = ask(c, &req).await;
    assert_eq!(placed.status, Status::Ok as i32);
    held.furniture_id
}

async fn batch(c: &mut Client) -> pb::GardenFurnitureBatchUpdateNotice {
    next_named(c, "GardenFurnitureBatchUpdateNotice")
        .await
        .msg()
}

async fn pieces(c: &mut Client, scheme_id: u32) -> Vec<u32> {
    let r: pb::GardenSchemeFurnitureListRsp =
        ask(c, &pb::GardenSchemeFurnitureListReq { scheme_id }).await;
    assert_eq!((r.status, r.scheme_id), (Status::Ok as i32, scheme_id));
    r.furniture_item_id
}

#[tokio::test]
async fn a_saved_layout_comes_back_after_everything_is_taken_away() {
    let (srv, players) =
        server_with(&["owner"], |db, rows| give(db, rows[0].player_id, STOOL, 2)).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;

    let list: pb::GardenFurnitureSchemeRsp = ask(&mut c, &pb::GardenFurnitureSchemeReq {}).await;
    let mut slots: Vec<(u32, String)> = list.schemes.into_iter().collect();
    slots.sort();
    assert_eq!(
        slots,
        [(0, String::new()), (1, String::new())],
        "two, unnamed"
    );

    // Empty requests: saving slot 0 OK, applying an empty slot and no name refused.
    let saved: pb::GardenFurnitureSaveRsp =
        ask(&mut c, &pb::GardenFurnitureSaveReq::default()).await;
    assert_eq!(saved.status, Status::Ok as i32);
    let r: pb::GardenFurnitureApplySchemeRsp =
        ask(&mut c, &pb::GardenFurnitureApplySchemeReq::default()).await;
    assert_eq!(r.status, Status::BadReq as i32);
    let r: pb::GardenFurnitureSchemeSetNameRsp =
        ask(&mut c, &pb::GardenFurnitureSchemeSetNameReq::default()).await;
    assert_eq!(r.status, Status::IllegalLen as i32);
    let r: pb::GardenFurnitureSaveRsp =
        ask(&mut c, &pb::GardenFurnitureSaveReq { scheme_id: 5 }).await;
    assert_eq!(r.status, Status::BadReq as i32, "no slot 5");

    let ids = [put_down(&mut c).await, put_down(&mut c).await];
    let saved: pb::GardenFurnitureSaveRsp =
        ask(&mut c, &pb::GardenFurnitureSaveReq { scheme_id: 1 }).await;
    assert_eq!((saved.status, saved.scheme_id), (Status::Ok as i32, 1));
    let named: pb::GardenFurnitureSchemeSetNameRsp = ask(
        &mut c,
        &pb::GardenFurnitureSchemeSetNameReq {
            scheme_id: 1,
            name: "Garden party".into(),
        },
    )
    .await;
    assert_eq!((named.scheme_id, named.name.as_str()), (1, "Garden party"));
    assert_eq!(pieces(&mut c, 1).await, [STOOL, STOOL]);
    assert!(pieces(&mut c, 7).await.is_empty(), "any slot is answered");

    c.send(&pb::GardenFurnitureRemoveAllReq {}).await;
    let cleared = batch(&mut c).await;
    assert_eq!(
        (cleared.player_id, cleared.new_furniture_list.len()),
        (row.player_id, 0)
    );
    let r: pb::GardenFurnitureRemoveAllRsp = reply_named(&mut c, "GardenFurnitureRemoveAllRsp")
        .await
        .msg();
    assert_eq!(r.status, Status::Ok as i32, "the notice, then the reply");
    let info: pb::GetGardenInfoRsp = ask(&mut c, &pb::GetGardenInfoReq {}).await;
    assert_eq!(info.garden_info.unwrap().furniture_num, 0);
    let main: pb::PlayerMainDataRsp = ask(&mut c, &pb::PlayerMainDataReq {}).await;
    assert_eq!(main.furniture_item_info, [], "nothing stands there");

    c.send(&pb::GardenFurnitureApplySchemeReq { scheme_id: 1 })
        .await;
    let laid = batch(&mut c).await;
    let mut back: Vec<i64> = laid
        .new_furniture_list
        .iter()
        .map(|p| p.furniture_id)
        .collect();
    back.sort();
    assert_eq!((back, laid.furniture_point_num), (ids.to_vec(), 192));
    let r: pb::GardenFurnitureApplySchemeRsp = reply_named(&mut c, "GardenFurnitureApplySchemeRsp")
        .await
        .msg();
    assert_eq!(r.status, Status::Ok as i32);
    let info: pb::GetGardenInfoRsp = ask(&mut c, &pb::GetGardenInfoReq {}).await;
    assert_eq!(info.garden_info.unwrap().furniture_num, 192);
    let main: pb::PlayerMainDataRsp = ask(&mut c, &pb::PlayerMainDataReq {}).await;
    let standing: i64 = main.furniture_item_info.iter().map(|i| i.num).sum();
    assert_eq!(standing, 2, "both are back");

    let list: pb::GardenFurnitureSchemeRsp = ask(&mut c, &pb::GardenFurnitureSchemeReq {}).await;
    assert_eq!(list.schemes[&1], "Garden party");
}

/// A plaza one piece over its limit (the last piece crossed it) saved, cleared and laid out
/// again.
#[tokio::test]
async fn a_layout_over_the_limit_by_its_last_piece_comes_back() {
    const BIG: u32 = 5_043_032; // 10806 points
    let (srv, players) =
        server_with(&["owner"], |db, rows| give(db, rows[0].player_id, BIG, 5)).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    for _ in 0..5 {
        let held: pb::HandingFurnitureRsp =
            ask(&mut c, &pb::HandingFurnitureReq { item_id: BIG }).await;
        let req = pb::PlaceFurnitureReq {
            furniture_item_id: BIG,
            furniture_id: held.furniture_id,
            ..Default::default()
        };
        let placed: pb::PlaceFurnitureRsp = ask(&mut c, &req).await;
        assert_eq!(placed.status, Status::Ok as i32);
    }
    let saved: pb::GardenFurnitureSaveRsp =
        ask(&mut c, &pb::GardenFurnitureSaveReq { scheme_id: 0 }).await;
    assert_eq!(saved.status, Status::Ok as i32);
    c.send(&pb::GardenFurnitureRemoveAllReq {}).await;
    batch(&mut c).await;
    let _: pb::GardenFurnitureRemoveAllRsp = reply_named(&mut c, "GardenFurnitureRemoveAllRsp")
        .await
        .msg();

    c.send(&pb::GardenFurnitureApplySchemeReq { scheme_id: 0 })
        .await;
    let laid = batch(&mut c).await;
    assert_eq!(
        (laid.new_furniture_list.len(), laid.furniture_point_num),
        (5, 54_030)
    );
    let r: pb::GardenFurnitureApplySchemeRsp = reply_named(&mut c, "GardenFurnitureApplySchemeRsp")
        .await
        .msg();
    assert_eq!(r.status, Status::Ok as i32);
}

/// A preset's name is 1 to NAME_MAX (64) characters, counted as characters; a longer one is
/// ILLEGAL_LEN and the name stays.
#[tokio::test]
async fn a_preset_name_is_at_most_64_characters() {
    use bugfield::game::presets::NAME_MAX;
    let (srv, players) = server_with(&["owner"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    async fn name(c: &mut Client, name: &str) -> pb::GardenFurnitureSchemeSetNameRsp {
        let req = pb::GardenFurnitureSchemeSetNameReq {
            scheme_id: 1,
            name: name.into(),
        };
        ask(c, &req).await
    }
    async fn shown(c: &mut Client) -> String {
        let list: pb::GardenFurnitureSchemeRsp = ask(c, &pb::GardenFurnitureSchemeReq {}).await;
        list.schemes[&1].clone()
    }
    for kept in ["x".repeat(NAME_MAX), "庭".repeat(NAME_MAX)] {
        let r = name(&mut c, &kept).await;
        assert_eq!(
            (r.status, r.name.as_str()),
            (Status::Ok as i32, kept.as_str())
        );
        assert_eq!(shown(&mut c).await, kept);
    }
    for long in ["x".repeat(NAME_MAX + 1), "庭".repeat(NAME_MAX + 1)] {
        let r = name(&mut c, &long).await;
        assert_eq!(
            r.status,
            Status::IllegalLen as i32,
            "{} characters",
            NAME_MAX + 1
        );
    }
    assert_eq!(shown(&mut c).await, "庭".repeat(NAME_MAX), "unchanged");
}
