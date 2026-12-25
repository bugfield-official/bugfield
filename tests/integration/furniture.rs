//! Decorating plazas (game::furniture), with the client's requests (item 5040007 taken, put down
//! at (2193, 0, 440) turned 31749, taken up, put back): the owner's pieces are kept and
//! count against the plaza's points, a visitor puts down one piece until they leave.

use bugfield::game::life::SKILLS;
use bugfield::log::unix_now;
use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow, System};

use crate::common::{
    Client, SECOND, enter_field, give, give_badges, login, next_named, reply_named, server_with,
};

const STOOL: u32 = 5_040_007; // 96 points
const BIG: u32 = 5_043_032; // 10806 points, the most of any furniture
const MID: u32 = 5_044_104; // 968 points

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn take(c: &mut Client, item_id: u32) -> pb::HandingFurnitureRsp {
    ask(c, &pb::HandingFurnitureReq { item_id }).await
}

fn put_down(furniture_id: i64, furniture_item_id: u32) -> pb::PlaceFurnitureReq {
    pb::PlaceFurnitureReq {
        furniture_item_id,
        pos: Some(pb::Vector3 {
            x: 2193,
            z: 440,
            ..Default::default()
        }),
        rot: Some(pb::Vector3 {
            y: 31749,
            ..Default::default()
        }),
        furniture_id,
        ..Default::default()
    }
}

/// Put the held piece down: everyone there is told first, then the reply.
async fn place(c: &mut Client, id: i64, item: u32) -> pb::PlaceFurnitureRsp {
    c.send(&put_down(id, item)).await;
    reply_named(c, "PlaceFurnitureRsp").await.msg()
}

async fn take_up(c: &mut Client, furniture_id: i64) -> i32 {
    let req = pb::TakeOutFurnitureReq {
        furniture_id,
        is_put_in_package: false,
    };
    ask::<_, pb::TakeOutFurnitureRsp>(c, &req).await.status
}

async fn put_back(c: &mut Client, furniture_id: i64) -> i32 {
    let req = pb::TakeOutHandingFurnitureReq { furniture_id };
    ask::<_, pb::TakeOutHandingFurnitureRsp>(c, &req)
        .await
        .status
}

async fn garden_info(c: &mut Client) -> pb::GardenBaseInfo {
    let r: pb::GetGardenInfoRsp = ask(c, &pb::GetGardenInfoReq {}).await;
    r.garden_info.unwrap()
}

/// Into `owner`'s plaza: the garden its scene data shows.
async fn visit(c: &mut Client, owner: &PlayerRow) -> pb::SceneGardenData {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: owner.label,
        ..Default::default()
    })
    .await;
    let data = next_named(c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    data.scene_garden_data.unwrap_or_default()
}

