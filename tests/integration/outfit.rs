//! Outfit presets (game::outfit): owned pieces with open dye schemes; who may wear what (slot,
//! gender, exclusives; Soul of Cross-dressing and Roseheart open a gender's pieces), and those
//! pieces taken off when the buff ends.

use bugfield::gamedata::potions::{CROSS_DRESSING, ROSEHEART};
use bugfield::log::unix_now;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    CHAR, Client, OTHER_OUTFIT, OUTFIT, give, give_outfit, login, login_main, reply_named, server,
    server_with, update,
};

/// A male character (CHAR is female).
const MALE: u32 = 402_001;
const F_HAIR: u32 = 4_200_012;
const M_HAIR: u32 = 4_100_012;
const ANY_HAIR: u32 = 4_100_152;
const ANY_HAT: u32 = 4_100_161;
const M_CLOTHES: u32 = 4_012_033;
/// Female clothes
const F_CLOTHES: u32 = OUTFIT;
/// CHAR's own exclusive hair (female).
const OWN_EXCL: u32 = OTHER_OUTFIT;
/// 202002's exclusive hair (female).
const F_EXCL: u32 = 4_022_022;
/// 302002's exclusive hair (male).
const M_EXCL: u32 = 4_032_022;
/// MALE's own exclusive hair.
const MALE_EXCL: u32 = 4_042_012;
const PIECES: [u32; 9] = [
    F_HAIR, M_HAIR, ANY_HAIR, ANY_HAT, M_CLOTHES, OWN_EXCL, F_EXCL, M_EXCL, MALE_EXCL,
];
const GLOBAL: i64 = pb::player_buff::BuffSystemType::Global as i64;

/// MALE and every test piece (F_CLOTHES is the stock player's).
fn wardrobe(db: &Db, pid: u32) {
    let male = pb::Character {
        character_id: MALE,
        level: 1,
        ..Default::default()
    };
    db.put_character(pid, MALE, &male.encode_to_vec()).unwrap();
    for piece in PIECES {
        give_outfit(db, pid, piece);
    }
}

/// A global buff until `end_time`.
fn buff(db: &Db, pid: u32, buff_id: u32, end_time: i64) {
    let b = pb::Buff { buff_id, end_time };
    db.put_record(
        pid,
        System::Buffs,
        GLOBAL,
        buff_id.into(),
        &b.encode_to_vec(),
    )
    .unwrap();
}

/// Save the preset; the reply's status.
async fn save(c: &mut Client, char_id: u32, preset: pb::OutfitPreset) -> i32 {
    c.send(&pb::OutfitPresetUpdateReq {
        char_id,
        preset: Some(preset),
    })
    .await;
    let rsp = reply_named(c, "OutfitPresetUpdateRsp").await;
    rsp.msg::<pb::OutfitPresetUpdateRsp>().status
}

/// Preset 1 (not worn) with the piece in the slot: 0 hat, 1 hair, 2 clothes.
fn in_slot(slot: u32, piece: u32) -> pb::OutfitPreset {
    let mut p = pb::OutfitPreset {
        preset_index: 1,
        ..Default::default()
    };
    match slot {
        0 => p.hat = piece,
        1 => p.hair = piece,
        _ => p.clothes = piece,
    }
    p
}

