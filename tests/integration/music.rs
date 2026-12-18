//! Instruments: a crafted one can be held and is shown to others; a tune part the player has
//! is played on an instrument of its kind and heard by those watching; a player on another
//! instrument joins the same tune in step. One placed in a plaza is played there by anyone in
//! that plaza.

use bugfield::proto::pb::{self, MusicalItemSource, SceneActionType};
use bugfield::proto::{Message, Status};
use bugfield::store::SceneRow;

use crate::common::{Client, enter_field, give, login, next_named, server_with, update};

const BASS: u32 = 5_045_003; // Instruments (HomeItem MusicaItem): bass, keyboard, drums
const KEYBOARD: u32 = 5_045_002;
const DRUMS: u32 = 5_045_004;
const BASS_PART: u32 = 10_010_053; // Tune 10010050, bass
const KEYBOARD_PART: u32 = 10_010_051; // The same tune, keyboard
const OTHER_TUNE: u32 = 10_010_043; // A bass part of another tune

async fn hold(c: &mut Client, instance: u32) -> pb::ChangeMusicalItemRsp {
    take(c, MusicalItemSource::Self_, instance.into()).await
}

async fn take(
    c: &mut Client,
    source: MusicalItemSource,
    instance: i64,
) -> pb::ChangeMusicalItemRsp {
    c.send(&pb::ChangeMusicalItemReq {
        source: source as i32,
        musical_item_instance_id: instance,
    })
    .await;
    next_named(c, "ChangeMusicalItemRsp").await.msg()
}

async fn play(c: &mut Client, note: u32, join: u32) -> pb::PlayMusicNoteRsp {
    c.send(&pb::PlayMusicNoteReq {
        music_note_id: note,
        join_player_id: join,
    })
    .await;
    next_named(c, "PlayMusicNoteRsp").await.msg()
}

#[tokio::test]
async fn a_band_plays_in_step() {
    let (srv, players) = server_with(&["a", "b"], |db, rows| {
        let (a, b) = (rows[0].player_id, rows[1].player_id);
        for (who, item) in [(a, BASS), (a, BASS_PART), (a, KEYBOARD_PART)] {
            give(db, who, item, 1);
        }
        for (who, item) in [(b, KEYBOARD), (b, KEYBOARD_PART)] {
            give(db, who, item, 1);
        }
    })
    .await;
    let a_id = players[0].0.player_id;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut a).await;
    enter_field(&mut b).await;
    update(&mut a).await; // b's ENTER

    assert_eq!(
        hold(&mut a, 7).await.status,
        Status::BadReq as i32,
        "no instrument"
    );
    assert_eq!(
        hold(&mut a, DRUMS).await.status,
        Status::ItemNotEnough as i32,
        "not crafted"
    );
    let r = hold(&mut a, BASS).await;
    assert_eq!((r.status, r.musical_item_id), (Status::Ok as i32, BASS));
    let (who, seen) = update(&mut b).await;
    assert_eq!(who, a_id);
    assert_eq!(seen.action_type, SceneActionType::UpdateMusicalItem as i32);
    assert_eq!(seen.player.unwrap().musical_item_id, BASS);

    let locked = play(&mut a, OTHER_TUNE, 0).await;
    assert_eq!(
        locked.status,
        Status::ItemNotEnough as i32,
        "part not unlocked"
    );
    let wrong = play(&mut a, KEYBOARD_PART, 0).await;
    assert_eq!(
        wrong.status,
        Status::BadReq as i32,
        "a keyboard part on a bass"
    );
    let mine = play(&mut a, BASS_PART, 0).await;
    assert_eq!(mine.status, Status::Ok as i32);
    let heard = next_named(&mut b, "PlayMusicNoteRsp")
        .await
        .msg::<pb::PlayMusicNoteRsp>();
    assert_eq!((heard.player_id, heard.music_note_id), (a_id, BASS_PART));
    assert_eq!(heard.start_time, mine.start_time);

    assert_eq!(hold(&mut b, KEYBOARD).await.status, Status::Ok as i32);
    let joined = play(&mut b, KEYBOARD_PART, a_id).await;
    assert_eq!(joined.status, Status::Ok as i32);
    assert_eq!(joined.start_time, mine.start_time, "in step with a");
}

/// A bass placed in the owner's plaza (furniture 777; 778 a piece that is no instrument): the
/// reply names the instrument.
#[tokio::test]
async fn an_instrument_placed_in_a_plaza_is_played_there() {
    const PLACED: i64 = 777;
    const NOT_AN_INSTRUMENT: i64 = 778;
    let piece = |id, item| {
        let info = pb::FurnitureDetailsInfo {
            furniture_id: id,
            furniture_item_id: item,
            ..Default::default()
        };
        (id, info)
    };
    let (srv, players) = server_with(&["owner", "visitor"], |db, rows| {
        let plaza = pb::SceneData {
            scene_id: 9999,
            scene_garden_data: Some(pb::SceneGardenData {
                garden_furniture_info_map: [
                    piece(PLACED, BASS),
                    piece(NOT_AN_INSTRUMENT, 5_043_215),
                ]
                .into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let row = SceneRow {
            scene_id: 9999,
            process: 5,
            pos: None,
            rot: None,
            data: plaza.encode_to_vec(),
            source: "capture".into(),
        };
        db.put_scene(rows[0].player_id, &row).unwrap();
        for r in rows {
            give(db, r.player_id, BASS_PART, 1);
            give(db, r.player_id, KEYBOARD_PART, 1);
        }
    })
    .await;
    let furniture = MusicalItemSource::Furniture;
    let (ok, not_there) = (Status::Ok as i32, Status::FurnitureNotExist as i32);
    let go = async |c: &mut Client, req: pb::ChangeSceneChannelReq| {
        c.send(&req).await;
        let r = next_named(c, "ChangeSceneChannelRsp").await;
        assert_eq!(r.msg::<pb::ChangeSceneChannelRsp>().status, ok);
        next_named(c, "ServerSceneSyncDataNotice").await;
    };
    let home = pb::ChangeSceneChannelReq {
        scene_id: 9999,
        ..Default::default()
    };

    let (mut owner, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    go(&mut owner, home.clone()).await;
    let r = take(&mut owner, furniture, PLACED).await;
    assert_eq!(
        (
            r.status,
            r.source,
            r.musical_item_instance_id,
            r.musical_item_id
        ),
        (ok, furniture as i32, PLACED, BASS)
    );
    assert_eq!(
        play(&mut owner, BASS_PART, 0).await.status,
        ok,
        "a bass part"
    );
    assert_eq!(
        play(&mut owner, KEYBOARD_PART, 0).await.status,
        Status::BadReq as i32,
        "a keyboard part on the bass"
    );
    assert_eq!(
        take(&mut owner, furniture, NOT_AN_INSTRUMENT).await.status,
        Status::BadReq as i32
    );
    assert_eq!(take(&mut owner, furniture, 999).await.status, not_there);

    let (mut visitor, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    go(&mut visitor, home).await;
    assert_eq!(
        take(&mut visitor, furniture, PLACED).await.status,
        not_there,
        "their own plaza has no such piece"
    );
    let visit = pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: players[0].0.label,
        ..Default::default()
    };
    go(&mut visitor, visit).await;
    let r = take(&mut visitor, furniture, PLACED).await;
    assert_eq!(
        (r.status, r.musical_item_id),
        (ok, BASS),
        "in the owner's plaza"
    );
}
