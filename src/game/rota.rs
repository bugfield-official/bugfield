//! Rota Featured: fashion, furniture, weapons and dyes for Skin Coupons (gamedata::gacha, kind
//! ROTA).
//!
//!   GachaReq{gachaId} -> ten items at once and the banner's GachaInfo, then the PackNotice.
//!     One at a time: BAD_REQ.
//!   OptionalUpPoolItemReq{gachaId, pooId, itemId} -> {info}: the item wished for (the
//!     Wishlist), one of those offered now. No banner with a wish: CFG_NOT_FOUND; an item not
//!     offered: GACHA_ITEM_NOT_EXIST; while another wish lasts, the same one too: BAD_REQ.
//!
//! Rules:
//!   - rates (RATES): fashion 2%, furniture 50%, gold weapons 4%, purple weapons 35%, dye 9%;
//!     every item of a kind as likely as the others
//!   - every ten hold at least one fashion item
//!   - the item wished for comes with a chance of optionalValue percent a ten: 5 to begin with,
//!     5 more after each ten without it (GlobalConfig Gacha_OptionalUp_Param). Once it comes,
//!     by its chance or drawn, the wish is over; until then it can't be changed.
//!   - a weapon family found only by its first tier stays out until the player had one
//!     (game::rolls), but for the weapons offered for the wish now
//!   - what the wish was offered for a time only is drawn after it as well, not before
//!   - a fashion item the player has gives 10 Skin Coupons, and a dye slot as any copy does

use super::{Ctx, HandlerResult, Refused, gacha, inventory, quests, refuse, rolls};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::gacha::{Banner, ROTA};
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag};

/// How many items a pull gives.
pub const TEN: usize = 10;
const GOLD_QUALITY: u32 = 4;
/// What a fashion item the player has pays: Skin Coupons.
const DUPLICATE: (u32, i64) = (107, 10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fashion,
    Furniture,
    GoldWeapon,
    PurpleWeapon,
    Dye,
}

/// How often each kind comes, in percent.
pub const RATES: [(Kind, f64); 5] = [
    (Kind::Fashion, 2.0),
    (Kind::Furniture, 50.0),
    (Kind::GoldWeapon, 4.0),
    (Kind::PurpleWeapon, 35.0),
    (Kind::Dye, 9.0),
];

impl Kind {
    pub fn of(data: &GameData, item_id: u32) -> Option<Self> {
        let tag = data.items.tag(item_id).map(Tag::try_from)?;
        Some(match tag.ok()? {
            Tag::Fashion => Self::Fashion,
            Tag::Furniture => Self::Furniture,
            Tag::Weapon if data.items.quality(item_id) >= GOLD_QUALITY => Self::GoldWeapon,
            Tag::Weapon => Self::PurpleWeapon,
            Tag::DyeStuff => Self::Dye,
            _ => return None,
        })
    }

    /// The kind a roll in 0..100 gives.
    pub fn rolled(roll: f64) -> Self {
        let mut up_to = 0.0;
        let hit = RATES.iter().find(|(_, rate)| {
            up_to += rate;
            roll < up_to
        });
        hit.map_or(Self::Dye, |(kind, _)| *kind)
    }
}

/// The kinds of ten items, and the place of the one wished for when it comes (`wished`: its
/// kind). It takes the place of one of its kind, else of any but fashion. Ten without fashion
/// get one, elsewhere. `pick(n)` chooses an index below n.
pub fn ten(
    mut rolled: [Kind; TEN],
    wished: Option<Kind>,
    mut pick: impl FnMut(usize) -> usize,
) -> ([Kind; TEN], Option<usize>) {
    let mut place = |kinds: &[Kind; TEN], fits: &dyn Fn(usize, Kind) -> bool| {
        let places: Vec<usize> = (0..TEN).filter(|&i| fits(i, kinds[i])).collect();
        (!places.is_empty()).then(|| places[pick(places.len())])
    };
    let wish_at = wished.and_then(|wish| {
        place(&rolled, &|_, kind| kind == wish)
            .or_else(|| place(&rolled, &|_, kind| kind != Kind::Fashion))
    });
    if let (Some(at), Some(wish)) = (wish_at, wished) {
        rolled[at] = wish;
    }
    if !rolled.contains(&Kind::Fashion)
        && let Some(at) = place(&rolled, &|i, _| Some(i) != wish_at)
    {
        rolled[at] = Kind::Fashion;
    }
    (rolled, wish_at)
}

/// The banner's items of a kind the player can get now.
fn pool(ctx: &Ctx, b: &Banner, kind: Kind, now: i64) -> Vec<u32> {
    let (data, player) = (ctx.data(), &*ctx.player);
    (b.pools.iter())
        .flat_map(|&pool| data.gacha.pool(pool))
        .filter(|i| i.opens.is_none_or(|t| now >= t))
        .filter(|i| i.offered_at(now) || rolls::may_get(player, data, i.item_id))
        .map(|i| i.item_id)
        .filter(|&item| Kind::of(data, item) == Some(kind))
        .collect()
}

