use std::sync::Arc;

use bugfield::game::periods::Period;
use bugfield::gamedata::GameData;
use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, ShopGridRow};
use prost::Message;

use crate::common::{
    Client, data_dir, game_data, give, held, login, login_main, next_named, reply_named, server,
    server_on_data, server_with, settings,
};

fn counts(p: &pb::PackNotice) -> Vec<(u32, i64)> {
    p.items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .filter_map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some((i.item_id, b.num)),
            _ => None,
        })
        .collect()
}

const BOOK: u32 = 191; // EXP book: shop 600, grid 219, 4 x currency 112, 50 a month
const COIN: u32 = 112;

fn buy(n: u32) -> pb::ShopBuyReq {
    pb::ShopBuyReq {
        shop_id: 600,
        grid_id: 219,
        buy_times: n,
        item_id: BOOK,
    }
}

#[tokio::test]
async fn buying_spends_the_price_and_counts_the_limit() {
    // "rich" has 10 coins, "poor" none.
    let (srv, players) = server_with(&["poor", "rich"], |db, ps| {
        give(db, ps[1].player_id, COIN, 10)
    })
    .await;
    let (mut poor, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    // The shop lists the grid with its offer.
    poor.send(&pb::ShopInfoReq { shop_id: 600 }).await;
    let info = poor.recv_one().await.msg::<pb::ShopInfoRsp>();
    let g = info.grids.iter().find(|g| g.grid_id == 219).unwrap();
    assert_eq!(
        (g.id, g.pool_id, g.pool_index, g.buy_times),
        (600, 678, 1, 0)
    );

    // No currency: refused.
    poor.send(&buy(1)).await;
    assert_eq!(
        poor.recv_one().await.msg::<pb::ShopBuyRsp>().status,
        Status::ItemNotEnough as i32
    );

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    c.send(&buy(2)).await;
    let got = c.recv(2).await;
    let rsp = got[0].msg::<pb::ShopBuyRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    assert_eq!(rsp.grids.unwrap().buy_times, 2);
    let gained = rsp.items[0].main_item.as_ref().unwrap();
    assert_eq!(gained.item_id, BOOK);
    let pack = got[1].msg::<pb::PackNotice>();
    let mut totals = counts(&pack);
    totals.sort();
    assert_eq!(totals, [(COIN, 2), (BOOK, 2)], "8 spent, 2 books");

    // The month's limit is 50: 2 + 49 is too many.
    c.send(&buy(49)).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::ShopBuyRsp>().status,
        Status::ShopGridBuyNumLimit as i32
    );
    // The count is kept.
    c.send(&pb::ShopInfoReq { shop_id: 600 }).await;
    let info = c.recv_one().await.msg::<pb::ShopInfoRsp>();
    let g = info.grids.iter().find(|g| g.grid_id == 219).unwrap();
    assert_eq!(g.buy_times, 2);

    // The wrong item, and a real-money product.
    c.send(&pb::ShopBuyReq {
        item_id: 4_011_013,
        ..buy(1)
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::ShopBuyRsp>().status,
        Status::BadReq as i32
    );
    // A rhombite pack (real money): added for free, as the task allows.
    c.send(&pb::ShopBuyReq {
        shop_id: 100,
        grid_id: 1,
        buy_times: 1,
        item_id: 0,
    })
    .await;
    let topup = c.recv_one().await.msg::<pb::ShopBuyRsp>();
    assert_eq!(topup.status, Status::Ok as i32);
    let got: Vec<u32> = topup
        .items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect();
    assert!(got.contains(&108), "rhombites: {got:?}");
}

const STARSTONE: u32 = 102;
const SKIN_COUPON: u32 = 107;

/// Shop 500's grid 3: 3 Skin Coupons for 1 Starstone, no limit per period.
fn coupons(n: u32) -> pb::ShopBuyReq {
    pb::ShopBuyReq {
        shop_id: 500,
        grid_id: 3,
        buy_times: n,
        item_id: SKIN_COUPON,
    }
}

/// One purchase buys at most ShopBuy_Item_MaxNum (9999), even from a grid without a limit:
/// 9999 at once is paid and given in full; one more, or any larger count, is
/// SHOP_SINGLE_BUY_NUM_LIMIT with nothing spent or counted.
#[tokio::test]
async fn one_purchase_buys_at_most_9999() {
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, STARSTONE, 10_000)
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for n in [10_000, 1 << 31, u32::MAX] {
        c.send(&coupons(n)).await;
        let rsp: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
        assert_eq!(rsp.status, Status::ShopSingleBuyNumLimit as i32, "{n}");
    }
    assert_eq!(listed(&mut c, 500, 3).await, (503, 0), "nothing counted");

    c.send(&coupons(9999)).await;
    let rsp: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
    assert_eq!(rsp.status, Status::Ok as i32);
    assert_eq!(rsp.grids.unwrap().buy_times, 9999);
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    let mut totals = counts(&pack);
    totals.sort();
    assert_eq!(totals, [(STARSTONE, 1), (SKIN_COUPON, 29_997)]);

    drop(c);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, STARSTONE), 1, "kept after relogin");
    assert_eq!(held(&frames, SKIN_COUPON), 29_997);
}

