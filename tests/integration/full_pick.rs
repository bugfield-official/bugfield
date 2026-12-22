//! The full pick (game::full_pick): a Salvager of the player's choice after 300 pulls on Regular
//! Recruitment, once.

use bugfield::gamedata::gacha::{Banner, LIMITED};
use bugfield::log::unix_now;
use bugfield::proto::pb::{self, item_info::Item as Kind};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, System};

use crate::common::{
    Client, game_data, give, login, login_main, next_named, reply_named, server_with,
};

const BEGINNER: u32 = 1000;
const REGULAR: u32 = 2000;
const ROTA: u32 = 4000;
const TICKET: u32 = 104;
const STARDUST: u32 = 111;
/// The pulls the pick takes.
const PULLS: u32 = 300;
/// An SR Salvager of the same banner.
const SR_SALVAGER: u32 = 102_001;

/// The Salvagers to choose from.
fn choices() -> Vec<u32> {
    let pick = game_data().gacha.banner(REGULAR).unwrap().full_pick;
    (game_data().gacha).pool_items(pick.unwrap().pool, unix_now())
}

/// This many pulls done on a banner.
fn pulled(db: &Db, player_id: u32, gacha_id: u32, gacha_times: u32) {
    let info = pb::GachaInfo {
        gacha_id,
        gacha_times,
        ..Default::default()
    };
    db.put_record(
        player_id,
        System::Gachas,
        0,
        gacha_id.into(),
        &info.encode_to_vec(),
    )
    .unwrap();
}

async fn choose(c: &mut Client, gacha_id: u32, item_id: u32) -> pb::GachaFullPickRsp {
    c.send(&pb::GachaFullPickReq { gacha_id, item_id }).await;
    reply_named(c, "GachaFullPickRsp").await.msg()
}

/// The banner in the list: pulls, picked, pulls left on the pity.
async fn regular(c: &mut Client) -> (u32, bool, u32) {
    c.send(&pb::GachaListReq {}).await;
    let r: pb::GachaListRsp = reply_named(c, "GachaListRsp").await.msg();
    let info = r.gachas.into_iter().find(|g| g.gacha_id == REGULAR);
    let info = info.expect("listed");
    (info.gacha_times, info.has_full_pick, info.guarantee)
}

/// The items and counts of a list.
fn counts(items: &[pb::ItemInfo]) -> Vec<(u32, i64)> {
    let count = |i: &pb::ItemInfo| match &i.item {
        Some(Kind::BaseItem(b)) => Some((i.item_id, b.num)),
        _ => None,
    };
    items.iter().filter_map(count).collect()
}

/// Every choice comes as a whole new character, for nothing: no ticket, no Skin Coupons, no
/// pull, no line in the history. It is there after logging in again, and the pick is used.
#[tokio::test]
async fn each_choice_can_be_picked_once() {
    let names: Vec<String> = choices().iter().map(u32::to_string).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, p| {
        for p in p {
            pulled(db, p.player_id, REGULAR, PULLS);
            give(db, p.player_id, TICKET, 1);
        }
    })
    .await;
    for ((p, token), item) in players.iter().zip(choices()) {
        let (mut c, _) = login(srv.gate, p, token).await;
        let before = regular(&mut c).await;
        assert_eq!((before.0, before.1), (PULLS, false), "{item}");

        let r = choose(&mut c, REGULAR, item).await;
        assert_eq!((r.status, r.item.len()), (Status::Ok as i32, 1), "{item}");
        let main = r.item[0].main_item.as_ref().unwrap();
        let Some(Kind::Character(new)) = &main.item else {
            panic!("a character: {main:?}");
        };
        assert_eq!((main.item_id, new.character_id), (item, item));
        assert_eq!((new.level, new.star, r.item[0].extra_quality), (1, 0, 4));
        assert!(r.item[0].extras.is_empty() && r.item[0].transformed_item.is_empty());
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        assert!(pack.items.contains(&r.item[0]), "{item}");
        let held = |d: &pb::ItemDetail| d.main_item.as_ref().map(|i| i.item_id);
        assert!(!pack.items.iter().any(|d| held(d) == Some(TICKET)));

        assert_eq!(regular(&mut c).await, (PULLS, true, before.2));
        c.send(&pb::GachaRecordReq {
            gacha_id: REGULAR,
            page: 1,
        })
        .await;
        let history: pb::GachaRecordRsp = reply_named(&mut c, "GachaRecordRsp").await.msg();
        assert_eq!(history.records, []);

        drop(c);
        let (mut c, main, _) = login_main(srv.gate, p, token).await;
        assert!(main.characters.iter().any(|ch| ch.character_id == item));
        for again in choices() {
            let r = choose(&mut c, REGULAR, again).await;
            assert_eq!(r.status, Status::GachaAlreadyFullPick as i32, "{again}");
        }
        assert_eq!(regular(&mut c).await, (PULLS, true, before.2));
    }
}

