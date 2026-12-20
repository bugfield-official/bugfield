//! The tool slots of characters' appearances (game::tools). Requests as the client sends them:
//! ShopBuyReq for a water bottle (shop 15000, grid 2, item 1005001, once, 800 of currency 101);
//! UpdateCharacterAppearanceReq{charId, appearance{badge 5000, umbrellaId 4050,
//! fishingRodInstanceId}}.

use bugfield::proto::{Message, Status, pb};
use bugfield::store::Db;

use crate::common::{
    CHAR, Client, GATHER_TOOL_INSTANCE, give, give_weapon, login_main, reply_named, server_with,
};

const BOTTLE: u32 = 1_005_001;
const ROD: u32 = 1_006_001;
const ROD_INSTANCE: u32 = 77;
const VEHICLE: u32 = 1_009_001;

/// CHAR wearing exactly this appearance (in `server_with`'s prepare).
fn dress(db: &Db, player_id: u32, worn: pb::CharacterAppearance) {
    let data = db.character(player_id, CHAR).unwrap().expect("character");
    let mut ch = pb::Character::decode(data.as_slice()).unwrap();
    ch.character_appearance = Some(worn);
    db.put_character(player_id, CHAR, &ch.encode_to_vec())
        .unwrap();
}

/// UpdateCharacterAppearanceReq for CHAR: the status and the appearance the reply carries.
async fn wear(
    c: &mut Client,
    asked: Option<pb::CharacterAppearance>,
) -> (i32, pb::CharacterAppearance) {
    c.send(&pb::UpdateCharacterAppearanceReq {
        char_id: CHAR,
        appearance: asked,
    })
    .await;
    let r = reply_named(c, "UpdateCharacterAppearanceRsp")
        .await
        .msg::<pb::UpdateCharacterAppearanceRsp>();
    (r.status, r.appearance.unwrap_or_default())
}

fn appearance(main: &pb::PlayerMainDataRsp, char_id: u32) -> pb::CharacterAppearance {
    main.characters
        .iter()
        .find(|c| c.character_id == char_id)
        .and_then(|c| c.character_appearance)
        .unwrap_or_default()
}