/// A count that would wrap the period's tally past u32 is still refused: at the most one
/// purchase allows (9999) it is the grid's limit (SHOP_GRID_BUY_NUM_LIMIT), above that the
/// single-purchase limit; either way the tally and the coins stay as they were.
#[tokio::test]
async fn a_count_past_a_grids_limit_is_refused_at_any_size() {
    let (srv, players) = server_with(&["a"], |db, ps| give(db, ps[0].player_id, COIN, 10)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&buy(2)).await;
    let rsp: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
    assert_eq!(rsp.status, Status::Ok as i32);

    for (n, refused) in [
        (9999, Status::ShopGridBuyNumLimit),
        (u32::MAX - 1, Status::ShopSingleBuyNumLimit), // 2 + this wraps to 0
        (u32::MAX, Status::ShopSingleBuyNumLimit),
    ] {
        c.send(&buy(n)).await;
        let rsp: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
        assert_eq!(rsp.status, refused as i32, "{n}");
    }
    assert_eq!(listed(&mut c, 600, 219).await.1, 2, "the tally is kept");
    drop(c);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, COIN), 2, "only the first purchase paid");
    assert_eq!(held(&frames, BOOK), 2);
}

/// A real-money product outside the top-up shop costs rhombites at the top-up rate (Price /
/// 10): shop 200's pack (Price 3000) costs 300, and without them it is ITEM_NOT_ENOUGH.
#[tokio::test]
async fn other_real_money_products_cost_rhombites() {
    const RHOMBITE: u32 = 108;
    let (srv, players) = server_with(&["poor", "rich"], |db, ps| {
        give(db, ps[1].player_id, RHOMBITE, 350)
    })
    .await;
    let pack = pb::ShopBuyReq {
        shop_id: 200,
        grid_id: 1,
        buy_times: 1,
        item_id: 0,
    };
    let (mut poor, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    poor.send(&pack).await;
    let refused = poor.recv_one().await.msg::<pb::ShopBuyRsp>();
    assert_eq!(refused.status, Status::ItemNotEnough as i32);

    let (mut rich, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    rich.send(&pack).await;
    let got = rich.recv_one().await.msg::<pb::ShopBuyRsp>();
    assert_eq!(got.status, Status::Ok as i32);
    let pack_notice = rich.recv_one().await.msg::<pb::PackNotice>();
    let left = counts(&pack_notice)
        .into_iter()
        .find(|&(id, _)| id == RHOMBITE)
        .map(|(_, n)| n);
    assert_eq!(
        left,
        Some(350 - 300 + 300),
        "300 paid, the pack's 300 gained"
    );
}

/// A gift pack bought is open: the reply and the bag have what it holds, never the pack. The Daily
/// Free Gift Pack holds 1000 gold, 2 Small Energy Drinks and 2 Heartfelt Candies, once a day.
#[tokio::test]
async fn gift_packs_open_as_they_are_bought() {
    const DAILY: u32 = 6_020_010;
    const HOLDS: [(u32, i64); 3] = [(101, 1000), (190, 2), (1501, 2)];
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, 1501, 3)).await;
    let (row, token) = &players[0];
    let (mut c, before) = login(srv.gate, row, token).await;
    let daily = pb::ShopBuyReq {
        shop_id: 400,
        grid_id: 1,
        buy_times: 1,
        item_id: DAILY,
    };
    c.send(&daily).await;
    let r: pb::ShopBuyRsp = next_named(&mut c, "ShopBuyRsp").await.msg();
    let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(
        (r.status, r.grids.unwrap().buy_times),
        (Status::Ok as i32, 1)
    );
    let gained = pb::PackNotice {
        items: r.items,
        ..Default::default()
    };
    let mut gained = counts(&gained);
    gained.sort_unstable();
    assert_eq!(gained, HOLDS);
    let mut totals = counts(&bag);
    totals.sort_unstable();
    let want = HOLDS.map(|(item, n)| (item, held(&before, item) + n));
    assert_eq!(totals, want, "the pack is not among them");
    c.send(&daily).await;
    let r: pb::ShopBuyRsp = next_named(&mut c, "ShopBuyRsp").await.msg();
    assert_eq!(r.status, Status::ShopGridBuyNumLimit as i32);
}