pub fn pull(ctx: &mut Ctx, b: &Banner, single: bool, now: i64) -> HandlerResult {
    ensure!(!single, Status::BadReq, "banner {} gives ten at once", b.id);
    let mut info = gacha::info(ctx, b);
    let (first, step) = ctx.data().gacha.wish;
    let wish = Some(info.optional_up_item).filter(|&item| item != 0);
    let comes = wish.filter(|_| rand::random_range(0..100) < info.optional_value);
    let rolled = std::array::from_fn(|_| Kind::rolled(rand::random_range(0.0..100.0)));
    let wished = comes.and_then(|item| Kind::of(ctx.data(), item));
    let (kinds, wish_at) = ten(rolled, wished, |n| rand::random_range(0..n));
    // Draw everything first: a refusal below leaves nothing changed.
    let mut drawn = Vec::with_capacity(TEN);
    for (i, kind) in kinds.into_iter().enumerate() {
        if let Some(item) = comes.filter(|_| wish_at == Some(i)) {
            drawn.push(item);
            continue;
        }
        let list = pool(ctx, b, kind, now);
        ensure!(
            !list.is_empty(),
            Status::GachaCardRewardFail,
            "banner {}: no items for {kind:?}",
            b.id
        );
        drawn.push(list[rand::random_range(0..list.len())]);
    }
    inventory::spend(ctx, &[(b.cost_item, b.ten_cost)])?;
    let mut items = Vec::with_capacity(TEN);
    for &item in &drawn {
        items.push(give(ctx, item)?);
        gacha::record(ctx, b, item, now);
    }
    info.gacha_times += TEN as u32;
    if wish.is_none_or(|item| drawn.contains(&item)) {
        (info.optional_up_item, info.optional_value) = (0, first);
    } else {
        info.optional_value = (info.optional_value + step).min(100);
    }
    gacha::save(ctx, &info);
    quests::on(ctx, quests::Event::Gacha(TEN as u32));
    ctx.reply(&pb::GachaRsp {
        status: Status::Ok as i32,
        items,
        info: Some(info),
    });
    log!(
        ctx.shared.log,
        "rota-pull",
        player = ctx.player.id(),
        banner = b.id,
        got = drawn,
        wish = wish,
        next = info.optional_value
    );
    Ok(())
}

/// Gives one pulled item; the ItemDetail for the reply.
fn give(ctx: &mut Ctx, item_id: u32) -> Result<pb::ItemDetail, Refused> {
    let quality = ctx.data().items.quality(item_id);
    let again =
        Kind::of(ctx.data(), item_id) == Some(Kind::Fashion) && ctx.player.count(item_id) > 0;
    let mut got = inventory::grant(ctx, &[(item_id, 1)])?;
    let Some(mut detail) = got.pop() else {
        // A stack already full.
        return Ok(pb::ItemDetail {
            extra_quality: quality,
            ..Default::default()
        });
    };
    detail.extra_quality = quality;
    if again {
        // As it is now, with the slot the copy added.
        let held = ctx.player.items_of(item_id).next();
        detail.main_item = held.map(|it| it.info.clone());
        detail.transformed_item = (inventory::grant(ctx, &[DUPLICATE])?.into_iter())
            .filter_map(|d| d.main_item)
            .collect();
    }
    Ok(detail)
}

pub fn choose(ctx: &mut Ctx, req: pb::OptionalUpPoolItemReq) -> HandlerResult {
    let now = unix_now();
    let banner = ctx.data().gacha.banner(req.gacha_id).cloned();
    let Some(b) = banner.filter(|b| b.kind == ROTA && b.open_at(now)) else {
        return refuse(
            Status::CfgNotFound,
            format!("banner {} takes no wish", req.gacha_id),
        );
    };
    let offered = b.pools.contains(&req.poo_id)
        && (ctx.data().gacha.pool(req.poo_id).iter())
            .any(|i| i.item_id == req.item_id && i.offered_at(now));
    ensure!(
        offered,
        Status::GachaItemNotExist,
        "item {} of pool {} is not offered",
        req.item_id,
        req.poo_id
    );
    let mut info = gacha::info(ctx, &b);
    ensure!(
        info.optional_up_item == 0,
        Status::BadReq,
        "the wish for item {} lasts until it comes",
        info.optional_up_item
    );
    info.optional_up_item = req.item_id;
    info.optional_value = ctx.data().gacha.wish.0;
    gacha::save(ctx, &info);
    ctx.reply(&pb::OptionalUpPoolItemRsp {
        status: Status::Ok as i32,
        info: Some(info),
    });
    Ok(())
}
