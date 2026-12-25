//! Shops: what each shop grid offers a player and buying from it (the Shop table).
//!
//!   ShopInfoReq(shop) -> ShopInfoRsp: every grid of the shop as ShopGrid (shop id, grid, the
//!     pool sold, poolIndex = the Index of the pool item on offer, buyTimes this period).  A
//!     shop that is closed, or unknown, answers OK with no grids.
//!   ShopBuyReq(shop, grid, count, item) -> ShopBuyRsp: the grid after the purchase and the
//!     items gained; then a PackNotice with the new totals (the price spent, the item gained).
//!     A gift pack is opened as it is bought: what it holds is gained, never the pack.
//!     A character's shop sells the paid set of their achievement rewards, which is no item: the
//!     reply lists none, then CharacterBpBuyNotice{characterId} (game::character_achievements).
//! Rules from the table: a grid sells its first-purchase pool until the player's first buy; a
//! pool with several items offers one, picked per refresh period and kept; at most BuyMaxCount
//! per period (a day from 00:00, a week from Monday 04:00, a month from the 1st 04:00, server
//! time: game::periods); at most ShopBuy_Item_MaxNum (GlobalConfig) in one purchase
//! (SHOP_SINGLE_BUY_NUM_LIMIT); items that may be owned once (IsRepeatedInBag false) are
//! refused when owned; prices rise (Increasing) by purchase number, the first costing Price;
//! the price is CurrencyID x Price x Discount. The part-time job tabs (shops 2000001 to 2300001)
//! are such shops too: they pay gold or Feline Tokens for a fish, dish or material, another one
//! each day.
//!
//! Bugfield takes no payments: the top-up shop's rhombites (shop 100, with a starstone bonus) are
//! free whenever the game asks; every other real-money product costs rhombites at the top-up rate
//! (gamedata::shop); the daily gift pack, without a currency, is free. A starstone price the
//! player can't fully pay is made up with rhombites (inventory::payment).

use super::periods::Period;
use super::{Ctx, HandlerResult, character_achievements, inventory, items, quests, refuse};
use crate::ensure;
use crate::gamedata::shop::{Grid, PRICE_PER_RHOMBITE, PoolItem, RHOMBITE, Shop};
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb;
use crate::store::ShopGridRow;

/// The most one purchase may buy when GlobalConfig has no ShopBuy_Item_MaxNum.
const MOST_AT_ONCE: i64 = 9999;

fn open(opens: Option<i64>, closes: Option<i64>, now: i64) -> bool {
    opens.is_none_or(|t| t <= now) && closes.is_none_or(|t| now < t)
}

/// The pool items a player may be offered now.
fn offerable(pool: &[PoolItem], level: u32, now: i64) -> impl Iterator<Item = &PoolItem> {
    pool.iter().filter(move |i| {
        (i.min_level..=i.max_level).contains(&level) && open(i.opens, i.closes, now)
    })
}

/// The player's state for a grid now: the pool sold, the item on offer, purchases this period.
/// None if nothing in the pool can be offered. `changed` is true when it differs from what is
/// stored (a new pick, which may be the last period's offer again), so it should be kept.
fn grid_state(ctx: &Ctx, shop: &Shop, grid: &Grid, now: i64) -> Option<(ShopGridRow, bool)> {
    let data = ctx.data();
    let stored = ctx.player.shop_grids.get(&(shop.id, grid.id)).copied();
    let ever_bought = stored.is_some_and(|s| s.bought_at != 0);
    let pool_id = match grid.first_pool_id {
        Some(first) if !ever_bought => first,
        _ => grid.pool_id,
    };
    let pool = data.shops.pools.get(&pool_id)?;
    // A grid that never refreshes has a single period, from the start of time.
    let tz = ctx.shared.settings.time_zone.into();
    let period = Period::from_refresh(grid.refresh).map_or(i64::MIN, |p| p.start_at(now, tz));
    let same_pool = stored.filter(|s| s.pool_id == pool_id);
    let level = ctx.player.row.level;
    // The offer: kept while it is still on sale and (for a rotating pool) picked this period.
    let kept = same_pool
        .filter(|s| pool.len() == 1 || s.picked_at >= period)
        .and_then(|s| offerable(pool, level, now).find(|i| i.index == s.pool_index));
    let (item, picked_at) = match kept {
        Some(i) => (i, same_pool.map_or(now, |s| s.picked_at)),
        None => {
            let all: Vec<&PoolItem> = offerable(pool, level, now).collect();
            if all.is_empty() {
                return None;
            }
            (all[rand::random_range(0..all.len())], now)
        }
    };
    let row = ShopGridRow {
        shop_id: shop.id,
        grid_id: grid.id,
        pool_id,
        pool_index: item.index,
        // Purchases count within the period of the last one.
        buy_times: same_pool
            .filter(|s| s.bought_at >= period)
            .map_or(0, |s| s.buy_times),
        bought_at: stored.map_or(0, |s| s.bought_at),
        picked_at,
    };
    let offer = |s: &ShopGridRow| (s.pool_id, s.pool_index, s.picked_at);
    let changed = stored.is_none_or(|s| offer(&s) != offer(&row));
    Some((row, changed))
}

fn shop_grid(g: &ShopGridRow) -> pb::ShopGrid {
    pb::ShopGrid {
        id: g.shop_id,
        grid_id: g.grid_id,
        pool_id: g.pool_id,
        pool_index: g.pool_index,
        buy_times: g.buy_times,
        ..Default::default()
    }
}