/// Starstones short of a price are made up with rhombites, one each: ten recruit tickets
/// (shop 500, 150 starstones each) with 900 starstones take those and 600 rhombites; with too
/// few rhombites as well, ITEM_NOT_ENOUGH and nothing is spent.
#[tokio::test]
async fn rhombites_make_up_missing_starstones() {
    const STARSTONE: u32 = 102;
    const RHOMBITE: u32 = 108;
    const TICKET: u32 = 104;
    let (srv, players) = server_with(&["short", "enough"], |db, ps| {
        give(db, ps[0].player_id, STARSTONE, 900);
        give(db, ps[0].player_id, RHOMBITE, 599);
        give(db, ps[1].player_id, STARSTONE, 900);
        give(db, ps[1].player_id, RHOMBITE, 700);
    })
    .await;
    let tickets = pb::ShopBuyReq {
        shop_id: 500,
        grid_id: 1,
        buy_times: 10,
        item_id: TICKET,
    };
    let (mut short, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    short.send(&tickets).await;
    let r = short.recv_one().await.msg::<pb::ShopBuyRsp>();
    assert_eq!(r.status, Status::ItemNotEnough as i32);

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    c.send(&tickets).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::ShopBuyRsp>().status,
        Status::Ok as i32
    );
    let left = counts(&c.recv_one().await.msg::<pb::PackNotice>());
    let count = |id| left.iter().find(|&&(i, _)| i == id).map_or(0, |&(_, n)| n);
    assert_eq!(
        (count(STARSTONE), count(RHOMBITE), count(TICKET)),
        (0, 100, 10)
    );
}

#[tokio::test]
async fn an_unknown_shop_has_no_grids() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ShopInfoReq { shop_id: 424_242 }).await;
    let info = c.recv_one().await.msg::<pb::ShopInfoRsp>();
    assert_eq!((info.status, info.grids.len()), (Status::Ok as i32, 0));
}

/// A tool bought in the shop can be used: the Fishing Pole (shop 15000, grid 1, 1,200 gold)
/// comes with its durability, 1000 (Weapon.json Durability); without it the gathering menu
/// shows it locked.
#[tokio::test]
async fn a_bought_fishing_pole_has_its_durability() {
    const POLE: u32 = 1_006_001;
    let (srv, players) = server_with(&["a"], |db, ps| give(db, ps[0].player_id, 101, 1200)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ShopBuyReq {
        shop_id: 15000,
        grid_id: 1,
        buy_times: 1,
        item_id: POLE,
    })
    .await;
    // The new rod fills the characters' rod slots first (CharacterAppearanceUpdateNotice).
    let rsp = reply_named(&mut c, "ShopBuyRsp")
        .await
        .msg::<pb::ShopBuyRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    let got = rsp.items[0].main_item.as_ref().unwrap();
    let Some(pb::item_info::Item::Weapon(w)) = &got.item else {
        panic!("a weapon instance: {got:?}");
    };
    assert_eq!((w.weapon_id, w.durability), (POLE, 1000));
}

/// The Dye Shop (shop 13000); its grid 1 sells 10 Dye for 2000 Feline Tokens, once a week.
const DYE_SHOP: u32 = 13_000;
const FELINE_TOKEN: u32 = 109;
const DYE: u32 = 401;

fn dye_pack() -> pb::ShopBuyReq {
    pb::ShopBuyReq {
        shop_id: DYE_SHOP,
        grid_id: 1,
        buy_times: 1,
        item_id: DYE,
    }
}

