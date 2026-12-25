//! Shops (Shop table): each shop's grids, the pool each grid sells from, prices and limits.
//!
//!   Info        shop id -> its grid list (GridID), opening and closing times
//!   Grid        grid list -> grids: the pool sold (a first-purchase pool before the first
//!               buy), how many may be bought per refresh period (-1 = no limit), the period
//!   Pool        pool -> items on offer (one is picked per grid): item, count, bonus item,
//!               level range, sale window, price (currency, price, discount, rising prices)
//!   Increasing  rising prices: those of the second purchase in a period and on; the first
//!               costs the item's own Price
//! An item without a currency costs nothing on Bugfield (the daily gift pack of shop 400), but
//! a real-money product (a grid with a GoodsID) is priced in rhombites: the top-up shop
//! (NewShopType 2) gives rhombites for free, as the task allows, and every other product
//! costs its Price / 10 rhombites, the top-up shop's own rate (Price 600 buys 60 rhombites,
//! 3000 buys 300, ... 64800 buys 6480).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

/// Rhombites, the currency real-money products cost on Bugfield.
pub const RHOMBITE: u32 = 108;
/// Starstones; a shortfall of them is made up with rhombites, one each.
pub const STARSTONE: u32 = 102;
/// A real-money Price per rhombite (the top-up shop's rate).
pub const PRICE_PER_RHOMBITE: u32 = 10;
/// NewShopType of the top-up shop.
const TOP_UP: i32 = 2;

#[derive(Debug, Clone)]
pub struct Shop {
    pub id: u32,
    pub grids: Vec<Grid>,
    /// The top-up shop: its rhombites are free on Bugfield.
    pub top_up: bool,
    /// Unix seconds (server time zone applied); None = always.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Grid {
    pub id: u32,
    pub pool_id: u32,
    pub first_pool_id: Option<u32>,
    /// Purchases per period; None = no limit.
    pub max: Option<u32>,
    /// EShopRefreshType: 0 none, 1 second, 2 day, 3 week, 4 month.
    pub refresh: i32,
    /// A real-money product.
    pub real_money: bool,
}

#[derive(Debug, Clone)]
pub struct PoolItem {
    pub index: u32,
    pub item_id: u32,
    pub num: u32,
    pub bonus: Option<(u32, u32)>,
    /// False: only one may be owned (outfits, ...).
    pub repeatable: bool,
    pub min_level: u32,
    pub max_level: u32,
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    /// Currency item and price; None = free on Bugfield.
    pub currency: Option<u32>,
    pub price: u32,
    pub discount: f64,
    pub increasing: Option<u32>,
}

#[derive(Debug, Default)]
pub struct Shops {
    pub shops: HashMap<u32, Shop>,
    pub pools: HashMap<u32, Vec<PoolItem>>,
    pub increasing: HashMap<u32, Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InfoRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "GridID", default)]
    grid_id: u32,
    #[serde(rename = "NewShopType", default)]
    kind: i32,
    opening_time: Option<String>,
    closing_time: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GridList {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    items: Vec<GridRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GridRow {
    #[serde(rename = "GridID")]
    grid_id: u32,
    #[serde(rename = "ShopPoolID", default)]
    pool_id: u32,
    #[serde(rename = "FirstBuyShopPoolID")]
    first_pool_id: Option<u32>,
    #[serde(default = "unlimited")]
    buy_max_count: i64,
    #[serde(default)]
    new_shop_refresh_type: i32,
    #[serde(rename = "GoodsID")]
    goods_id: Option<String>,
}

fn unlimited() -> i64 {
    -1
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PoolList {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    items: Vec<PoolRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PoolRow {
    #[serde(rename = "ItemID", default)]
    item_id: u32,
    #[serde(default)]
    item_num: u32,
    #[serde(default)]
    index: u32,
    #[serde(rename = "AddItemID")]
    add_item_id: Option<u32>,
    add_item_num: Option<u32>,
    #[serde(default)]
    is_repeated_in_bag: bool,
    #[serde(default)]
    min_level: u32,
    #[serde(default = "max_level")]
    max_level: u32,
    opening_time: Option<String>,
    closing_time: Option<String>,
    #[serde(default = "one")]
    discount: f64,
    #[serde(default)]
    shop_currency_item: Vec<PriceRow>,
}

fn max_level() -> u32 {
    u32::MAX
}

fn one() -> f64 {
    1.0
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PriceRow {
    #[serde(rename = "CurrencyID")]
    currency_id: Option<u32>,
    #[serde(default)]
    price: u32,
    #[serde(rename = "IncreasingID")]
    increasing_id: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct IncreasingRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    items: Vec<IncreasingPrice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct IncreasingPrice {
    #[serde(default)]
    price: u32,
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// "2025-12-18 00:00:00" in the server's time zone (seconds east of UTC) as unix seconds.
pub fn parse_time(s: &str, tz: i64) -> Option<i64> {
    let (date, time) = s.trim().split_once(' ').unwrap_or((s.trim(), "00:00:00"));
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':').map(|x| x.parse::<i64>().ok());
    let (h, mi, sec) = (
        t.next()??,
        t.next().flatten().unwrap_or(0),
        t.next().flatten().unwrap_or(0),
    );
    Some(days_from_civil(y, m as u32, day as u32) * 86400 + h * 3600 + mi * 60 + sec - tz)
}

impl Shops {
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let when = |s: &Option<String>| s.as_deref().and_then(|s| parse_time(s, tz));
        let grid_lists: HashMap<u32, Vec<GridRow>> = rows::<GridList>(dir, "Shop.json", "Grid")?
            .into_iter()
            .map(|g| (g.id, g.items))
            .collect();
        let shops = rows::<InfoRow>(dir, "Shop.json", "Info")?
            .into_iter()
            .map(|r| {
                let grids = grid_lists
                    .get(&r.grid_id)
                    .into_iter()
                    .flatten()
                    .map(|g| Grid {
                        id: g.grid_id,
                        pool_id: g.pool_id,
                        first_pool_id: g.first_pool_id,
                        max: u32::try_from(g.buy_max_count).ok(),
                        refresh: g.new_shop_refresh_type,
                        real_money: g.goods_id.is_some(),
                    })
                    .collect();
                let shop = Shop {
                    id: r.id,
                    grids,
                    top_up: r.kind == TOP_UP,
                    opens: when(&r.opening_time),
                    closes: when(&r.closing_time),
                };
                (r.id, shop)
            })
            .collect();
        let pools = rows::<PoolList>(dir, "Shop.json", "Pool")?
            .into_iter()
            .map(|p| {
                let items = p
                    .items
                    .into_iter()
                    .map(|i| {
                        let price = i.shop_currency_item.first();
                        PoolItem {
                            index: i.index,
                            item_id: i.item_id,
                            num: i.item_num.max(1),
                            bonus: i.add_item_id.zip(i.add_item_num),
                            repeatable: i.is_repeated_in_bag,
                            min_level: i.min_level,
                            max_level: i.max_level,
                            opens: when(&i.opening_time),
                            closes: when(&i.closing_time),
                            currency: price.and_then(|p| p.currency_id),
                            price: price.map_or(0, |p| p.price),
                            discount: i.discount,
                            increasing: price.and_then(|p| p.increasing_id),
                        }
                    })
                    .collect();
                (p.id, items)
            })
            .collect();
        let increasing = rows::<IncreasingRow>(dir, "Shop.json", "Increasing")?
            .into_iter()
            .map(|r| (r.id, r.items.into_iter().map(|p| p.price).collect()))
            .collect();
        Ok(Self {
            shops,
            pools,
            increasing,
        })
    }
}