/// A Salvager the player has pays as a duplicate: 3 Promotion Certificates and 16 Stardust below
/// 5 stars, 40 Stardust at 5. No Skin Coupons.
#[tokio::test]
async fn an_owned_choice_pays_as_a_duplicate() {
    let item = choices()[0];
    let certificate = game_data().characters[&item].repeat_item;
    let cases = [
        (1, vec![(certificate, 3)], 16),
        (4, vec![(certificate, 3)], 16),
        (5, vec![], 40),
    ];
    let (srv, players) = server_with(&["one", "four", "five"], |db, p| {
        for (p, (star, ..)) in p.iter().zip(&cases) {
            pulled(db, p.player_id, REGULAR, PULLS + 540);
            let owned = pb::Character {
                character_id: item,
                star: *star,
                ..Default::default()
            };
            db.put_character(p.player_id, item, &owned.encode_to_vec())
                .unwrap();
        }
    })
    .await;
    for ((p, token), (star, certificates, stardust)) in players.iter().zip(&cases) {
        let (mut c, _) = login(srv.gate, p, token).await;
        let r = choose(&mut c, REGULAR, item).await;
        assert_eq!(r.status, Status::Ok as i32, "star {star}");
        let got = &r.item[0];
        assert_eq!(&counts(&got.transformed_item), certificates, "star {star}");
        assert_eq!(counts(&got.extras), [(STARDUST, *stardust)], "star {star}");
        let (pulls, picked, _) = regular(&mut c).await;
        assert_eq!((pulls, picked), (PULLS + 540, true), "star {star}");
    }
}

/// The 300th pull brings the pick, not the one before.
#[tokio::test]
async fn the_pick_comes_with_the_last_pull() {
    let (srv, players) = server_with(&["a"], |db, p| {
        pulled(db, p[0].player_id, REGULAR, PULLS - 1);
        give(db, p[0].player_id, TICKET, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let item = choices()[1];
    let r = choose(&mut c, REGULAR, item).await;
    assert_eq!(r.status, Status::GachaFullPickNotExist as i32);
    let (pulls, picked, _) = regular(&mut c).await;
    assert_eq!((pulls, picked), (PULLS - 1, false));

    c.send(&pb::GachaReq {
        gacha_id: REGULAR,
        is_single: true,
    })
    .await;
    let r: pb::GachaRsp = reply_named(&mut c, "GachaRsp").await.msg();
    assert_eq!(r.info.unwrap().gacha_times, PULLS);
    let r = choose(&mut c, REGULAR, item).await;
    assert_eq!(r.status, Status::Ok as i32);
}

/// Refusals keep the pick and give nothing: a banner that isn't open or has no pick, however
/// many pulls it had, and what is not among the choices.
#[tokio::test]
async fn picks_that_are_refused() {
    let now = unix_now();
    let limited = |open: bool| {
        let is = |b: &&Banner| b.kind == LIMITED && b.open_at(now) == open;
        game_data().gacha.banners.iter().find(is).unwrap().id
    };
    let (running, over) = (limited(true), limited(false));
    let (srv, players) = server_with(&["a"], |db, p| {
        for banner in [REGULAR, BEGINNER, ROTA, running, over] {
            pulled(db, p[0].player_id, banner, PULLS);
        }
    })
    .await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let item = choices()[0];
    let footage = (game_data().gacha.banner(REGULAR).unwrap().pools.iter())
        .flat_map(|&pool| game_data().gacha.pool_items(pool, now))
        .find(|i| !game_data().characters.contains_key(i))
        .unwrap();
    for (banner, item, status) in [
        (0, 0, Status::GachaErr),
        (1, item, Status::GachaErr),
        (over, item, Status::GachaErr),
        (BEGINNER, item, Status::GachaFullPickNotExist),
        (ROTA, item, Status::GachaFullPickNotExist),
        (running, item, Status::GachaFullPickNotExist),
        (REGULAR, 0, Status::GachaItemNotExist),
        (REGULAR, SR_SALVAGER, Status::GachaItemNotExist),
        (REGULAR, footage, Status::GachaItemNotExist),
        (REGULAR, TICKET, Status::GachaItemNotExist),
    ] {
        let r = choose(&mut c, banner, item).await;
        assert_eq!(r.status, status as i32, "{item} of {banner}");
        assert_eq!(r.item, [], "{item} of {banner}");
    }
    let (pulls, picked, _) = regular(&mut c).await;
    assert_eq!((pulls, picked), (PULLS, false));
    drop(c);
    let (mut c, after, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(after.characters, main.characters);
    assert_eq!(
        choose(&mut c, REGULAR, item).await.status,
        Status::Ok as i32
    );
}