/// The Dye Shop's weekly pack (shop 13000, grid 1: 10 Dye for 2000 Feline Tokens, once a week;
/// weeks start Monday 04:00 server time). A purchase 8 days ago is in an earlier week whenever
/// this runs, so it does not count: the pack sells again, and once more this week is refused.
#[tokio::test]
async fn the_dye_shops_pack_sells_once_a_week() {
    let last_week = unix_now() - 8 * 86_400;
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        give(db, pid, FELINE_TOKEN, 4000);
        let bought = ShopGridRow {
            shop_id: DYE_SHOP,
            grid_id: 1,
            pool_id: 13_001,
            pool_index: 1,
            buy_times: 1,
            bought_at: last_week,
            picked_at: last_week,
        };
        db.put_shop_grid(pid, &bought).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ShopInfoReq { shop_id: DYE_SHOP }).await;
    let info: pb::ShopInfoRsp = reply_named(&mut c, "ShopInfoRsp").await.msg();
    let g = info.grids.iter().find(|g| g.grid_id == 1).unwrap();
    assert_eq!(
        (g.pool_id, g.buy_times),
        (13_001, 0),
        "last week's purchase"
    );

    let pack = dye_pack();
    c.send(&pack).await;
    let rsp: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
    assert_eq!(
        (rsp.status, rsp.grids.unwrap().buy_times),
        (Status::Ok as i32, 1)
    );
    let mut totals = counts(&next_named(&mut c, "PackNotice").await.msg());
    totals.sort();
    assert_eq!(totals, [(FELINE_TOKEN, 2000), (DYE, 10)]);

    c.send(&pack).await;
    let again: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
    assert_eq!(
        again.status,
        Status::ShopGridBuyNumLimit as i32,
        "once a week"
    );
}

/// Too few Feline Tokens: refused (ITEM_NOT_ENOUGH), nothing spent, the week's purchase still
/// open.
#[tokio::test]
async fn the_dye_shops_pack_needs_2000_feline_tokens() {
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, FELINE_TOKEN, 1999)
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, FELINE_TOKEN), 1999);
    c.send(&dye_pack()).await;
    let rsp: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
    assert_eq!(rsp.status, Status::ItemNotEnough as i32);
    c.send(&pb::ShopInfoReq { shop_id: DYE_SHOP }).await;
    let info: pb::ShopInfoRsp = reply_named(&mut c, "ShopInfoRsp").await.msg();
    let g = info.grids.iter().find(|g| g.grid_id == 1).unwrap();
    assert_eq!(g.buy_times, 0, "not counted");
    drop(c);
    let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, FELINE_TOKEN), 1999, "nothing spent");
    assert_eq!(held(&frames, DYE), 0);
}

// --- when each kind of grid's count starts again (game::periods) ----------------------------

const TZ: i64 = 28_800;
const SHERRY: u32 = 15_000;
const CANDY_GRID: u32 = 29; // Heartfelt Candy (1501): pool 15029, 500 gold, 10 a day
const CANDY: u32 = 1501;
const GOLD: u32 = 101;

/// A purchase record: `n` bought from `shop`'s `grid` (pool `pool`, item index 1) at `at`.
fn bought(db: &Db, pid: u32, (shop, grid, pool): (u32, u32, u32), n: u32, at: i64) {
    let row = ShopGridRow {
        shop_id: shop,
        grid_id: grid,
        pool_id: pool,
        pool_index: 1,
        buy_times: n,
        bought_at: at,
        picked_at: at,
    };
    db.put_shop_grid(pid, &row).unwrap();
}

/// The grid as ShopInfoRsp lists it: (pool, buyTimes).
async fn listed(c: &mut Client, shop: u32, grid: u32) -> (u32, u32) {
    c.send(&pb::ShopInfoReq { shop_id: shop }).await;
    let info: pb::ShopInfoRsp = reply_named(c, "ShopInfoRsp").await.msg();
    let g = info.grids.iter().find(|g| g.grid_id == grid).unwrap();
    (g.pool_id, g.buy_times)
}

async fn buy_from(c: &mut Client, shop: u32, grid: u32, item: u32, n: u32) -> i32 {
    c.send(&pb::ShopBuyReq {
        shop_id: shop,
        grid_id: grid,
        buy_times: n,
        item_id: item,
    })
    .await;
    reply_named(c, "ShopBuyRsp")
        .await
        .msg::<pb::ShopBuyRsp>()
        .status
}