pub fn info(ctx: &mut Ctx, req: pb::ShopInfoReq) -> HandlerResult {
    let now = unix_now();
    let data = ctx.shared.data.clone();
    let mut grids = Vec::new();
    if let Some(shop) = data.shops.shops.get(&req.shop_id)
        && open(shop.opens, shop.closes, now)
    {
        for grid in &shop.grids {
            let Some((row, changed)) = grid_state(ctx, shop, grid, now) else {
                continue;
            };
            if changed {
                // A new pick is kept (a rotating offer stays for its period).
                ctx.player.put_shop_grid(row, &mut ctx.uow);
            }
            grids.push(shop_grid(&row));
        }
    }
    ctx.reply(&pb::ShopInfoRsp {
        status: Status::Ok as i32,
        shop_id: req.shop_id,
        grids,
    });
    Ok(())
}

/// The price of `n` more purchases after `bought` this period.
pub fn price(item: &PoolItem, increasing: Option<&[u32]>, bought: u32, n: u32) -> i64 {
    // The first costs the item's price, the second the first step, those past the end the last.
    let steps = increasing.unwrap_or_default();
    let each = |k: u32| -> f64 {
        let step = (bought.saturating_add(k) as usize).min(steps.len());
        let price = step.checked_sub(1).map_or(item.price, |i| steps[i]);
        f64::from(price)
    };
    (0..n)
        .map(|k| (each(k) * item.discount).round() as i64)
        .sum()
}

pub fn buy(ctx: &mut Ctx, req: pb::ShopBuyReq) -> HandlerResult {
    let now = unix_now();
    let data = ctx.shared.data.clone();
    let Some(shop) = data.shops.shops.get(&req.shop_id) else {
        return refuse(Status::CfgNotFound, format!("no shop {}", req.shop_id));
    };
    ensure!(
        open(shop.opens, shop.closes, now),
        Status::CfgNotFound,
        "shop {} is closed",
        shop.id
    );
    let Some(grid) = shop.grids.iter().find(|g| g.id == req.grid_id) else {
        return refuse(
            Status::CfgNotFound,
            format!("shop {} has no grid {}", shop.id, req.grid_id),
        );
    };
    let Some((mut row, _)) = grid_state(ctx, shop, grid, now) else {
        return refuse(Status::CfgNotFound, "nothing on offer");
    };
    let item = data.shops.pools[&row.pool_id]
        .iter()
        .find(|i| i.index == row.pool_index)
        .expect("grid_state picked it");
    ensure!(
        req.item_id == 0 || req.item_id == item.item_id,
        Status::BadReq,
        "grid offers item {}, not {}",
        item.item_id,
        req.item_id
    );
    let n = req.buy_times.max(1);
    let most = (data.items)
        .global_number("ShopBuy_Item_MaxNum")
        .unwrap_or(MOST_AT_ONCE);
    ensure!(
        i64::from(n) <= most,
        Status::ShopSingleBuyNumLimit,
        "{n} in one purchase, at most {most}"
    );
    if let Some(max) = grid.max {
        ensure!(
            row.buy_times.saturating_add(n) <= max,
            Status::ShopGridBuyNumLimit,
            "bought {} of {max} this period, wants {n} more",
            row.buy_times
        );
    }
    ensure!(
        item.repeatable || (n == 1 && inventory::count(ctx, item.item_id) == 0),
        Status::ShopItemAlreadyInBag,
        "item {} may be owned once",
        item.item_id
    );
    let steps = item
        .increasing
        .and_then(|id| data.shops.increasing.get(&id))
        .map(Vec::as_slice);
    let (currency, cost) = match item.currency {
        Some(c) => (c, price(item, steps, row.buy_times, n)),
        None if grid.real_money && !shop.top_up => {
            let each = i64::from(item.price / PRICE_PER_RHOMBITE);
            (RHOMBITE, each * i64::from(n))
        }
        None => (0, 0),
    };
    let paid_set = character_achievements::sold_by(ctx, shop.id)?;
    let num = i64::from(item.num) * i64::from(n);
    let mut gains = match data.gift_bags.get(&item.item_id) {
        None if paid_set.is_some() => vec![],
        Some(pack) => items::opened(ctx, pack, num),
        None => vec![(item.item_id, num)],
    };
    if let Some((bonus, num)) = item.bonus {
        gains.push((bonus, i64::from(num) * i64::from(n)));
    }
    inventory::can_grant(&data, &gains)?;
    if cost > 0 {
        let pay = inventory::payment(ctx, currency, cost);
        inventory::spend(ctx, &pay)?;
    }
    let items = inventory::grant(ctx, &gains)?;
    row.buy_times = row.buy_times.saturating_add(n);
    row.bought_at = now;
    ctx.player.put_shop_grid(row, &mut ctx.uow);
    ctx.reply(&pb::ShopBuyRsp {
        status: Status::Ok as i32,
        shop_id: shop.id,
        grids: Some(shop_grid(&row)),
        items,
    });
    if let Some(character_id) = paid_set {
        character_achievements::open_paid_set(ctx, character_id);
        ctx.notify(&pb::CharacterBpBuyNotice {
            status: Status::Ok as i32,
            character_id,
        });
    }
    if cost > 0 {
        quests::on(ctx, quests::Event::Bought(currency));
    }
    log!(
        ctx.shared.log,
        "shop-buy",
        player = ctx.player.id(),
        shop = shop.id,
        grid = grid.id,
        item = item.item_id,
        n = n,
        cost = (currency, cost)
    );
    Ok(())
}
