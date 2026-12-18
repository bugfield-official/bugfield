//! Dyeing outfits (game/dye), with the requests the client sends.

use bugfield::game::dye::swirl;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, OutboxMail};

use crate::common::{
    Client, OUTFIT, TestServer, game_data, give, held, login, login_main, login_pack, next_named,
    reply_named, server_with,
};

const STARSTONE: u32 = 102;
const RANDOM: u32 = 401;
/// A fixed colorant, (91, 133, 255).
const BLUE: u32 = 823;

async fn unlock(c: &mut Client, outfit_id: u32, index: u32) -> i32 {
    c.send(&pb::OutfitDyeUnlockIndexReq { outfit_id, index })
        .await;
    reply_named(c, "OutfitDyeUnlockIndexRsp")
        .await
        .msg::<pb::OutfitDyeUnlockIndexRsp>()
        .status
}

async fn generic(c: &mut Client, id: u32, outfit: u32) -> i32 {
    c.send(&pb::GenericGameAReq {
        generic_msg_id: id,
        params: vec![pb::CommonParam {
            int_value: outfit.into(),
            ..Default::default()
        }],
        ..Default::default()
    })
    .await;
    reply_named(c, "GenericGameARsp")
        .await
        .msg::<pb::GenericGameARsp>()
        .status
}

/// OUTFIT's slots as the next PackNotice shows them: (index, open).
async fn slots_shown(c: &mut Client) -> Vec<(u32, bool)> {
    loop {
        let pack = next_named(c, "PackNotice").await.msg::<pb::PackNotice>();
        let outfit = pack
            .items
            .iter()
            .find_map(|d| match &d.main_item.as_ref()?.item {
                Some(pb::item_info::Item::Outfit(o)) if o.outfit_id == OUTFIT => Some(o.clone()),
                _ => None,
            });
        if let Some(o) = outfit {
            return o
                .dye_schemes
                .iter()
                .map(|s| (s.scheme_index, s.is_un_lock))
                .collect();
        }
    }
}

async fn mail_outfit(srv: &TestServer, c: &mut Client, player_id: u32) {
    let mail = OutboxMail {
        player_id: Some(player_id),
        sender: "Bugfield".into(),
        title: "Duplicate".into(),
        content: String::new(),
        items: format!("{OUTFIT}:1"),
        keep_days: 30,
        template: None,
    };
    srv.store
        .call(move |db| db.queue_mail(&mail))
        .await
        .unwrap();
    let got = next_named(c, "ReceiveMailNotice")
        .await
        .msg::<pb::ReceiveMailNotice>()
        .mail
        .unwrap();
    c.send(&pb::OperateMailsReq {
        operate_type: pb::MailOperateType::Claim as i32,
        mail_id: got.mail_id,
    })
    .await;
}

/// A duplicate adds the next slot closed, which opens for free; a slot not there is refused.
#[tokio::test]
async fn a_duplicate_adds_a_closed_slot_that_opens_for_free() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(unlock(&mut c, 0, 0).await, Status::BadReq as i32, "empty");
    assert_eq!(
        unlock(&mut c, OUTFIT, 1).await,
        Status::OutfitSchemeIndexNotUnlock as i32,
        "no slot 1"
    );
    assert_eq!(
        unlock(&mut c, OUTFIT, 0).await,
        Status::OutfitSchemeIndexHasUnlocked as i32
    );
    assert_eq!(unlock(&mut c, OUTFIT, 5).await, Status::BadReq as i32);

    mail_outfit(&srv, &mut c, players[0].0.player_id).await;
    assert_eq!(slots_shown(&mut c).await, [(0, true), (1, false)]);
    assert_eq!(unlock(&mut c, OUTFIT, 1).await, Status::Ok as i32);
    assert_eq!(slots_shown(&mut c).await, [(0, true), (1, true)]);
    assert_eq!(
        unlock(&mut c, OUTFIT, 1).await,
        Status::OutfitSchemeIndexHasUnlocked as i32
    );
}