/// A grid's purchases at `at` (just inside or outside its period), each case on its own server:
/// whether they still count now, and so whether one more is refused.
async fn counted_at(
    shop: (u32, u32, u32),
    item: u32,
    max: u32,
    pay: (u32, i64),
    cases: &[(i64, bool, &str)],
) {
    for &(at, counts, why) in cases {
        let (srv, players) = server_with(&["a"], |db, ps| {
            give(db, ps[0].player_id, pay.0, pay.1);
            bought(db, ps[0].player_id, shop, max, at);
        })
        .await;
        let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
        let want = if counts { max } else { 0 };
        assert_eq!(
            listed(&mut c, shop.0, shop.1).await,
            (shop.2, want),
            "{why}"
        );
        let status = buy_from(&mut c, shop.0, shop.1, item, 1).await;
        let want = if counts {
            Status::ShopGridBuyNumLimit
        } else {
            Status::Ok
        };
        assert_eq!(status, want as i32, "{why}");
    }
}

/// Sherry's candy counts its day from 00:00 server time, not from the 04:00 game day
/// (every daily grid's RefreshTime is [24, 0]). Before 04:00 the one-second-before case fails
/// under a 04:00 day, after it the others do.
#[tokio::test]
async fn daily_grids_count_from_midnight() {
    let midnight = Period::CalendarDay.start_at(unix_now(), TZ);
    counted_at(
        (SHERRY, CANDY_GRID, 15_029),
        CANDY,
        10,
        (GOLD, 5000),
        &[
            (midnight, true, "bought at 00:00: today's"),
            (midnight + 1, true, "bought after 00:00: today's"),
            (midnight - 1, false, "bought before 00:00: yesterday's"),
        ],
    )
    .await;
}

/// Weeks still start Monday 04:00 and months the 1st 04:00 (RefreshTime [1, 0]; only days
/// moved to midnight): the Dye Shop's weekly pack and the monthly EXP books, bought just
/// inside and just outside the period, and between 00:00 and 04:00 of its first day.
#[tokio::test]
async fn weeks_and_months_still_count_from_four() {
    let now = unix_now();
    let week = Period::Week.start_at(now, TZ);
    counted_at(
        (13_000, 1, 13_001),
        401,
        1,
        (109, 4000),
        &[
            (week, true, "bought at Monday 04:00: this week's"),
            (week + 1, true, "this week's"),
            (week - 1, false, "last week's"),
            (week - 3600, false, "Monday 03:00: last week's"),
        ],
    )
    .await;
    let month = Period::Month.start_at(now, TZ);
    counted_at(
        (600, 219, 678),
        191,
        50,
        (112, 400),
        &[
            (month, true, "bought at the 1st 04:00: this month's"),
            (month + 1, true, "this month's"),
            (month - 1, false, "last month's"),
            (month - 3600, false, "the 1st 03:00: last month's"),
        ],
    )
    .await;
}

/// A grid without a refresh type never starts again: shop 300's first grid (item 8302, one),
/// bought 400 days ago, stays bought.
#[tokio::test]
async fn a_grid_that_never_refreshes_keeps_its_purchases() {
    counted_at(
        (300, 1, 301),
        8302,
        1,
        (108, 100),
        &[(unix_now() - 400 * 86_400, true, "bought 400 days ago")],
    )
    .await;
}

/// Ten candies a day: at nine, two more are refused and one more sells; then the day is done,
/// also after logging in again. Refusals spend nothing.
#[tokio::test]
async fn sherrys_candy_sells_ten_a_day() {
    let midnight = Period::CalendarDay.start_at(unix_now(), TZ);
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, GOLD, 1500);
        bought(
            db,
            ps[0].player_id,
            (SHERRY, CANDY_GRID, 15_029),
            9,
            midnight + 1,
        );
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        buy_from(&mut c, SHERRY, CANDY_GRID, CANDY, 2).await,
        Status::ShopGridBuyNumLimit as i32,
        "two past the tenth"
    );
    assert_eq!(
        buy_from(&mut c, SHERRY, CANDY_GRID, CANDY, 1).await,
        Status::Ok as i32,
        "the tenth"
    );
    assert_eq!(listed(&mut c, SHERRY, CANDY_GRID).await, (15_029, 10));
    assert_eq!(
        buy_from(&mut c, SHERRY, CANDY_GRID, CANDY, 1).await,
        Status::ShopGridBuyNumLimit as i32,
        "an eleventh"
    );
    drop(c);
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        (held(&frames, GOLD), held(&frames, CANDY)),
        (1000, 1),
        "one candy paid for"
    );
    assert_eq!(
        listed(&mut c, SHERRY, CANDY_GRID).await,
        (15_029, 10),
        "after logging in again"
    );
    assert_eq!(
        buy_from(&mut c, SHERRY, CANDY_GRID, CANDY, 1).await,
        Status::ShopGridBuyNumLimit as i32
    );
}