#[tokio::test]
async fn outfits_must_be_owned_and_changes_are_saved() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let preset = |clothes, idx| {
        Some(pb::OutfitPreset {
            preset_index: 0,
            clothes,
            clothes_dye_scheme_index: idx,
            ..Default::default()
        })
    };
    c.send(&pb::OutfitPresetUpdateReq {
        char_id: CHAR,
        preset: preset(OTHER_OUTFIT, 0),
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::OutfitPresetUpdateRsp>().status,
        Status::Fail as i32
    );
    c.send(&pb::OutfitPresetUpdateReq {
        char_id: CHAR,
        preset: preset(OUTFIT, 3),
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::OutfitPresetUpdateRsp>().status,
        Status::OutfitSchemeIndexNotUnlock as i32
    );
    c.send(&pb::OutfitHideSwitchReq {
        char_id: CHAR,
        hide_info: Some(pb::OutfitHideInfo {
            hide_orn: true,
            ..Default::default()
        }),
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::OutfitHideSwitchRsp>().status,
        Status::Ok as i32
    );
    // CHAR leads the team: others (and the player) see its outfit change.
    let (_, change) = update(&mut c).await;
    assert_eq!(
        change.action_type,
        pb::SceneActionType::UpdateFashion as i32
    );
    let slot = change.player.unwrap().team.unwrap().char1.unwrap();
    assert!(slot.outfit_preset.unwrap().hide_info.unwrap().hide_orn);
    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = c.recv_one().await.msg::<pb::PlayerMainDataRsp>();
    let ch = main
        .characters
        .iter()
        .find(|c| c.character_id == CHAR)
        .unwrap();
    assert!(
        ch.outfit_presets[0]
            .outfit_hide_info
            .as_ref()
            .unwrap()
            .hide_orn
    );
    assert_eq!(ch.outfit_presets[0].clothes, OUTFIT);
}

const OK: Status = Status::Ok;
const SEX: Status = Status::OutfitSexTypeDiffer;
const TYPE: Status = Status::OutfitTypeDiffer;

/// (character, slot, piece, answer).
type Case = (u32, u32, u32, Status);

/// Without a buff: pieces of the character's gender, unisex ones and their own exclusive.
const NO_BUFF: &[Case] = &[
    (CHAR, 1, F_HAIR, OK),
    (CHAR, 1, ANY_HAIR, OK),
    (CHAR, 0, ANY_HAT, OK),
    (CHAR, 2, F_CLOTHES, OK),
    (CHAR, 1, OWN_EXCL, OK),
    (CHAR, 1, M_HAIR, SEX),
    (CHAR, 2, M_CLOTHES, SEX),
    (CHAR, 1, F_EXCL, TYPE),
    (CHAR, 1, M_EXCL, SEX),
    (MALE, 1, M_HAIR, OK),
    (MALE, 1, ANY_HAIR, OK),
    (MALE, 2, M_CLOTHES, OK),
    (MALE, 1, MALE_EXCL, OK),
    (MALE, 1, F_HAIR, SEX),
    (MALE, 2, F_CLOTHES, SEX),
    (MALE, 1, M_EXCL, TYPE),
    (MALE, 1, OWN_EXCL, SEX),
    // A piece in another slot.
    (CHAR, 2, ANY_HAIR, TYPE),
    (CHAR, 0, F_HAIR, TYPE),
    (MALE, 1, ANY_HAT, TYPE),
];

/// Soul of Cross-dressing: every female piece, other characters' exclusives too.
const CROSS: &[Case] = &[
    (MALE, 1, F_HAIR, OK),
    (MALE, 2, F_CLOTHES, OK),
    (MALE, 1, OWN_EXCL, OK),
    (MALE, 1, F_EXCL, OK),
    (CHAR, 1, F_EXCL, OK),
    (CHAR, 1, OWN_EXCL, OK),
    (MALE, 1, MALE_EXCL, OK),
    (MALE, 1, M_EXCL, TYPE),
    (CHAR, 1, M_HAIR, SEX),
    (CHAR, 1, M_EXCL, SEX),
    (MALE, 0, F_HAIR, TYPE),
];

/// Roseheart: every male piece, other characters' exclusives too.
const ROSE: &[Case] = &[
    (CHAR, 1, M_HAIR, OK),
    (CHAR, 2, M_CLOTHES, OK),
    (CHAR, 1, M_EXCL, OK),
    (CHAR, 1, MALE_EXCL, OK),
    (MALE, 1, M_EXCL, OK),
    (CHAR, 1, OWN_EXCL, OK),
    (CHAR, 1, F_EXCL, TYPE),
    (MALE, 1, F_HAIR, SEX),
    (MALE, 1, OWN_EXCL, SEX),
    (CHAR, 2, M_HAIR, TYPE),
];

/// Both: anything in its own slot.
const BOTH: &[Case] = &[
    (CHAR, 1, F_EXCL, OK),
    (CHAR, 1, M_EXCL, OK),
    (MALE, 1, F_EXCL, OK),
    (MALE, 1, M_EXCL, OK),
    (MALE, 1, F_HAIR, OK),
    (CHAR, 1, M_HAIR, OK),
    (CHAR, 2, ANY_HAIR, TYPE),
];

#[tokio::test]
async fn who_may_wear_what() {
    let day = unix_now() + 86_400;
    let (srv, players) = server_with(&["none", "cross", "rose", "both"], |db, rows| {
        for r in rows {
            wardrobe(db, r.player_id);
        }
        buff(db, rows[1].player_id, CROSS_DRESSING, day);
        buff(db, rows[2].player_id, ROSEHEART, day);
        buff(db, rows[3].player_id, CROSS_DRESSING, day);
        buff(db, rows[3].player_id, ROSEHEART, day);
    })
    .await;
    for ((row, token), cases) in players.iter().zip([NO_BUFF, CROSS, ROSE, BOTH]) {
        let (mut c, _) = login(srv.gate, row, token).await;
        for &(char_id, slot, piece, want) in cases {
            assert_eq!(
                save(&mut c, char_id, in_slot(slot, piece)).await,
                want as i32,
                "{}: {char_id} wearing {piece} in slot {slot}",
                row.name
            );
        }
    }
}

/// Presets for `dressed`: CHAR wears M_HAIR (Roseheart) with F_CLOTHES, keeps M_EXCL
/// (Roseheart) with ANY_HAT; MALE wears F_HAIR (Cross-dressing), keeps M_EXCL (Roseheart).
fn dressed(db: &Db, pid: u32, rose_end: i64) {
    wardrobe(db, pid);
    buff(db, pid, CROSS_DRESSING, unix_now() + 86_400);
    buff(db, pid, ROSEHEART, rose_end);
    let preset = |preset_index, hair, hat, clothes| pb::OutfitPreset {
        preset_index,
        hair,
        hat,
        clothes,
        ..Default::default()
    };
    for (char_id, presets) in [
        (
            CHAR,
            [
                preset(0, M_HAIR, 0, F_CLOTHES),
                preset(1, M_EXCL, ANY_HAT, 0),
            ],
        ),
        (MALE, [preset(0, F_HAIR, 0, 0), preset(1, M_EXCL, 0, 0)]),
    ] {
        let ch = pb::Character {
            character_id: char_id,
            level: 10,
            outfit_presets: presets.to_vec(),
            ..Default::default()
        };
        db.put_character(pid, char_id, &ch.encode_to_vec()).unwrap();
    }
}

/// Each character's presets as (hair, hat, clothes), preset 0 first.
fn looks(main: &pb::PlayerMainDataRsp, char_id: u32) -> Vec<(u32, u32, u32)> {
    let ch = (main.characters.iter())
        .find(|c| c.character_id == char_id)
        .unwrap();
    let mut presets = ch.outfit_presets.clone();
    presets.sort_by_key(|p| p.preset_index);
    presets.iter().map(|p| (p.hair, p.hat, p.clothes)).collect()
}

/// After Roseheart ended: its pieces gone from every preset, Cross-dressing's kept.
fn check_taken_off(main: &pb::PlayerMainDataRsp) {
    assert_eq!(
        looks(main, CHAR),
        [(0, 0, F_CLOTHES), (0, ANY_HAT, 0)],
        "CHAR: M_HAIR and M_EXCL off, the rest kept"
    );
    assert_eq!(
        looks(main, MALE),
        [(F_HAIR, 0, 0), (0, 0, 0)],
        "MALE: F_HAIR kept (Cross-dressing lasts), M_EXCL off"
    );
}

#[tokio::test]
async fn pieces_come_off_when_their_buff_ends_online() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        dressed(db, rows[0].player_id, unix_now() + 2);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(
        looks(&main, CHAR)[0],
        (M_HAIR, 0, F_CLOTHES),
        "worn while it lasts"
    );

    let (_, removed) = update(&mut c).await;
    assert_eq!(
        (removed.action_type, removed.player.unwrap().global_buff_ids),
        (
            pb::SceneActionType::RemoveGolbalBuff as i32,
            vec![ROSEHEART]
        )
    );
    // CHAR leads the team: its new look is shown; MALE's worn look did not change.
    let (_, shown) = update(&mut c).await;
    assert_eq!(shown.action_type, pb::SceneActionType::UpdateFashion as i32);
    let look = shown.player.unwrap().team.unwrap().char1.unwrap();
    let look = look.outfit_preset.unwrap();
    assert_eq!((look.hair, look.clothes), (0, F_CLOTHES));

    // The stored preset switched to comes without its piece.
    c.send(&pb::OutfitPresetSwitchReq {
        char_id: CHAR,
        use_preset_index: 1,
    })
    .await;
    let (mut status, mut shown) = (None, None);
    while status.is_none() || shown.is_none() {
        let f = c.recv_one().await;
        match f.name {
            "OutfitPresetSwitchRsp" => {
                status = Some(f.msg::<pb::OutfitPresetSwitchRsp>().status);
            }
            "ServerSceneSyncDataNotice" => {
                let mut n = f.msg::<pb::ServerSceneSyncDataNotice>();
                shown = n.data.remove(0).server_data.pop();
            }
            _ => {}
        }
    }
    assert_eq!(status, Some(OK as i32));
    let look = shown.unwrap().player.unwrap().team.unwrap().char1.unwrap();
    let look = look.outfit_preset.unwrap();
    assert_eq!((look.hair, look.hat), (0, ANY_HAT));
    assert_eq!(save(&mut c, CHAR, in_slot(1, M_HAIR)).await, SEX as i32);

    drop(c);
    let (_, main, _) = login_main(srv.gate, row, token).await;
    check_taken_off(&main);
}

#[tokio::test]
async fn pieces_come_off_when_their_buff_ended_while_away() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        dressed(db, rows[0].player_id, unix_now() - 5);
    })
    .await;
    let (_, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    check_taken_off(&main);
}

#[tokio::test]
async fn a_potion_before_the_end_keeps_the_pieces_on() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        dressed(db, rows[0].player_id, unix_now() + 2);
        give(db, rows[0].player_id, 491, 1); // Roseheart (1d)
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    c.send(&pb::ItemUseReq {
        item_id: 491,
        num: 1,
        ..Default::default()
    })
    .await;
    let rsp = reply_named(&mut c, "ItemUseRsp").await;
    assert_eq!(rsp.msg::<pb::ItemUseRsp>().status, OK as i32);
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    drop(c);
    let (_, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(looks(&main, CHAR)[0], (M_HAIR, 0, F_CLOTHES));
    assert_eq!(looks(&main, MALE)[1], (M_EXCL, 0, 0));
}