/// A slot not there is bought for 100 Starstones (GenericGameAReq 5 with the outfit).
#[tokio::test]
async fn slots_are_bought_with_starstones() {
    let (srv, players) =
        server_with(&["a"], |db, ps| give(db, ps[0].player_id, STARSTONE, 100)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(generic(&mut c, 5, OUTFIT).await, Status::Ok as i32);
    assert_eq!(slots_shown(&mut c).await, [(0, true), (1, true)]);
    assert_eq!(
        generic(&mut c, 5, OUTFIT).await,
        Status::ItemNotEnough as i32
    );
}

async fn select(c: &mut Client, colorant: u32) -> pb::OutfitColorantSelectRsp {
    c.send(&pb::OutfitColorantSelectReq {
        outfit_id: OUTFIT,
        colorant_item_id: colorant,
    })
    .await;
    reply_named(c, "OutfitColorantSelectRsp").await.msg()
}

async fn dye(
    c: &mut Client,
    uvy: f32,
    scheme_index: u32,
    add_rate_color_index: u32,
) -> pb::OutfitDyeRsp {
    c.send(&pb::OutfitDyeReq {
        outfit_id: OUTFIT,
        uvy,
        scheme_index,
        add_rate_color_index,
        ..Default::default()
    })
    .await;
    reply_named(c, "OutfitDyeRsp").await.msg()
}

async fn save(c: &mut Client, keep: bool) -> pb::OutFitDyeSaveRsp {
    c.send(&pb::OutFitDyeSaveReq {
        outfit_id: OUTFIT,
        scheme_index: 0,
        is_save_dye_result: keep,
        ..Default::default()
    })
    .await;
    reply_named(c, "OutFitDyeSaveRsp").await.msg()
}

fn rgb(c: &pb::PosColor) -> [u8; 3] {
    [c.red, c.green, c.blue].map(|v| v as u8)
}

fn colorants(db: &Db, player_id: u32) {
    give(db, player_id, RANDOM, 2);
    give(db, player_id, BLUE, 1);
}

/// A random colorant answers its palette (the same until refreshed), a dye gives one of the
/// colours the client offers and uses a colorant, saving keeps it in the slot and dropping it
/// does not; a fixed colorant gives its colour; every dye counts.
#[tokio::test]
async fn dyeing_uses_colorants_and_keeps_saved_colours() {
    let (srv, players) = server_with(&["a"], |db, ps| colorants(db, ps[0].player_id)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        dye(&mut c, 0.5, 0, 1).await.status,
        Status::NotDye as i32,
        "no colorant chosen"
    );

    let param = select(&mut c, RANDOM)
        .await
        .param
        .expect("a random colorant's palette");
    assert!((1..=3).contains(&param.picture_id) && swirl::usable(&param.params));
    assert_eq!(
        select(&mut c, RANDOM).await.param,
        Some(param.clone()),
        "kept"
    );
    let refused = dye(&mut c, 0.523, 0, 0).await;
    assert_eq!(
        refused.status,
        Status::RandomDyeStuffNotRandomColor as i32,
        "no colour chosen"
    );
    assert_eq!(
        dye(&mut c, 0.523, 1, 1).await.status,
        Status::OutfitSchemeIndexNotUnlock as i32
    );

    let got = dye(&mut c, 0.523, 0, 1).await;
    assert_eq!(
        (got.status, got.total_guarantee_dye_num),
        (Status::Ok as i32, 1)
    );
    let offered = swirl::candidates(
        &param.params,
        &game_data().dye.palettes[&param.picture_id],
        0.523,
    );
    let colour = got.pos_color.unwrap();
    assert!(
        offered.unwrap().contains(&rgb(&colour)),
        "one of the offered colours"
    );
    let kept = save(&mut c, true).await;
    assert_eq!(
        (kept.pos_color, kept.is_save_dye_result),
        (Some(colour), true)
    );
    assert_eq!(
        save(&mut c, true).await.status,
        Status::NotDye as i32,
        "nothing in hand"
    );

    assert_eq!(select(&mut c, BLUE).await.param, None, "a fixed colorant");
    let blue = dye(&mut c, 0.172, 0, 1).await;
    assert_eq!(
        (rgb(&blue.pos_color.unwrap()), blue.total_guarantee_dye_num),
        ([91, 133, 255], 2)
    );
    assert_eq!(
        save(&mut c, false).await,
        pb::OutFitDyeSaveRsp {
            status: Status::Ok as i32,
            ..Default::default()
        }
    );
    assert_eq!(
        dye(&mut c, 0.172, 0, 1).await.status,
        Status::ItemNotEnough as i32,
        "one BLUE"
    );

    drop(c);
    // Kept over a new login: the count, the colorant in hand, the colour in slot 0.
    let (_, main, notices) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(main.total_guarantee_dye_num, 2);
    let held = main.un_save_outfit_dye_scheme.unwrap();
    assert_eq!(
        (held.outfit_id, held.dye_item_id, held.color),
        (OUTFIT, BLUE, None)
    );
    let outfit = login_pack(&notices)
        .items
        .into_iter()
        .find_map(|d| match d.main_item?.item {
            Some(pb::item_info::Item::Outfit(o)) if o.outfit_id == OUTFIT => Some(o),
            _ => None,
        });
    assert_eq!(outfit.unwrap().dye_schemes[0].colors, [colour]);
}

/// After 5 dyes the next random one is the chosen colour for certain (the client's tip), and the
/// count starts again.
#[tokio::test]
async fn the_next_random_dye_after_five_is_the_chosen_colour() {
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, RANDOM, 1);
        db.put_counter(ps[0].player_id, "dye_count", 5).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let param = select(&mut c, RANDOM).await.param.unwrap();
    let offered = swirl::candidates(
        &param.params,
        &game_data().dye.palettes[&param.picture_id],
        0.3,
    );
    let got = dye(&mut c, 0.3, 0, 4).await;
    assert_eq!(got.total_guarantee_dye_num, 0);
    assert_eq!(rgb(&got.pos_color.unwrap()), offered.unwrap()[3]);
}