/// A candy costs 500 gold: with 499 it is refused (ITEM_NOT_ENOUGH) and nothing changes, the
/// day's count included; with exactly 500 it sells and leaves none.
#[tokio::test]
async fn sherrys_candy_needs_500_gold() {
    let (srv, players) = server_with(&["poor", "exact"], |db, ps| {
        give(db, ps[0].player_id, GOLD, 499);
        give(db, ps[1].player_id, GOLD, 500);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        buy_from(&mut c, SHERRY, CANDY_GRID, CANDY, 1).await,
        Status::ItemNotEnough as i32
    );
    drop(c);
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        (held(&frames, GOLD), held(&frames, CANDY)),
        (499, 0),
        "nothing spent"
    );
    assert_eq!(
        listed(&mut c, SHERRY, CANDY_GRID).await,
        (15_029, 0),
        "not counted"
    );

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        buy_from(&mut c, SHERRY, CANDY_GRID, CANDY, 1).await,
        Status::Ok as i32
    );
    drop(c);
    let (_, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!((held(&frames, GOLD), held(&frames, CANDY)), (0, 1));
}

/// The part-time job tabs: (shop, its grids, what they pay with).
const JOBS: [(u32, u32, u32); 5] = [
    (2_000_001, 6, GOLD),
    (2_100_001, 2, 109),
    (2_100_002, 3, 109),
    (2_200_001, 3, 109),
    (2_300_001, 3, GOLD),
];
/// The fish shop's grid 3, offer 207: 800 gold for one of this fish.
const JOB: (u32, u32, u32, u32) = (2_000_001, 3, 2_000_003, 207);
const FISH: u32 = 5_023_040;

/// An offer of `JOB` picked at `at`, `sold` times taken up then.
fn job_picked(db: &Db, pid: u32, at: i64, sold: u32) {
    let (shop_id, grid_id, pool_id, pool_index) = JOB;
    let row = ShopGridRow {
        shop_id,
        grid_id,
        pool_id,
        pool_index,
        buy_times: sold,
        bought_at: if sold > 0 { at } else { 0 },
        picked_at: at,
    };
    db.put_shop_grid(pid, &row).unwrap();
}

/// The offer JOB's grid lists, and its sales.
async fn job_listed(c: &mut Client) -> (u32, u32) {
    c.send(&pb::ShopInfoReq { shop_id: JOB.0 }).await;
    let info: pb::ShopInfoRsp = reply_named(c, "ShopInfoRsp").await.msg();
    let g = info.grids.iter().find(|g| g.grid_id == JOB.1).unwrap();
    (g.pool_index, g.buy_times)
}

/// Selling in the part-time job tabs: each grid of theirs has an offer that pays gold or Feline
/// Tokens. The first sale takes one, the next ones more and more (2, then 3), without a limit;
/// too few are refused and nothing is taken.
#[tokio::test]
async fn the_part_time_jobs_buy_for_a_rising_price() {
    let now = unix_now();
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        give(db, pid, FISH, 1 + 2 + 3 + 3 + 2);
        job_picked(db, pid, now, 0);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _, notices) = login_main(srv.gate, row, token).await;
    let gold = held(&notices, GOLD);
    for (shop_id, grids, pays) in JOBS {
        c.send(&pb::ShopInfoReq { shop_id }).await;
        let info: pb::ShopInfoRsp = reply_named(&mut c, "ShopInfoRsp").await.msg();
        assert_eq!(info.grids.len(), grids as usize, "shop {shop_id}");
        for g in info.grids {
            let pool = &game_data().shops.pools[&g.pool_id];
            let offer = pool.iter().find(|i| i.index == g.pool_index).unwrap();
            assert_eq!((offer.item_id, offer.price, g.buy_times), (pays, 1, 0));
        }
    }

    let sell = async |c: &mut Client, n| buy_from(c, JOB.0, JOB.1, GOLD, n).await;
    let ok = Status::Ok as i32;
    assert_eq!(sell(&mut c, 1).await, ok, "takes 1");
    assert_eq!(sell(&mut c, 1).await, ok, "takes 2");
    assert_eq!(sell(&mut c, 2).await, ok, "take 3 each");
    assert_eq!(
        sell(&mut c, 1).await,
        Status::ItemNotEnough as i32,
        "3 wanted, 2 left"
    );
    assert_eq!(listed(&mut c, JOB.0, JOB.1).await, (JOB.2, 4));
    drop(c);
    let (_c, _, notices) = login_main(srv.gate, row, token).await;
    assert_eq!(held(&notices, FISH), 2);
    assert_eq!(held(&notices, GOLD), gold + 4 * 800);
}

