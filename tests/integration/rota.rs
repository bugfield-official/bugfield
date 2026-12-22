//! Rota Featured (game::rota): ten items for Skin Coupons, the wish, duplicates, and what stays
//! out of the pool.

use std::collections::HashSet;

use bugfield::game::rota::Kind;
use bugfield::log::unix_now;
use bugfield::proto::pb::{self, item_info::Item};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, PlayerRow, System};

use crate::common::{
    Client, game_data, give, give_outfit, held_in, login, login_pack, next_named, reply_named,
    server_with, try_named,
};

const ROTA: u32 = 4000;
const COUPON: u32 = 107;
const PRICE: i64 = 3600;
const FASHION_POOL: u32 = 40_004;
const GOLD_POOL: u32 = 40_003;
/// Offered for the wish at any time: a gold weapon and a fashion item.
const WISH_WEAPON: u32 = 1_103_506;
const WISH_FASHION: u32 = 4_200_263;
const OK: i32 = Status::Ok as i32;

/// Coupons for `tens` pulls.
fn coupons(tens: i64) -> impl Fn(&Db, &[PlayerRow]) {
    move |db, p| give(db, p[0].player_id, COUPON, tens * PRICE)
}

/// The banner as the player has it, with a wish and its chance.
fn wished(db: &Db, player_id: u32, item: u32, percent: u32) {
    let info = pb::GachaInfo {
        gacha_id: ROTA,
        gacha_times: 20,
        optional_up_item: item,
        optional_value: percent,
        ..Default::default()
    };
    let info = info.encode_to_vec();
    db.put_record(player_id, System::Gachas, 0, ROTA.into(), &info)
        .unwrap();
}

async fn pull(c: &mut Client, is_single: bool) -> pb::GachaRsp {
    let gacha_id = ROTA;
    c.send(&pb::GachaReq {
        gacha_id,
        is_single,
    })
    .await;
    reply_named(c, "GachaRsp").await.msg()
}

async fn wish(
    c: &mut Client,
    gacha_id: u32,
    poo_id: u32,
    item_id: u32,
) -> pb::OptionalUpPoolItemRsp {
    c.send(&pb::OptionalUpPoolItemReq {
        gacha_id,
        poo_id,
        item_id,
    })
    .await;
    reply_named(c, "OptionalUpPoolItemRsp").await.msg()
}

/// The banner in the list: pulls, wish and its chance.
async fn listed(c: &mut Client) -> (u32, u32, u32) {
    c.send(&pb::GachaListReq {}).await;
    let r: pb::GachaListRsp = next_named(c, "GachaListRsp").await.msg();
    let rota = r.gachas.into_iter().find(|g| g.gacha_id == ROTA);
    let rota = rota.expect("listed");
    (rota.gacha_times, rota.optional_up_item, rota.optional_value)
}

fn ids(r: &pb::GachaRsp) -> Vec<u32> {
    let id = |d: &pb::ItemDetail| d.main_item.as_ref().unwrap().item_id;
    r.items.iter().map(id).collect()
}

fn fashion(r: &pb::GachaRsp) -> usize {
    let is_fashion = |id: &u32| Kind::of(game_data(), *id) == Some(Kind::Fashion);
    ids(r).iter().filter(|id| is_fashion(id)).count()
}