#[tokio::test]
async fn the_owner_puts_furniture_down_takes_it_up_and_puts_it_back() {
    let (srv, players) =
        server_with(&["owner"], |db, rows| give(db, rows[0].player_id, STOOL, 1)).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;

    assert_eq!(
        take(&mut c, 0).await.status,
        Status::BadReq as i32,
        "none named"
    );
    assert_eq!(take(&mut c, 2050).await.status, Status::CfgNotFound as i32);
    assert_eq!(take(&mut c, BIG).await.status, Status::ItemNotEnough as i32);
    let held = take(&mut c, STOOL).await;
    assert_eq!(held.status, Status::Ok as i32);
    let id = held.furniture_id;
    assert_eq!(
        id,
        (i64::from(row.player_id) << 31) | 1,
        "player id << 31 | count"
    );
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::CantHandingMore as i32
    );

    c.send(&put_down(id, STOOL)).await;
    let told = next_named(&mut c, "SceneGardenFurnitureUpdateNotice")
        .await
        .msg::<pb::SceneGardenFurnitureUpdateNotice>()
        .furniture_info
        .unwrap();
    let rsp = reply_named(&mut c, "PlaceFurnitureRsp")
        .await
        .msg::<pb::PlaceFurnitureRsp>();
    assert_eq!(
        rsp.status,
        Status::Ok as i32,
        "the notice first, then the reply"
    );
    let placed = rsp.furniture_details_info.unwrap();
    assert_eq!(placed, told);
    assert_eq!(
        (
            placed.furniture_id,
            placed.furniture_item_id,
            placed.pos.unwrap().x
        ),
        (id, STOOL, 2193)
    );
    let info = garden_info(&mut c).await;
    assert_eq!((info.furniture_num, info.furniture_limit_num), (96, 50_000));
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::ItemNotEnough as i32,
        "the one stool is down"
    );

    // Taken up and moved, then up and back into the bag.
    assert_eq!(take_up(&mut c, 99).await, Status::FurnitureNotExist as i32);
    assert_eq!(take_up(&mut c, id).await, Status::Ok as i32);
    assert_eq!(garden_info(&mut c).await.furniture_num, 0);
    assert_eq!(place(&mut c, id, STOOL).await.status, Status::Ok as i32);
    assert_eq!(take_up(&mut c, id).await, Status::Ok as i32);
    assert_eq!(put_back(&mut c, id).await, Status::Ok as i32);
    let gone = next_named(&mut c, "SceneGardenFurnitureRemoveNotice")
        .await
        .msg::<pb::SceneGardenFurnitureRemoveNotice>();
    assert_eq!((gone.furniture_id, gone.item_id), (id, STOOL));
    assert_eq!(put_back(&mut c, id).await, Status::FurnitureNotExist as i32);
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::Ok as i32,
        "back in the bag"
    );
}

/// Put a piece of the item down in the player's own plaza: its id.
async fn put(c: &mut Client, item: u32) -> i64 {
    let held = take(c, item).await;
    assert_eq!(held.status, Status::Ok as i32, "{item} taken");
    let placed = place(c, held.furniture_id, item).await;
    assert_eq!(placed.status, Status::Ok as i32, "{item} put down");
    held.furniture_id
}

#[tokio::test]
async fn the_owners_furniture_goes_down_while_the_plaza_is_under_its_limit() {
    let (srv, players) = server_with(&["owner"], |db, rows| {
        give(db, rows[0].player_id, BIG, 6);
        give(db, rows[0].player_id, MID, 7);
        give(db, rows[0].player_id, STOOL, 1);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let points = async |c: &mut Client| garden_info(c).await.furniture_num;

    // 4 x 10806 + 7 x 968 = exactly the 50000 limit.
    let mut placed = Vec::new();
    for _ in 0..4 {
        placed.push(put(&mut c, BIG).await);
    }
    for _ in 0..7 {
        placed.push(put(&mut c, MID).await);
    }
    assert_eq!(points(&mut c).await, 50_000);
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::FurnitureNumLimit as i32,
        "at the limit nothing more is taken"
    );

    // Taken up below the limit again: back down, up and into the bag.
    let mid = placed.pop().unwrap();
    assert_eq!(take_up(&mut c, mid).await, Status::Ok as i32);
    assert_eq!(points(&mut c).await, 49_032);
    assert_eq!(place(&mut c, mid, MID).await.status, Status::Ok as i32);
    assert_eq!(take_up(&mut c, mid).await, Status::Ok as i32);
    assert_eq!(put_back(&mut c, mid).await, Status::Ok as i32);

    // Under it by 968, a 10806 piece still goes down: the plaza ends over its limit.
    placed.push(put(&mut c, BIG).await);
    assert_eq!(points(&mut c).await, 59_838);
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::FurnitureNumLimit as i32,
        "over the limit nothing more is taken"
    );

    // Over it, a piece taken up that leaves the plaza at or over its limit can't go down again.
    let small = placed[4];
    assert_eq!(take_up(&mut c, small).await, Status::Ok as i32);
    assert_eq!(points(&mut c).await, 58_870);
    assert_eq!(
        place(&mut c, small, MID).await.status,
        Status::FurnitureNumLimit as i32
    );
    assert_eq!(points(&mut c).await, 58_870, "nothing put down");
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::CantHandingMore as i32,
        "the refused piece is still held"
    );
    assert_eq!(put_back(&mut c, small).await, Status::Ok as i32);
    placed.remove(4);

    // A big piece taken up brings it under: down again.
    let big = placed[0];
    assert_eq!(take_up(&mut c, big).await, Status::Ok as i32);
    assert_eq!(points(&mut c).await, 48_064);
    assert_eq!(place(&mut c, big, BIG).await.status, Status::Ok as i32);
    assert_eq!(points(&mut c).await, 58_870);

    drop(c);
    let (mut c, _) = login(srv.gate, row, token).await;
    let garden = visit(&mut c, row).await;
    let mut kept: Vec<i64> = garden.garden_furniture_info_map.into_keys().collect();
    kept.sort();
    placed.sort();
    assert_eq!(kept, placed, "kept over a new login");
    assert_eq!(garden.furniture_current_point_num, 58_870);
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::FurnitureNumLimit as i32,
        "still over after a new login"
    );
}