/// A fixed colorant counts only below 5 (1 -> 2 -> 3, but 14 stays 14), and is never the sure
/// dye.
#[tokio::test]
async fn a_fixed_dye_does_not_count_once_the_count_is_full() {
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, BLUE, 1);
        db.put_counter(ps[0].player_id, "dye_count", 14).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    select(&mut c, BLUE).await;
    let got = dye(&mut c, 0.425, 0, 1).await; // addRateColorIndex 1
    assert_eq!(
        (rgb(&got.pos_color.unwrap()), got.total_guarantee_dye_num),
        ([91, 133, 255], 14)
    );
}

/// A colour of the player's own (colorant 401 chosen): each uses the colorant and 100
/// Starstones and counts one, below 5 (3 -> 4) and past it (5 -> 14) alike, never the sure dye.
#[tokio::test]
async fn a_custom_colour_uses_the_colorant_and_starstones_and_always_counts() {
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        give(db, pid, RANDOM, 2);
        give(db, pid, STARSTONE, 250);
        db.put_counter(pid, "dye_count", 4).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // `uvy` and the colour, no addRateColorIndex.
    let custom = |[red, green, blue]: [u32; 3]| pb::OutfitDyeReq {
        outfit_id: OUTFIT,
        uvy: 0.523,
        specify_color: Some(pb::PosColor {
            red,
            green,
            blue,
            ..Default::default()
        }),
        ..Default::default()
    };
    c.send(&custom([82, 93, 128])).await;
    let r: pb::OutfitDyeRsp = reply_named(&mut c, "OutfitDyeRsp").await.msg();
    assert_eq!(r.status, Status::NotDye as i32, "no colorant chosen");

    select(&mut c, RANDOM).await;
    // (colour, count after, Starstones and colorants left).
    for (colour, count, left) in [
        ([82, 93, 128], 5, [(STARSTONE, 150), (RANDOM, 1)]),
        ([224, 185, 124], 6, [(STARSTONE, 50), (RANDOM, 0)]),
    ] {
        c.send(&custom(colour)).await;
        let r: pb::OutfitDyeRsp = reply_named(&mut c, "OutfitDyeRsp").await.msg();
        assert_eq!(r.status, Status::Ok as i32);
        let got = rgb(&r.pos_color.unwrap()).map(u32::from);
        assert_eq!((got, r.total_guarantee_dye_num), (colour, count));
        let pack = next_named(&mut c, "PackNotice")
            .await
            .msg::<pb::PackNotice>();
        let mut have: Vec<(u32, i64)> = (pack.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .map(|m| match &m.item {
                Some(pb::item_info::Item::BaseItem(b)) => (m.item_id, b.num),
                _ => (m.item_id, 1),
            })
            .collect();
        have.sort();
        assert_eq!(have, left);
        save(&mut c, true).await;
    }
    c.send(&custom([1, 2, 3])).await;
    let r: pb::OutfitDyeRsp = reply_named(&mut c, "OutfitDyeRsp").await.msg();
    assert_eq!(r.status, Status::ItemNotEnough as i32, "no colorant left");
}

/// Sewing an outfit the player owns adds its next slot, closed, and gives 10 Skin Coupons (the
/// client's tip). Spin 4011013 sews OUTFIT itself (level 1, success 1.0).
#[tokio::test]
async fn sewing_an_owned_outfit_adds_a_slot_and_coupons() {
    const SKIN_COUPON: u32 = 107;
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        give(db, pid, 11, 30);
        for (item, n) in [
            (5_033_005, 4),
            (5_033_007, 1),
            (5_052_003, 2),
            (5_032_020, 3),
        ] {
            give(db, pid, item, n);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::SewingReq { sewing_id: OUTFIT }).await;
    let r: pb::SewingRsp = reply_named(&mut c, "SewingRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    let got: Vec<(u32, i64)> = (r.life_common_result.unwrap().result_items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (m.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect();
    assert_eq!(got, [(OUTFIT, 1), (SKIN_COUPON, 10)]);
    assert_eq!(slots_shown(&mut c).await, [(0, true), (1, false)]);
}

async fn preview(c: &mut Client, outfit_id: u32, uvy: f32) -> pb::OutfitRandomColorRsp {
    c.send(&pb::OutfitRandomColorReq { outfit_id, uvy }).await;
    reply_named(c, "OutfitRandomColorRsp").await.msg()
}

async fn copy(c: &mut Client, outfit_id: u32, scheme: Option<pb::OutfitDyeScheme>) -> i32 {
    c.send(&pb::PhotoShareCopyFashionDyeReq {
        outfit: Some(pb::PhotoShareOutfit {
            outfit_id,
            dye_schemes: scheme,
        }),
        ..Default::default()
    })
    .await;
    reply_named(c, "PhotoShareCopyFashionDyeRsp")
        .await
        .msg::<pb::PhotoShareCopyFashionDyeRsp>()
        .status
}

/// Choosing a colorant, previewing a random colour, buying slots and copying a shared photo's
/// dye: each refusal leaves the bag, the colorant in hand and the slots as they were; the
/// preview uses nothing; a photo's dye costs PhotoWall_CopyDye_Currency (50 Starstones) and
/// replaces that slot's colours.
#[tokio::test]
async fn dye_refusals_previews_and_photo_copies() {
    const NOT_OWNED: u32 = 4_019_999;
    assert_eq!(game_data().dye.copy_price, Some((STARSTONE, 50)));
    let (srv, players) = server_with(&["a"], |db, ps| {
        colorants(db, ps[0].player_id);
        give(db, ps[0].player_id, STARSTONE, 450); // Four slots and one copy
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let pink = pb::PosColor {
        pos: 2,
        red: 250,
        green: 100,
        blue: 200,
    };
    let scheme = |scheme_index| pb::OutfitDyeScheme {
        scheme_index,
        colors: vec![pink],
        ..Default::default()
    };

    // A colorant for an outfit not owned, or an item that is no colorant.
    c.send(&pb::OutfitColorantSelectReq {
        outfit_id: NOT_OWNED,
        colorant_item_id: RANDOM,
    })
    .await;
    let r: pb::OutfitColorantSelectRsp = reply_named(&mut c, "OutfitColorantSelectRsp").await.msg();
    assert_eq!(r.status, Status::CfgNotFound as i32, "not owned");
    assert_eq!(
        select(&mut c, 181).await.status,
        Status::CfgNotFound as i32,
        "a vitality potion"
    );

    // The preview needs a random colorant in hand for that outfit.
    for (colorant, outfit) in [
        (None, OUTFIT),
        (Some(BLUE), OUTFIT),
        (Some(RANDOM), NOT_OWNED),
    ] {
        if let Some(id) = colorant {
            assert_eq!(select(&mut c, id).await.status, Status::Ok as i32);
        }
        let want = if outfit == NOT_OWNED {
            Status::CfgNotFound
        } else {
            Status::RandomDyeStuffNotRandomColor
        };
        assert_eq!(
            preview(&mut c, outfit, 0.3).await.status,
            want as i32,
            "{colorant:?} for {outfit}"
        );
    }
    let param = select(&mut c, RANDOM).await.param.unwrap();
    let offered = swirl::candidates(
        &param.params,
        &game_data().dye.palettes[&param.picture_id],
        0.3,
    )
    .unwrap();
    for _ in 0..3 {
        let p = preview(&mut c, OUTFIT, 0.3).await;
        assert_eq!((p.status, p.outfit_id), (Status::Ok as i32, OUTFIT));
        assert!(
            offered.contains(&rgb(&p.pos_color.unwrap())),
            "an offered colour"
        );
    }

    // Copying a photo's dye: nothing to copy, an outfit not owned, a slot not there yet.
    assert_eq!(copy(&mut c, OUTFIT, None).await, Status::BadReq as i32);
    assert_eq!(
        copy(&mut c, NOT_OWNED, Some(scheme(0))).await,
        Status::CfgNotFound as i32
    );
    assert_eq!(
        copy(&mut c, OUTFIT, Some(scheme(1))).await,
        Status::OutfitSchemeIndexNotUnlock as i32
    );

    // Slots up to the last, then no more.
    for n in 1..=4 {
        assert_eq!(
            generic(&mut c, 5, OUTFIT).await,
            Status::Ok as i32,
            "slot {n}"
        );
    }
    assert_eq!(
        generic(&mut c, 5, OUTFIT).await,
        Status::BadReq as i32,
        "all 5 there"
    );
    assert_eq!(
        copy(&mut c, OUTFIT, Some(scheme(5))).await,
        Status::OutfitSchemeIndexNotUnlock as i32,
        "past the last"
    );

    assert_eq!(
        copy(&mut c, OUTFIT, Some(scheme(2))).await,
        Status::Ok as i32
    );
    assert_eq!(
        copy(&mut c, OUTFIT, Some(scheme(3))).await,
        Status::ItemNotEnough as i32,
        "the 50 Starstones went"
    );

    drop(c);
    let (_, main, notices) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        [STARSTONE, RANDOM, BLUE].map(|i| held(&notices, i)),
        [0, 2, 1],
        "only the slots and one copy paid; previews use no colorant"
    );
    assert_eq!(main.total_guarantee_dye_num, 0, "previews are no dyes");
    let outfit = login_pack(&notices)
        .items
        .into_iter()
        .find_map(|d| match d.main_item?.item {
            Some(pb::item_info::Item::Outfit(o)) if o.outfit_id == OUTFIT => Some(o),
            _ => None,
        })
        .unwrap();
    let slots: Vec<(u32, bool, Vec<pb::PosColor>)> = (outfit.dye_schemes.into_iter())
        .map(|s| (s.scheme_index, s.is_un_lock, s.colors))
        .collect();
    assert_eq!(
        slots,
        [
            (0, true, vec![]),
            (1, true, vec![]),
            (2, true, vec![pink]),
            (3, true, vec![]),
            (4, true, vec![]),
        ]
    );
}

/// A photo's colours are checked before anything is paid: a dye position past 6, a position
/// twice, or a channel past 255 is BAD_REQ and the slot keeps its colours; seven positions
/// (0-6) are taken. Dyeing a position past 6 is refused the same way, with no colorant used.
#[tokio::test]
async fn a_photos_colours_and_a_dyes_position_are_checked() {
    let (srv, players) = server_with(&["a"], |db, ps| {
        colorants(db, ps[0].player_id);
        give(db, ps[0].player_id, STARSTONE, 50); // One copy
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let at = |pos, red, green, blue| pb::PosColor {
        pos,
        red,
        green,
        blue,
    };
    let slot0 = |colors| {
        Some(pb::OutfitDyeScheme {
            scheme_index: 0,
            colors,
            ..Default::default()
        })
    };
    for (colors, why) in [
        (vec![at(7, 1, 2, 3)], "position 7"),
        (vec![at(u32::MAX, 1, 2, 3)], "a huge position"),
        (vec![at(1, 1, 2, 3), at(1, 4, 5, 6)], "position 1 twice"),
        (vec![at(0, 256, 0, 0)], "red past 255"),
        (vec![at(0, 0, 0, u32::MAX)], "blue far past 255"),
        (
            (0..8).map(|p| at(p % 7, 0, 0, 0)).collect(),
            "eight colours",
        ),
    ] {
        assert_eq!(
            copy(&mut c, OUTFIT, slot0(colors)).await,
            Status::BadReq as i32,
            "{why}"
        );
    }
    assert!(
        crate::common::try_named(&mut c, "PackNotice", 300)
            .await
            .is_none(),
        "nothing paid"
    );
    let all: Vec<pb::PosColor> = (0..7).map(|p| at(p, 255, 0, 255)).collect();
    assert_eq!(
        copy(&mut c, OUTFIT, slot0(all.clone())).await,
        Status::Ok as i32
    );
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(crate::common::held_in(&pack, STARSTONE), 0, "the copy paid");

    assert_eq!(select(&mut c, BLUE).await.status, Status::Ok as i32);
    for pos in [7, 100] {
        c.send(&pb::OutfitDyeReq {
            outfit_id: OUTFIT,
            pos,
            ..Default::default()
        })
        .await;
        let r: pb::OutfitDyeRsp = reply_named(&mut c, "OutfitDyeRsp").await.msg();
        assert_eq!(r.status, Status::BadReq as i32, "dye position {pos}");
    }
    c.send(&pb::OutfitDyeReq {
        outfit_id: OUTFIT,
        pos: 6,
        ..Default::default()
    })
    .await;
    let r: pb::OutfitDyeRsp = reply_named(&mut c, "OutfitDyeRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32, "position 6");
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(
        crate::common::held_in(&pack, BLUE),
        0,
        "one colorant, for the dye that went"
    );
}