/// Ten items of the banner's pools, fashion among them, each with its quality; the coupons are
/// spent and the bag's notice has what came. The history and the count are kept.
#[tokio::test]
async fn ten_items_for_coupons() {
    let (srv, players) = server_with(&["a"], coupons(2)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(listed(&mut c).await, (0, 0, 0));
    let r = pull(&mut c, false).await;
    assert_eq!((r.status, r.items.len()), (OK, 10));
    let info = r.info.unwrap();
    assert_eq!(
        (info.gacha_id, info.gacha_times, info.guarantee),
        (ROTA, 10, 0)
    );
    assert_eq!((info.optional_up_item, info.optional_value), (0, 5));
    assert!(fashion(&r) >= 1);

    let data = game_data();
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    for d in &r.items {
        let main = d.main_item.as_ref().unwrap();
        assert!(Kind::of(data, main.item_id).is_some(), "{main:?}");
        assert_eq!(d.extra_quality, data.items.quality(main.item_id));
        let mut shown = pack.items.iter().filter_map(|i| i.main_item.as_ref());
        match main.item.as_ref().unwrap() {
            Item::Weapon(w) => {
                assert_eq!(w.star, 1);
                assert!(shown.any(|i| i.item.as_ref() == main.item.as_ref()));
            }
            _ => assert!(shown.any(|i| i.item_id == main.item_id)),
        }
    }
    let twice = ids(&r).len() - ids(&r).into_iter().collect::<HashSet<_>>().len();
    assert!(twice == 0 || held_in(&pack, COUPON) >= PRICE);

    for (page, count) in [(1, 5), (2, 5), (3, 0)] {
        c.send(&pb::GachaRecordReq {
            gacha_id: ROTA,
            page,
        })
        .await;
        let h: pb::GachaRecordRsp = next_named(&mut c, "GachaRecordRsp").await.msg();
        assert_eq!((h.total_page, h.records.len()), (2, count));
        assert!(h.records.iter().all(|r| r.gacha_id == ROTA));
    }
    drop(c);
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(listed(&mut c).await, (10, 0, 5));
    let bag = login_pack(&frames);
    for id in ids(&r) {
        let has = |i: &pb::ItemDetail| i.main_item.as_ref().unwrap().item_id == id;
        let weapon = matches!(
            Kind::of(data, id),
            Some(Kind::GoldWeapon | Kind::PurpleWeapon)
        );
        assert!(weapon || bag.items.iter().any(has), "{id} is kept");
    }
}

/// One at a time, or without the coupons: refused, and nothing changes.
#[tokio::test]
async fn pulls_that_are_refused() {
    let short = |db: &Db, p: &[PlayerRow]| give(db, p[0].player_id, COUPON, PRICE - 1);
    let (srv, players) = server_with(&["a"], short).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (single, status) in [(true, Status::BadReq), (false, Status::ItemNotEnough)] {
        let r = pull(&mut c, single).await;
        assert_eq!((r.status, r.items.len()), (status as i32, 0));
        assert!(try_named(&mut c, "PackNotice", 200).await.is_none());
    }
    assert_eq!(listed(&mut c).await, (0, 0, 0));
}

/// Every fashion item owned: each that comes pays 10 coupons and shows its dye slots; other
/// items pay nothing.
#[tokio::test]
async fn owned_fashion_pays_coupons() {
    let data = game_data();
    let (srv, players) = server_with(&["a"], |db, p| {
        coupons(3)(db, p);
        for item in data.gacha.pool(FASHION_POOL) {
            give_outfit(db, p[0].player_id, item.item_id);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut left = 3 * PRICE;
    for _ in 0..3 {
        let r = pull(&mut c, false).await;
        left += 10 * fashion(&r) as i64 - PRICE;
        for d in &r.items {
            let main = d.main_item.as_ref().unwrap();
            let paid: Vec<_> = (d.transformed_item.iter())
                .map(|i| match i.item.as_ref() {
                    Some(Item::BaseItem(b)) => (b.item_id, b.num),
                    other => panic!("{other:?}"),
                })
                .collect();
            match main.item.as_ref().unwrap() {
                Item::Outfit(o) => {
                    assert_eq!(paid, [(COUPON, 10)]);
                    assert!(o.dye_schemes.len() >= 2, "the slot the copy added");
                    assert!(!main.is_new);
                }
                _ => assert!(paid.is_empty(), "{main:?}"),
            }
        }
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        assert_eq!(held_in(&pack, COUPON), left);
    }
}

/// A wish starts at 5 percent. What is not offered is refused and changes nothing.
#[tokio::test]
async fn an_item_is_wished_for() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let none = listed(&mut c).await;
    assert_eq!((none.0, none.1), (0, 0));

    let data = game_data();
    let now = unix_now();
    let of = |pool: u32, offered: bool| {
        let mut items = data.gacha.pool(pool).iter();
        items
            .find(|i| i.offered_at(now) == offered)
            .unwrap()
            .item_id
    };
    for (gacha, pool, item, status) in [
        (0, 0, 0, Status::CfgNotFound),
        (2000, GOLD_POOL, WISH_WEAPON, Status::CfgNotFound),
        (ROTA, 0, WISH_WEAPON, Status::GachaItemNotExist),
        (ROTA, FASHION_POOL, WISH_WEAPON, Status::GachaItemNotExist),
        (ROTA, FASHION_POOL, 0, Status::GachaItemNotExist),
        (
            ROTA,
            GOLD_POOL,
            of(GOLD_POOL, false),
            Status::GachaItemNotExist,
        ),
        (
            ROTA,
            FASHION_POOL,
            of(FASHION_POOL, false),
            Status::GachaItemNotExist,
        ),
    ] {
        let r = wish(&mut c, gacha, pool, item).await;
        assert_eq!(r.status, status as i32, "{item} of {pool} on {gacha}");
    }
    assert_eq!(listed(&mut c).await, none);

    let r = wish(&mut c, ROTA, GOLD_POOL, WISH_WEAPON).await;
    let info = r.info.unwrap();
    assert_eq!(r.status, OK);
    assert_eq!(
        (info.optional_up_item, info.optional_value),
        (WISH_WEAPON, 5)
    );
    assert_eq!(listed(&mut c).await, (0, WISH_WEAPON, 5));
}

/// A wish stays as it is until it comes, whatever its chance: another and the same again are
/// refused, after logging in again too.
#[tokio::test]
async fn a_wish_cannot_be_changed() {
    let (srv, players) = server_with(&["new", "grown"], |db, p| {
        wished(db, p[0].player_id, WISH_FASHION, 5);
        wished(db, p[1].player_id, WISH_FASHION, 25);
    })
    .await;
    for (p, percent) in players.iter().zip([5, 25]) {
        for _ in 0..2 {
            let (mut c, _) = login(srv.gate, &p.0, &p.1).await;
            for (pool, item) in [(GOLD_POOL, WISH_WEAPON), (FASHION_POOL, WISH_FASHION)] {
                let r = wish(&mut c, ROTA, pool, item).await;
                assert_eq!(r.status, Status::BadReq as i32, "{item} at {percent}");
                assert_eq!(listed(&mut c).await, (20, WISH_FASHION, percent));
            }
        }
    }
}

/// At 100 percent the wish comes, once, and is over, and the next can be made; a wish for
/// fashion is the fashion of its ten.
#[tokio::test]
async fn a_wish_comes_true() {
    let (srv, players) = server_with(&["weapon", "fashion"], |db, p| {
        for (p, item) in p.iter().zip([WISH_WEAPON, WISH_FASHION]) {
            wished(db, p.player_id, item, 100);
            give(db, p.player_id, COUPON, PRICE);
        }
    })
    .await;
    for (p, item) in players.iter().zip([WISH_WEAPON, WISH_FASHION]) {
        let (mut c, _) = login(srv.gate, &p.0, &p.1).await;
        let r = pull(&mut c, false).await;
        assert!(ids(&r).contains(&item), "{:?}", ids(&r));
        assert!(fashion(&r) >= 1);
        let info = r.info.unwrap();
        assert_eq!((info.gacha_times, info.optional_up_item), (30, 0));
        assert_eq!(info.optional_value, 5);
        drop(c);
        let (mut c, _) = login(srv.gate, &p.0, &p.1).await;
        assert_eq!(listed(&mut c).await, (30, 0, 5));
        let r = wish(&mut c, ROTA, GOLD_POOL, WISH_WEAPON).await;
        assert_eq!(r.status, OK, "the next wish");
        assert_eq!(listed(&mut c).await, (30, WISH_WEAPON, 5));
    }
}

/// Each ten without the wish adds 5 percent; the ten that has it, by its chance or drawn, ends
/// it.
#[tokio::test]
async fn a_wish_grows_until_it_comes() {
    let (srv, players) = server_with(&["a"], |db, p| {
        coupons(20)(db, p);
        wished(db, p[0].player_id, WISH_WEAPON, 5);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut percent = 5;
    for _ in 0..20 {
        let r = pull(&mut c, false).await;
        let info = r.info.as_ref().unwrap();
        if ids(&r).contains(&WISH_WEAPON) {
            assert_eq!((info.optional_up_item, info.optional_value), (0, 5));
            return;
        }
        percent += 5;
        assert_eq!(info.optional_up_item, WISH_WEAPON);
        assert_eq!(info.optional_value, percent);
    }
    panic!("a wish at 100 percent did not come");
}

/// A new player gets no weapon of a family still to be found, but for those offered for the
/// wish, which open their family for the pulls after; and nothing whose time is still to come.
#[tokio::test]
async fn weapons_to_be_found_stay_out() {
    let (srv, players) = server_with(&["a"], coupons(30)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let data = game_data();
    let now = unix_now();
    let rota = data.gacha.banner(ROTA).unwrap();
    let pool: Vec<_> = (rota.pools.iter())
        .flat_map(|&p| data.gacha.pool(p))
        .collect();
    let family = |id: u32| data.weapon_locks.family(id);
    assert!(pool.iter().any(|i| family(i.item_id).is_some()), "some are");
    let mut had = HashSet::new();
    for _ in 0..30 {
        let got = ids(&pull(&mut c, false).await);
        for &id in &got {
            let item = pool.iter().find(|i| i.item_id == id).expect("of its pools");
            let found = family(id).is_none_or(|f| f.iter().any(|tier| had.contains(tier)));
            assert!(found || item.offered_at(now), "{id}");
            assert!(item.opens.is_none_or(|t| t <= now), "{id}");
        }
        had.extend(got);
    }
}
