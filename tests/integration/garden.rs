//! Placing characters in one's plaza.
//!
//! Everyone there is told (the notice, then the reply), and the character stays (in main data
//! and in the plaza visitors see) and takes its seat. The party's captain, a character placed
//! already, missing furniture, a taken seat and other plazas are refused.

use bugfield::gamedata::PLAZA;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::SceneRow;

use crate::common::{
    CHAR, Client, SECOND, enter_field, give, give_badges, login, login_main, next_named,
    reply_named, server_with,
};

const SOFA: i64 = 7; // Furniture in the owner's garden; its chair id is -7
const BENCH: i64 = 29; // A plaza chair of the scene itself

async fn place(
    c: &mut Client,
    character_id: u32,
    furniture_id: i64,
    seat_id: i32,
) -> pb::GardenPlaceCharacterRsp {
    c.send(&pb::GardenPlaceCharacterReq {
        character_id,
        furniture_id,
        seat_id,
        is_remove: false,
    })
    .await;
    reply_named(c, "GardenPlaceCharacterRsp").await.msg()
}

async fn recall(c: &mut Client, character_id: u32) -> pb::GardenPlaceCharacterRsp {
    c.send(&pb::GardenPlaceCharacterReq {
        character_id,
        is_remove: true,
        ..Default::default()
    })
    .await;
    reply_named(c, "GardenPlaceCharacterRsp").await.msg()
}

async fn sit(c: &mut Client, chair_id: i64, seat_id: i32) -> i32 {
    c.send(&pb::SceneSitChairReq {
        chair_id,
        seat_id,
        is_sit: true,
    })
    .await;
    reply_named(c, "SceneSitChairRsp")
        .await
        .msg::<pb::SceneSitChairRsp>()
        .status
}