/// An offer stays for its day, from 00:00; the next day another is drawn and the price starts
/// again from the first.
#[tokio::test]
async fn the_part_time_jobs_change_daily() {
    let midnight = Period::CalendarDay.start_at(unix_now(), TZ);
    let names = ["today", "b", "c", "d", "e"];
    let (srv, players) = server_with(&names, |db, ps| {
        job_picked(db, ps[0].player_id, midnight, 5);
        for p in &ps[1..] {
            job_picked(db, p.player_id, midnight - 1, 5);
        }
    })
    .await;
    let mut drawn = Vec::new();
    for (row, token) in &players {
        let (mut c, _) = login(srv.gate, row, token).await;
        let mut seen = Vec::new();
        for _ in 0..2 {
            seen.push(job_listed(&mut c).await);
        }
        assert_eq!(seen[0], seen[1], "kept for the day");
        drawn.push(seen[0]);
    }
    assert_eq!(drawn[0], (JOB.3, 5), "today's stays, with its sales");
    assert!(drawn[1..].iter().all(|d| d.1 == 0), "counted anew");
    assert!(
        drawn[1..].iter().any(|d| d.0 != JOB.3),
        "one of 24 each: four times the same is no draw"
    );
}

/// The next day's draw may be the offer of the day before: it is kept for its day as well.
#[tokio::test]
async fn a_part_time_job_drawn_again_is_kept_for_the_day() {
    let mut data = GameData::load(&data_dir().join("cfg"), TZ).unwrap();
    // Two offers: every other player draws yesterday's again.
    let offers = data.shops.pools.get_mut(&JOB.2).unwrap();
    let other = offers.iter().find(|o| o.index != JOB.3).unwrap().index;
    offers.retain(|o| [JOB.3, other].contains(&o.index));
    let yesterday = Period::CalendarDay.start_at(unix_now(), TZ) - 1;
    let names: Vec<String> = (0..20).map(|n| format!("p{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let db = Db::open_in_memory().unwrap();
    let (srv, players) = server_on_data(db, &names, settings(), Arc::new(data), |db, ps| {
        for p in ps {
            job_picked(db, p.player_id, yesterday, 5);
        }
    })
    .await;
    let mut again = 0;
    for (row, token) in &players {
        let (mut c, _) = login(srv.gate, row, token).await;
        let first = job_listed(&mut c).await;
        for _ in 0..5 {
            assert_eq!(job_listed(&mut c).await, first, "kept for the day");
        }
        again += u32::from(first == (JOB.3, 0));
    }
    assert!(
        (1..20).contains(&again),
        "{again} of 20 drew the same again"
    );
}

/// Fantine's shop for the free-choice tickets.
const TICKET_SHOP: u32 = 17_200;
const RECRUIT_TICKET: u32 = 120;
const IMAGE_TICKET: u32 = 132;

async fn redeem(c: &mut Client, grid: u32, item: u32) -> pb::ShopBuyRsp {
    c.send(&pb::ShopBuyReq {
        shop_id: TICKET_SHOP,
        grid_id: grid,
        buy_times: 1,
        item_id: item,
    })
    .await;
    reply_named(c, "ShopBuyRsp").await.msg()
}

/// The Free-Choice Recruit Ticket buys any of 7 Salvagers and the Selectable Image Ticket any of
/// 20 imprints: one ticket each, each of them once, none without a ticket.
#[tokio::test]
async fn free_choice_tickets_buy_each_salvager_and_imprint_once() {
    // One ticket of each kind more than there is to buy.
    let (srv, players) = server_with(&["none", "all"], |db, ps| {
        give(db, ps[1].player_id, RECRUIT_TICKET, 8);
        give(db, ps[1].player_id, IMAGE_TICKET, 21);
    })
    .await;
    let (mut none, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let shops = &game_data().shops;
    let grids = &shops.shops[&TICKET_SHOP].grids;
    assert_eq!(grids.len(), 27);
    for grid in grids {
        let item = shops.pools[&grid.pool_id][0].item_id;
        let refused = redeem(&mut none, grid.id, item).await;
        assert_eq!(refused.status, Status::ItemNotEnough as i32, "item {item}");

        let rsp = redeem(&mut c, grid.id, item).await;
        assert_eq!(rsp.status, Status::Ok as i32, "item {item}");
        let gained: Vec<u32> = (rsp.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .map(|i| i.item_id)
            .collect();
        assert_eq!(gained, [item]);

        let again = redeem(&mut c, grid.id, item).await;
        assert_eq!(
            again.status,
            Status::ShopGridBuyNumLimit as i32,
            "item {item}"
        );
    }
    drop(c);
    let (_c, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        [RECRUIT_TICKET, IMAGE_TICKET].map(|t| held(&frames, t)),
        [1, 1]
    );
}

/// A Salvager the player has pays as a pull's duplicate: 3 Promotion Certificates and an SSR's
/// 16 Stardust.
#[tokio::test]
async fn a_recruit_ticket_for_an_owned_salvager_pays_as_a_duplicate() {
    const STARDUST: u32 = 111;
    let data = game_data();
    let grid = &data.shops.shops[&TICKET_SHOP].grids[0];
    let salvager = data.shops.pools[&grid.pool_id][0].item_id;
    let (srv, players) = server_with(&["a"], |db, ps| {
        give(db, ps[0].player_id, RECRUIT_TICKET, 1);
        let ch = pb::Character {
            character_id: salvager,
            star: 1,
            ..Default::default()
        };
        db.put_character(ps[0].player_id, salvager, &ch.encode_to_vec())
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let rsp = redeem(&mut c, grid.id, salvager).await;
    assert_eq!(rsp.status, Status::Ok as i32);
    drop(c);
    let (_c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let certificate = data.characters[&salvager].repeat_item;
    assert_eq!(
        [certificate, STARDUST, RECRUIT_TICKET].map(|i| held(&frames, i)),
        [3, 16, 0]
    );
}

/// The ROTA Point shop: each of its five offers once for its price, a set as its pieces, Azure
/// Moon with its badge, none without the points.
#[tokio::test]
async fn rota_points_buy_each_offer_once() {
    const SHOP: u32 = 1000;
    const ROTA_POINT: u32 = 119;
    let data = game_data();
    let grids = &data.shops.shops[&SHOP].grids;
    let offers: Vec<_> = (grids.iter())
        .map(|g| (g.id, &data.shops.pools[&g.pool_id][0]))
        .collect();
    assert_eq!(offers.len(), 5);
    let total: i64 = offers.iter().map(|(_, i)| i64::from(i.price)).sum();
    let (srv, players) = server_with(&["none", "all"], |db, ps| {
        give(db, ps[1].player_id, ROTA_POINT, 2 * total);
    })
    .await;
    let (mut none, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for &(grid, offer) in &offers {
        let item = offer.item_id;
        assert_eq!(offer.currency, Some(ROTA_POINT));
        let refused = buy_from(&mut none, SHOP, grid, item, 1).await;
        assert_eq!(refused, Status::ItemNotEnough as i32, "item {item}");

        c.send(&pb::ShopBuyReq {
            shop_id: SHOP,
            grid_id: grid,
            buy_times: 1,
            item_id: item,
        })
        .await;
        let rsp: pb::ShopBuyRsp = reply_named(&mut c, "ShopBuyRsp").await.msg();
        assert_eq!(rsp.status, Status::Ok as i32, "item {item}");
        let gained: Vec<u32> = (rsp.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .map(|i| i.item_id)
            .collect();
        if data.gift_bags.contains_key(&item) {
            assert!(gained.len() > 1 && !gained.contains(&item), "{gained:?}");
        } else {
            let bonus = offer.bonus.map(|(id, _)| id);
            assert_eq!(gained, Vec::from_iter([item].into_iter().chain(bonus)));
        }

        let again = buy_from(&mut c, SHOP, grid, item, 1).await;
        assert_eq!(again, Status::ShopGridBuyNumLimit as i32, "item {item}");
    }
    drop(c);
    let (_c, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(held(&frames, ROTA_POINT), total);
}