#[tokio::test]
async fn a_bought_tool_fills_every_characters_slot() {
    let (srv, players) =
        server_with(&["buyer"], |db, ps| give(db, ps[0].player_id, 101, 800)).await;
    let (p, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(appearance(&main, CHAR).water_bottle_instance_id, 0);

    c.send(&pb::ShopBuyReq {
        shop_id: 15000,
        grid_id: 2,
        buy_times: 1,
        item_id: BOTTLE,
    })
    .await;
    // The notice, then the reply, then the bag's notice.
    let got = c.recv(3).await;
    assert_eq!(got[0].name, "CharacterAppearanceUpdateNotice");
    let shown = got[0]
        .msg::<pb::CharacterAppearanceUpdateNotice>()
        .appearance
        .unwrap();
    let rsp = got[1].msg::<pb::ShopBuyRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    let bottle = match &rsp.items[0].main_item.as_ref().unwrap().item {
        Some(pb::item_info::Item::Weapon(w)) => w.instance_id,
        other => panic!("not a weapon: {other:?}"),
    };
    assert_eq!(shown.water_bottle_instance_id, bottle);
    assert_eq!(got[2].name, "PackNotice");

    // Kept: every character carries it after a new login.
    drop(c);
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    for ch in &main.characters {
        assert_eq!(
            appearance(&main, ch.character_id).water_bottle_instance_id,
            bottle
        );
    }
}

#[tokio::test]
async fn login_fills_slots_of_tools_already_held() {
    let (srv, players) = server_with(&["holder"], |db, ps| {
        give_weapon(db, ps[0].player_id, ROD, ROD_INSTANCE, 1000)
    })
    .await;
    let (p, token) = &players[0];
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(
        appearance(&main, CHAR).fishing_rod_instance_id,
        ROD_INSTANCE
    );
}

#[tokio::test]
async fn choosing_a_characters_tools() {
    let (srv, players) = server_with(&["chooser"], |db, ps| {
        give_weapon(db, ps[0].player_id, ROD, ROD_INSTANCE, 1000)
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    let asked = pb::CharacterAppearance {
        badge: 5000,
        umbrella_id: 4050,
        fishing_rod_instance_id: ROD_INSTANCE,
        ..Default::default()
    };
    c.send(&pb::UpdateCharacterAppearanceReq {
        char_id: CHAR,
        appearance: Some(asked),
    })
    .await;
    let rsp = reply_named(&mut c, "UpdateCharacterAppearanceRsp")
        .await
        .msg::<pb::UpdateCharacterAppearanceRsp>();
    assert_eq!(
        (rsp.status, rsp.char_id, rsp.appearance),
        (Status::Ok as i32, CHAR, Some(asked)),
        "the looks asked for"
    );

    // A rod id that is the gloves: refused.
    c.send(&pb::UpdateCharacterAppearanceReq {
        char_id: CHAR,
        appearance: Some(pb::CharacterAppearance {
            fishing_rod_instance_id: GATHER_TOOL_INSTANCE,
            ..asked
        }),
    })
    .await;
    let rsp = reply_named(&mut c, "UpdateCharacterAppearanceRsp")
        .await
        .msg::<pb::UpdateCharacterAppearanceRsp>();
    assert_eq!(rsp.status, Status::GatherWeaponTypeDiffer as i32);

    // A character the player lacks.
    c.send(&pb::UpdateCharacterAppearanceReq {
        char_id: 999_999,
        appearance: Some(asked),
    })
    .await;
    let rsp = reply_named(&mut c, "UpdateCharacterAppearanceRsp")
        .await
        .msg::<pb::UpdateCharacterAppearanceRsp>();
    assert_eq!(rsp.status, Status::CharNotExist as i32);
}

/// The client sends only the look it changes (the umbrella alone: {charId, appearance
/// {umbrellaId}}): every field left 0 keeps what the character wears, and the reply names the
/// looks asked for alone. So one look at a time (umbrella, badge, rod) and an empty appearance
/// change nothing else; a refused one changes nothing at all; the badge kept shows on the
/// card others see.
#[tokio::test]
async fn one_look_at_a_time_keeps_the_rest() {
    const BADGE: u32 = 5_005;
    const UMBRELLA: u32 = 4_102;
    const OTHER_ROD: u32 = 78;
    let start = pb::CharacterAppearance {
        badge: BADGE,
        umbrella_id: crate::common::UMBRELLA,
        fishing_rod_instance_id: OTHER_ROD,
        ..Default::default()
    };
    let (srv, players) = server_with(&["me", "friend"], |db, ps| {
        let pid = ps[0].player_id;
        give_weapon(db, pid, ROD, ROD_INSTANCE, 1000);
        give_weapon(db, pid, ROD, OTHER_ROD, 1000);
        give(db, pid, BADGE, 1);
        give(db, pid, UMBRELLA, 1);
        dress(db, pid, start);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(appearance(&main, CHAR), start);

    let ok = Status::Ok as i32;
    let mut now = pb::CharacterAppearance {
        umbrella_id: UMBRELLA,
        ..start
    };
    let asked = pb::CharacterAppearance {
        umbrella_id: UMBRELLA,
        ..Default::default()
    };
    assert_eq!(
        wear(&mut c, Some(asked)).await,
        (ok, asked),
        "the umbrella alone"
    );
    now.badge = 5_000;
    let asked = pb::CharacterAppearance {
        badge: 5_000,
        ..Default::default()
    };
    assert_eq!(
        wear(&mut c, Some(asked)).await,
        (ok, asked),
        "the badge alone"
    );
    now.fishing_rod_instance_id = ROD_INSTANCE;
    let asked = pb::CharacterAppearance {
        fishing_rod_instance_id: ROD_INSTANCE,
        ..Default::default()
    };
    assert_eq!(
        wear(&mut c, Some(asked)).await,
        (ok, asked),
        "the rod alone"
    );
    let nothing = pb::CharacterAppearance::default();
    assert_eq!(
        wear(&mut c, Some(nothing)).await,
        (ok, nothing),
        "nothing asked"
    );
    assert_eq!(
        wear(&mut c, None).await,
        (ok, nothing),
        "no appearance at all"
    );
    now.badge = BADGE;
    let asked = pb::CharacterAppearance {
        badge: BADGE,
        ..Default::default()
    };
    assert_eq!(
        wear(&mut c, Some(asked)).await,
        (ok, asked),
        "the badge back"
    );

    for (asked, status) in [
        (
            pb::CharacterAppearance {
                badge: 5_022,
                ..Default::default()
            },
            Status::ItemNotEnough,
        ),
        (
            pb::CharacterAppearance {
                umbrella_id: 4_255,
                ..Default::default()
            },
            Status::ItemNotEnough,
        ),
        (
            pb::CharacterAppearance {
                fishing_rod_instance_id: GATHER_TOOL_INSTANCE,
                ..Default::default()
            },
            Status::GatherWeaponTypeDiffer,
        ),
    ] {
        assert_eq!(
            wear(&mut c, Some(asked)).await.0,
            status as i32,
            "{asked:?}"
        );
    }

    drop(c);
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(appearance(&main, CHAR), now, "kept as last changed");
    let (f, f_token) = &players[1];
    let (mut fc, _, _) = login_main(srv.gate, f, f_token).await;
    fc.send(&pb::OtherPlayerInfoReq {
        player_id: p.player_id,
    })
    .await;
    let card = reply_named(&mut fc, "OtherPlayerInfoRsp")
        .await
        .msg::<pb::OtherPlayerInfoRsp>()
        .other_info
        .unwrap();
    assert_eq!(
        card.team_leader_badge, BADGE,
        "the card shows the kept badge"
    );
}

/// A character with a tool of every kind changes them one by one: each reply names that tool
/// alone, and everything else stays worn. Choosing the one worn already is answered the same way.
#[tokio::test]
async fn one_tool_changed_is_the_only_one_answered() {
    type Look = pb::CharacterAppearance;
    type Slot = fn(&mut Look) -> &mut u32;
    /// Each kind's slot, and a tool of that kind.
    const TOOLS: [(Slot, u32); 8] = [
        (|a| &mut a.collection_gloves_instance_id, 1_001_001),
        (|a| &mut a.logging_axe_instance_id, 1_002_001),
        (|a| &mut a.mining_hammer_instance_id, 1_003_001),
        (|a| &mut a.insect_net_instance_id, 1_004_001),
        (|a| &mut a.water_bottle_instance_id, BOTTLE),
        (|a| &mut a.fishing_rod_instance_id, ROD),
        (|a| &mut a.shovel_instance_id, 1_007_001),
        (|a| &mut a.vehicle_instance_id, VEHICLE),
    ];
    const FIRST: u32 = 100;
    const SECOND: u32 = 200;
    let mut now = Look {
        badge: 5_000,
        umbrella_id: crate::common::UMBRELLA,
        ..Default::default()
    };
    for (i, (slot, _)) in (0..).zip(TOOLS) {
        *slot(&mut now) = FIRST + i;
    }
    let (srv, players) = server_with(&["me"], move |db, ps| {
        let pid = ps[0].player_id;
        for (i, (_, tool)) in (0..).zip(TOOLS) {
            give_weapon(db, pid, tool, FIRST + i, 1000);
            give_weapon(db, pid, tool, SECOND + i, 1000);
        }
        dress(db, pid, now);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(appearance(&main, CHAR), now);
    for (i, (slot, tool)) in (0..).zip(TOOLS) {
        let mut asked = Look::default();
        *slot(&mut asked) = SECOND + i;
        *slot(&mut now) = SECOND + i;
        for again in [false, true] {
            assert_eq!(
                wear(&mut c, Some(asked)).await,
                (Status::Ok as i32, asked),
                "tool {tool}, worn already: {again}"
            );
        }
    }
    drop(c);
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(appearance(&main, CHAR), now, "each changed, the rest kept");
}