#[tokio::test]
async fn a_character_placed_in_the_plaza_stays_and_takes_its_seat() {
    let (srv, players) = server_with(&["owner", "guest"], |db, rows| {
        give_badges(db, rows[0].player_id);
        let garden = pb::SceneGardenData {
            garden_furniture_info_map: [(
                SOFA,
                pb::FurnitureDetailsInfo {
                    furniture_id: SOFA,
                    furniture_item_id: 5_040_007,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let data = pb::SceneData {
            scene_id: PLAZA,
            scene_garden_data: Some(garden),
            ..Default::default()
        };
        let row = SceneRow {
            scene_id: PLAZA,
            process: 0,
            pos: None,
            rot: None,
            data: data.encode_to_vec(),
            source: "capture".into(),
        };
        db.put_scene(rows[0].player_id, &row).unwrap();
    })
    .await;
    let ((owner_row, owner_token), (guest_row, guest_token)) = (&players[0], &players[1]);
    let (mut owner, _) = login(srv.gate, owner_row, owner_token).await;

    assert_eq!(
        place(&mut owner, 0, BENCH, 1).await.status,
        Status::BadReq as i32,
        "no character named"
    );
    assert_eq!(
        place(&mut owner, CHAR, BENCH, 1).await.status,
        Status::CharacterInTeam as i32,
        "the captain"
    );
    assert_eq!(
        place(&mut owner, SECOND, -99, 0).await.status,
        Status::FurnitureNotExist as i32
    );
    // The lowest id has no positive counterpart: it finds no piece and does not overflow.
    assert_eq!(
        place(&mut owner, SECOND, i64::MIN, 0).await.status,
        Status::FurnitureNotExist as i32
    );
    assert_eq!(
        recall(&mut owner, SECOND).await.status,
        Status::BadReq as i32,
        "a character not placed"
    );

    owner
        .send(&pb::GardenPlaceCharacterReq {
            character_id: SECOND,
            furniture_id: -SOFA,
            seat_id: 1,
            is_remove: false,
        })
        .await;
    let told = next_named(&mut owner, "GardenPlaceCharacterNotice")
        .await
        .msg::<pb::GardenPlaceCharacterNotice>()
        .character
        .expect("the placed character");
    assert_eq!(
        (told.character_id, told.furniture_id, told.seat_id),
        (SECOND, -SOFA, 1)
    );
    assert_eq!(
        reply_named(&mut owner, "GardenPlaceCharacterRsp")
            .await
            .msg::<pb::GardenPlaceCharacterRsp>()
            .status,
        Status::Ok as i32,
        "the notice first, then the reply"
    );
    assert_eq!(
        place(&mut owner, SECOND, BENCH, 1).await.status,
        Status::GardenPlaceCharacterAlready as i32
    );
    owner
        .send(&pb::UpdateTeamReq {
            char1: SECOND,
            ..Default::default()
        })
        .await;
    assert_eq!(
        reply_named(&mut owner, "UpdateTeamRsp")
            .await
            .msg::<pb::UpdateTeamRsp>()
            .status,
        Status::CharacterPlaced as i32,
        "recalled before leading"
    );

    // A visitor sees the character, but can't sit in its seat or place their own.
    let (mut guest, _) = login(srv.gate, guest_row, guest_token).await;
    guest
        .send(&pb::ChangeSceneChannelReq {
            scene_id: 9999,
            channel_label: owner_row.label,
            ..Default::default()
        })
        .await;
    let shown = next_named(&mut guest, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap()
        .placed_characters;
    assert_eq!(
        shown.iter().map(|c| c.character_id).collect::<Vec<_>>(),
        [SECOND]
    );
    assert_eq!(
        sit(&mut guest, -SOFA, 1).await,
        Status::ChairSeatTaken as i32
    );
    assert_eq!(
        sit(&mut guest, -SOFA, 2).await,
        Status::Ok as i32,
        "the sofa's other seat"
    );
    assert_eq!(
        place(&mut guest, SECOND, BENCH, 0).await.status,
        Status::BadReq as i32,
        "only in one's own plaza"
    );
    drop(guest);

    // It stays: main data lists it; recalled, it is gone for everyone.
    drop(owner);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut owner, main, _) = login_main(srv.gate, owner_row, owner_token).await;
    assert_eq!(main.placed_characters, [SECOND]);
    owner
        .send(&pb::GardenPlaceCharacterReq {
            character_id: SECOND,
            is_remove: true,
            ..Default::default()
        })
        .await;
    let gone = next_named(&mut owner, "GardenPlaceCharacterNotice")
        .await
        .msg::<pb::GardenPlaceCharacterNotice>();
    assert_eq!(gone.remove_character_id, SECOND);
    assert!(
        reply_named(&mut owner, "GardenPlaceCharacterRsp")
            .await
            .msg::<pb::GardenPlaceCharacterRsp>()
            .is_remove
    );
    // The refusal echoes the recall (the client sends one before every placing).
    let r = recall(&mut owner, SECOND).await;
    assert_eq!(
        (r.status, r.character_id, r.is_remove),
        (Status::BadReq as i32, SECOND, true)
    );
}

/// A placed character can be recalled from anywhere: the client offers it outside the plaza
/// too (a recall from a field was refused before).
#[tokio::test]
async fn a_placed_character_is_recalled_from_a_field() {
    let (srv, players) =
        server_with(&["owner"], |db, rows| give_badges(db, rows[0].player_id)).await;
    let (row, token) = &players[0];
    let (mut owner, _) = login(srv.gate, row, token).await;
    assert_eq!(
        place(&mut owner, SECOND, BENCH, 0).await.status,
        Status::Ok as i32
    );

    enter_field(&mut owner).await;
    owner
        .send(&pb::GardenPlaceCharacterReq {
            character_id: SECOND,
            is_remove: true,
            ..Default::default()
        })
        .await;
    let gone = next_named(&mut owner, "GardenPlaceCharacterNotice")
        .await
        .msg::<pb::GardenPlaceCharacterNotice>();
    assert_eq!(gone.remove_character_id, SECOND, "the owner hears of it");
    let r = reply_named(&mut owner, "GardenPlaceCharacterRsp")
        .await
        .msg::<pb::GardenPlaceCharacterRsp>();
    assert_eq!((r.status, r.is_remove), (Status::Ok as i32, true));
    // Placing still needs the plaza.
    assert_eq!(
        place(&mut owner, SECOND, BENCH, 0).await.status,
        Status::BadReq as i32
    );

    drop(owner);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_owner, main, _) = login_main(srv.gate, row, token).await;
    assert!(main.placed_characters.is_empty(), "the recall is kept");
}

/// Placing needs Character_HomeDisplay_Condition (5) different commemorative badges.
#[tokio::test]
async fn placing_needs_five_commemorative_badges() {
    let (srv, players) = server_with(&["owner"], |db, rows| {
        for badge in [51_101, 51_102, 51_103, 51_104] {
            give(db, rows[0].player_id, badge, 3);
        }
    })
    .await;
    let (mut owner, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        place(&mut owner, SECOND, BENCH, 1).await.status,
        Status::GardenPlaceCharacterConditionNotMet as i32,
        "four kinds, however many of each"
    );
}