#[tokio::test]
async fn a_visitor_puts_down_one_piece_until_they_leave() {
    let (srv, players) = server_with(&["owner", "visitor", "late"], |db, rows| {
        give(db, rows[1].player_id, STOOL, 2);
    })
    .await;
    let (owner_row, owner_token) = &players[0];
    let (mut owner, _) = login(srv.gate, owner_row, owner_token).await;
    let (mut visitor, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    visit(&mut visitor, owner_row).await;

    let id = take(&mut visitor, STOOL).await.furniture_id;
    assert_eq!(
        place(&mut visitor, id, STOOL).await.status,
        Status::Ok as i32
    );
    let seen = next_named(&mut owner, "SceneGardenFurnitureUpdateNotice")
        .await
        .msg::<pb::SceneGardenFurnitureUpdateNotice>();
    assert_eq!(
        seen.furniture_info.unwrap().furniture_id,
        id,
        "the owner sees it"
    );
    assert_eq!(
        take(&mut visitor, STOOL).await.status,
        Status::CantRepeatedPlacedInOtherChannel as i32
    );
    assert_eq!(
        garden_info(&mut owner).await.furniture_num,
        0,
        "not the owner's furniture"
    );

    let (mut late, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    let garden = visit(&mut late, owner_row).await;
    let lent = &garden.other_player_furniture_info_map[&id];
    assert_eq!(lent.player_id, players[1].0.player_id);
    assert_eq!(garden.furniture_current_point_num, 96);

    // Leaving takes it away.
    drop(visitor);
    for c in [&mut owner, &mut late] {
        let gone = next_named(c, "SceneGardenFurnitureRemoveNotice")
            .await
            .msg::<pb::SceneGardenFurnitureRemoveNotice>();
        assert_eq!((gone.furniture_id, gone.item_id), (id, STOOL));
    }
    let garden = visit(&mut late, owner_row).await;
    assert!(garden.other_player_furniture_info_map.is_empty());
}

/// What main data says stands in the player's own plaza: each item and how many, by item.
async fn standing(c: &mut Client) -> Vec<(u32, i64)> {
    let main: pb::PlayerMainDataRsp = ask(c, &pb::PlayerMainDataReq {}).await;
    (main.furniture_item_info.iter())
        .map(|i| (i.item_id, i.num))
        .collect()
}

/// The client counts on from main data's numbers, so the list of furniture shows what is left.
#[tokio::test]
async fn main_data_says_how_many_of_each_stand_in_the_own_plaza() {
    let (srv, players) = server_with(&["owner", "friend"], |db, rows| {
        for row in rows {
            give(db, row.player_id, STOOL, 5);
            give(db, row.player_id, MID, 1);
        }
        // An old number kept with the profile is not what stands there.
        let old = pb::PlayerMainDataRsp {
            furniture_item_info: vec![pb::BaseItem {
                item_id: BIG,
                num: 7,
            }],
            ..Default::default()
        };
        db.set_profile(rows[0].player_id, &old.encode_to_vec())
            .unwrap();
    })
    .await;
    let (owner_row, token) = &players[0];
    let (mut owner, _) = login(srv.gate, owner_row, token).await;
    assert_eq!(standing(&mut owner).await, [], "nothing put down yet");

    let first = put(&mut owner, STOOL).await;
    put(&mut owner, MID).await;
    let second = put(&mut owner, STOOL).await;
    assert_eq!(standing(&mut owner).await, [(STOOL, 2), (MID, 1)]);

    // Taken up and back into the bag.
    assert_eq!(take_up(&mut owner, first).await, Status::Ok as i32);
    assert_eq!(put_back(&mut owner, first).await, Status::Ok as i32);
    assert_eq!(standing(&mut owner).await, [(STOOL, 1), (MID, 1)]);
    // In the hands at a new login: it is back in the bag, and can be taken again.
    let third = put(&mut owner, STOOL).await;
    assert_eq!(take_up(&mut owner, third).await, Status::Ok as i32);
    assert_eq!(standing(&mut owner).await, [(STOOL, 1), (MID, 1)]);
    // Straight into the bag.
    let away = pb::TakeOutFurnitureReq {
        furniture_id: second,
        is_put_in_package: true,
    };
    let r: pb::TakeOutFurnitureRsp = ask(&mut owner, &away).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(standing(&mut owner).await, [(MID, 1)], "no stool is left");

    // A piece in another's plaza counts for neither of them.
    let (mut friend, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    visit(&mut friend, owner_row).await;
    put(&mut friend, STOOL).await;
    assert_eq!(standing(&mut owner).await, [(MID, 1)], "a friend's stool");
    assert_eq!(standing(&mut friend).await, [], "their own plaza is empty");

    // The same at the next login.
    put(&mut owner, STOOL).await;
    drop(owner);
    let (mut owner, _) = login(srv.gate, owner_row, token).await;
    assert_eq!(standing(&mut owner).await, [(STOOL, 1), (MID, 1)]);
}

/// Taking furniture away stands up whoever sits on it and recalls the characters placed on it.
#[tokio::test]
async fn taking_furniture_away_clears_its_seats() {
    let (srv, players) = server_with(&["owner", "guest"], |db, rows| {
        give(db, rows[0].player_id, STOOL, 2);
        give_badges(db, rows[0].player_id);
    })
    .await;
    let (owner_row, owner_token) = &players[0];
    let (mut owner, _) = login(srv.gate, owner_row, owner_token).await;
    let sofa = take(&mut owner, STOOL).await.furniture_id;
    place(&mut owner, sofa, STOOL).await;
    let r: pb::GardenPlaceCharacterRsp = ask(
        &mut owner,
        &pb::GardenPlaceCharacterReq {
            character_id: SECOND,
            furniture_id: -sofa,
            seat_id: 2,
            is_remove: false,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    let (mut guest, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    visit(&mut guest, owner_row).await;
    let sat: pb::SceneSitChairRsp = ask(
        &mut guest,
        &pb::SceneSitChairReq {
            chair_id: -sofa,
            seat_id: 1,
            is_sit: true,
        },
    )
    .await;
    assert_eq!(sat.status, Status::Ok as i32);

    assert_eq!(take_up(&mut owner, sofa).await, Status::Ok as i32);
    let stood = next_named(&mut guest, "SceneSitChairRsp")
        .await
        .msg::<pb::SceneSitChairRsp>();
    assert_eq!(
        (stood.player_id, stood.chair_id, stood.is_sit),
        (players[1].0.player_id, -sofa, false)
    );
    let recalled = next_named(&mut guest, "GardenPlaceCharacterNotice")
        .await
        .msg::<pb::GardenPlaceCharacterNotice>();
    assert_eq!(recalled.remove_character_id, SECOND);
    let main = ask::<_, pb::PlayerMainDataRsp>(&mut owner, &pb::PlayerMainDataReq {}).await;
    assert!(main.placed_characters.is_empty());
}

/// Ornaments on the Zouchuan Hot Pot Stand (room decor 5050998, spots 1-4): kept in the plaza,
/// shown to visitors; an empty request refused.
#[tokio::test]
async fn room_decor_takes_ornaments_at_its_spots() {
    const STAND: u32 = 5_050_998;
    const BOW: u32 = 5_052_001;
    let (srv, players) = server_with(&["owner", "guest"], |db, rows| {
        give(db, rows[0].player_id, BOW, 1)
    })
    .await;
    let (owner_row, owner_token) = &players[0];
    let (mut owner, _) = login(srv.gate, owner_row, owner_token).await;
    let decor = |pos_id, item_id| pb::SetRoomDecorReq {
        decor_list: vec![pb::RoomDecorData {
            decor_id: STAND,
            pos_id,
            item_id,
        }],
    };
    let set = |r: pb::SetRoomDecorRsp| r.status;
    assert_eq!(
        set(ask(&mut owner, &pb::SetRoomDecorReq::default()).await),
        Status::BadReq as i32,
        "an empty request"
    );
    assert_eq!(
        set(ask(&mut owner, &decor(9, BOW)).await),
        Status::CfgNotFound as i32
    );
    assert_eq!(
        set(ask(&mut owner, &decor(1, 5_052_002)).await),
        Status::ItemNotEnough as i32
    );
    assert_eq!(
        set(ask(&mut owner, &decor(1, BOW)).await),
        Status::Ok as i32
    );

    let (mut guest, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    guest
        .send(&pb::ChangeSceneChannelReq {
            scene_id: 9999,
            channel_label: owner_row.label,
            ..Default::default()
        })
        .await;
    let data = next_named(&mut guest, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let shown: Vec<(u32, u32, u32)> = (data.room_decor_list.iter())
        .map(|d| (d.decor_id, d.pos_id, d.item_id))
        .collect();
    assert_eq!(shown, [(STAND, 1, BOW)]);
}

/// The Making skill that raises the plaza's limit (10000 a level).
const MORE_ROOM: u32 = 34_200;

/// The player's Making skill MORE_ROOM at `lv`, its study of that level still running if
/// `studying`.
fn more_room(db: &Db, pid: u32, lv: u32, studying: bool) {
    let skills = pb::LifeSkill {
        life_type: LifeType::Making as i32,
        life_skill_info: vec![pb::SingleLifeSkillInfo {
            skill_id: MORE_ROOM,
            lv,
            start_study_time: if studying { unix_now() } else { -1 },
        }],
    };
    let kind = LifeType::Making as i64;
    db.put_record(pid, System::Life, SKILLS, kind, &skills.encode_to_vec())
        .unwrap();
}

#[tokio::test]
async fn the_making_skill_raises_the_plaza_limit() {
    let (srv, players) = server_with(&["none", "eight", "studying", "ten"], |db, rows| {
        more_room(db, rows[1].player_id, 8, false);
        more_room(db, rows[2].player_id, 9, true);
        more_room(db, rows[3].player_id, 10, false);
        for r in rows {
            give(db, r.player_id, BIG, 6);
        }
    })
    .await;
    // A level being studied counts from when its study ends: the one before it until then.
    for ((row, token), limit) in players.iter().zip([50_000, 130_000, 130_000, 150_000]) {
        let (mut c, _) = login(srv.gate, row, token).await;
        assert_eq!(
            garden_info(&mut c).await.furniture_limit_num,
            limit,
            "{}",
            row.name
        );
    }

    // At 130000 the plaza takes the sixth 10806 piece the base 50000 refuses.
    let (row, token) = &players[1];
    let (mut c, _) = login(srv.gate, row, token).await;
    for _ in 0..6 {
        put(&mut c, BIG).await;
    }
    assert_eq!(garden_info(&mut c).await.furniture_num, 64_836);
}

/// Every furniture refusal, each leaving the hands, the plaza and the bag as they were: outside
/// a plaza; empty requests (BAD_REQ); putting down a piece not held or another than the one
/// held; taking one up while holding one; taking up another player's piece; ornaments in a
/// plaza not one's own.
#[tokio::test]
async fn furniture_refusals_change_nothing() {
    const STAND: u32 = 5_050_998;
    const BOW: u32 = 5_052_001;
    let (srv, players) = server_with(&["owner", "visitor"], |db, rows| {
        give(db, rows[0].player_id, STOOL, 2);
        give(db, rows[1].player_id, STOOL, 1);
        give(db, rows[1].player_id, BOW, 1);
    })
    .await;
    let (owner_row, owner_token) = &players[0];
    let (mut c, _) = login(srv.gate, owner_row, owner_token).await;
    let decor = |item_id| pb::SetRoomDecorReq {
        decor_list: vec![pb::RoomDecorData {
            decor_id: STAND,
            pos_id: 1,
            item_id,
        }],
    };

    // Outside a plaza nothing can be done, even with a good piece.
    enter_field(&mut c).await;
    assert_eq!(take(&mut c, STOOL).await.status, Status::BadReq as i32);
    assert_eq!(place(&mut c, 7, STOOL).await.status, Status::BadReq as i32);
    assert_eq!(take_up(&mut c, 7).await, Status::BadReq as i32);
    assert_eq!(put_back(&mut c, 7).await, Status::BadReq as i32);
    let r: pb::SetRoomDecorRsp = ask(&mut c, &decor(0)).await;
    assert_eq!(r.status, Status::BadReq as i32);
    visit(&mut c, owner_row).await;

    // Putting down: no piece named, none held.
    assert_eq!(place(&mut c, 0, STOOL).await.status, Status::BadReq as i32);
    assert_eq!(
        place(&mut c, 7, STOOL).await.status,
        Status::FurnitureNotExist as i32,
        "holding none"
    );
    let id = take(&mut c, STOOL).await.furniture_id;
    for (other_id, other_item) in [(id + 1, STOOL), (id, BIG)] {
        assert_eq!(
            place(&mut c, other_id, other_item).await.status,
            Status::FurnitureNotExist as i32,
            "holding {id} ({STOOL}), not {other_id} ({other_item})"
        );
    }
    assert_eq!(garden_info(&mut c).await.furniture_num, 0, "nothing down");
    assert_eq!(
        take(&mut c, STOOL).await.status,
        Status::CantHandingMore as i32,
        "still held"
    );
    assert_eq!(place(&mut c, id, STOOL).await.status, Status::Ok as i32);

    // Taking up: no piece named, or hands full.
    assert_eq!(take_up(&mut c, 0).await, Status::BadReq as i32);
    let second = take(&mut c, STOOL).await.furniture_id;
    assert_eq!(
        take_up(&mut c, id).await,
        Status::CantHandingMore as i32,
        "holding {second}"
    );
    assert_eq!(put_back(&mut c, 0).await, Status::BadReq as i32);
    assert_eq!(put_back(&mut c, second).await, Status::Ok as i32);
    assert_eq!(
        garden_info(&mut c).await.furniture_num,
        96,
        "the first stool stayed down"
    );

    // A visitor can take up only their own piece, and set no ornaments.
    let (mut v, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    visit(&mut v, owner_row).await;
    assert_eq!(
        take_up(&mut v, id).await,
        Status::FurnitureNotExist as i32,
        "the owner's"
    );
    let r: pb::SetRoomDecorRsp = ask(&mut v, &decor(BOW)).await;
    assert_eq!(r.status, Status::BadReq as i32, "not their plaza");
    let garden = visit(&mut v, owner_row).await;
    assert!(garden.garden_furniture_info_map.contains_key(&id));
    assert_eq!(garden_info(&mut c).await.furniture_num, 96);
    let mine = take(&mut v, STOOL).await;
    assert_eq!(mine.status, Status::Ok as i32, "their stool still free");
}
