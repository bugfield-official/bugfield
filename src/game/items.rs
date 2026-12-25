//! Using items from the bag.
//!
//!   ItemUseReq{itemId, num}  -> the item spent; ItemUseRsp{items} lists what it gave:
//!     a vitality potion (bag tag Vitality): RelateID x num of currency 10 (items 180 / 181 /
//!       182: 30 / 60 / 120);
//!     an energy potion (bag tag Energy): RelateID x num of currency 11 (items 170 / 171 / 172:
//!       50 / 100 / 200);
//!     a gift bag (GiftBag table): each of its reward pools rolled once per bag, if the player
//!       has the level and the key item it may ask for;
//!     a food (bag tag Food): one eaten, its buff (game::buffs); the reply lists nothing;
//!     an Agentia potion (gamedata::potions): its global buff for its time per potion, added to
//!       what is left of the same buff (1d then 3d: 4 days); the reply lists nothing, then
//!       ADD_GOLBAL_BUFF and PlayerBuffNotice (game::buffs).  Its effect (no name above the
//!       head, the other gender's fashion) is the client's.
//!     a Monthly Pass Activation Card (bag tag MonthlyCard): its days (game::month_card);
//!     a Pass Activation Card (bag tag BattlePassCard): one opens the pass's paid track
//!       (game::battle_pass).
//!     a Resource Field's key: the field it leads to, the key kept until the player enters
//!       (game::field_keys).
//!     Any other item cannot be used: SYS_ERR, nothing spent (a cooked ingredient, say).
//!   UseItemFriendIntimacyReq{item_id, friend_id} -> {friend_id, intimacy}: a gift (bag tag
//!     IntimacyGift) for a friend: their intimacy + RelateID (item 1502: +10), at most
//!     GlobalConfig IntimacyMax.  One number both friends see (game::friendship).  Already at
//!     the cap: FRIEND_INTIMACY_LIMIT; GlobalConfig IntimacyGiftMaxUseNumber (999) gifts a day,
//!     from 00:00 server time (not the 04:00 game day; game::periods):
//!     FRIEND_INTIMACY_DAY_GIFT_LIMIT; not a friend: PLAYER_NOT_FOUND; nothing spent then.
//!     The day's count: IntimacyGiftDayCountNotice at login (every gift given that day, across
//!     sessions).
//!   ItemSweepReq -> quick obtaining with vitality or Starstones (quick_obtain below).

use super::periods::{Period, PeriodCount};
use super::stamina::{ENERGY, VITALITY};
use super::{
    Ctx, HandlerResult, battle_pass, buffs, field_keys, friendship, inventory, month_card, quests,
    refuse, rolls, stamina,
};
use crate::ensure;
use crate::gamedata::gift_bags::GiftBag;
use crate::gamedata::shop::STARSTONE;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag};

/// Player EXP as an item.
const PLAYER_EXP: u32 = 1;
/// The shipped intimacy cap and daily gifts, if GlobalConfig lacks them.
const INTIMACY_MAX: i64 = 99_999;
const DAILY_GIFTS: i64 = 999;
/// Intimacy gifts given today.
const GIFTS: PeriodCount = PeriodCount {
    count: "intimacy_gifts",
    since: "intimacy_gifts_day",
    every: Period::CalendarDay,
};

pub fn use_item(ctx: &mut Ctx, req: pb::ItemUseReq) -> HandlerResult {
    let (id, num) = (req.item_id, i64::from(req.num.max(1)));
    let Some(cfg) = ctx.data().items.item(id).copied() else {
        return refuse(Status::CfgNotFound, format!("no item {id}"));
    };
    if cfg.tag == Tag::MonthlyCard as i32 {
        return month_card::activate(ctx, id, num);
    }
    if cfg.tag == Tag::BattlePassCard as i32 {
        return battle_pass::activate(ctx, id);
    }
    if ctx.data().field_keys.place(id).is_some() {
        return field_keys::use_key(ctx, id);
    }
    if cfg.tag == Tag::Food as i32 {
        // Checked before the reply, since a food the table gives no buff would be refused after it.
        ensure!(
            ctx.data().foods.buff(id).is_some(),
            Status::SysErr,
            "food {id} has no buff"
        );
        let have = inventory::count(ctx, id);
        ensure!(have >= 1, Status::ItemNotEnough, "food {id}: has none");
        ctx.reply(&pb::ItemUseRsp {
            status: Status::Ok as i32,
            ..Default::default()
        });
        return buffs::eat(ctx, id);
    }
    let level = ctx.player.row.level;
    let gains = if cfg.tag == Tag::Vitality as i32 {
        inventory::spend(ctx, &[(id, num)])?;
        vec![(VITALITY, i64::from(cfg.relate) * num)]
    } else if cfg.tag == Tag::Energy as i32 {
        inventory::spend(ctx, &[(id, num)])?;
        vec![(ENERGY, i64::from(cfg.relate) * num)]
    } else if let Some(bag) = ctx.data().gift_bags.get(&id).cloned() {
        ensure!(
            level >= bag.level,
            Status::BadReq,
            "gift bag {id} needs level {}",
            bag.level
        );
        let mut costs = vec![(id, num)];
        costs.extend(bag.key.map(|(k, n)| (k, n * num)));
        inventory::spend(ctx, &costs)?;
        opened(ctx, &bag, num)
    } else if let Some(potion) = ctx.data().potions.get(id) {
        inventory::spend(ctx, &[(id, num)])?;
        ctx.reply(&pb::ItemUseRsp {
            status: Status::Ok as i32,
            ..Default::default()
        });
        let from = buffs::global_end(ctx, potion.buff).unwrap_or_else(unix_now);
        buffs::give_global(ctx, potion.buff, from + potion.seconds * num);
        return Ok(());
    } else {
        return refuse(
            Status::SysErr,
            format!("item {id} (bag tag {}) cannot be used", cfg.tag),
        );
    };
    let items = inventory::grant(ctx, &gains)?;
    ctx.reply(&pb::ItemUseRsp {
        status: Status::Ok as i32,
        items,
        dungeon_id: 0,
    });
    // A potion: stamina or energy restored.
    let restored = match cfg.tag {
        t if t == Tag::Vitality as i32 => Some(VITALITY),
        t if t == Tag::Energy as i32 => Some(ENERGY),
        _ => None,
    };
    if let Some(restored) = restored {
        quests::on(ctx, quests::Event::Restored(restored));
    }
    Ok(())
}

/// What so many gift bags hold, each of their pools rolled for each.
pub(super) fn opened(ctx: &Ctx, bag: &GiftBag, num: i64) -> Vec<(u32, i64)> {
    (0..num)
        .flat_map(|_| bag.pools.iter())
        .flat_map(|p| rolls::reward(ctx, *p))
        .collect()
}

pub fn gift_friend(ctx: &mut Ctx, req: pb::UseItemFriendIntimacyReq) -> HandlerResult {
    let (id, friend) = (req.item_id, req.friend_id);
    let gift = ctx
        .data()
        .items
        .item(id)
        .filter(|c| c.tag == Tag::IntimacyGift as i32)
        .map(|c| c.relate);
    let Some(value) = gift else {
        return refuse(Status::BadReq, format!("item {id} is no gift"));
    };
    let Some(intimacy) = friendship::intimacy(ctx.player, friend) else {
        return refuse(
            Status::PlayerNotFound,
            format!("player {friend} is not a friend"),
        );
    };
    let items = &ctx.data().items;
    let max = items.global_number("IntimacyMax").unwrap_or(INTIMACY_MAX);
    let daily = (items.global_number("IntimacyGiftMaxUseNumber")).unwrap_or(DAILY_GIFTS);
    ensure!(
        i64::from(intimacy) < max,
        Status::FriendIntimacyLimit,
        "intimacy with {friend} is at its cap {max}"
    );
    ensure!(
        GIFTS.get(ctx) < daily,
        Status::FriendIntimacyDayGiftLimit,
        "{daily} gifts given today"
    );
    inventory::spend(ctx, &[(id, 1)])?;
    GIFTS.add(ctx, 1);
    let intimacy = (i64::from(intimacy) + i64::from(value)).min(max) as u32;
    friendship::set_intimacy(ctx, friend, intimacy);
    ctx.reply(&pb::UseItemFriendIntimacyRsp {
        status: Status::Ok as i32,
        friend_id: friend,
        intimacy,
    });
    Ok(())
}

/// The gifts given today, for the login's notices.
pub fn gift_count_notice(ctx: &Ctx) -> pb::IntimacyGiftDayCountNotice {
    pb::IntimacyGiftDayCountNotice {
        status: Status::Ok as i32,
        count: GIFTS.get(ctx) as u32,
    }
}

/// Player EXP per vitality spent on quick obtaining (no table has it).
const EXP_PER_VITALITY: i64 = 10;

/// ItemSweepReq{item_id, count, is_sweep}: quick obtaining (QuickObtaining table, the price for
/// the player's level; `count` a whole number of its batches) -> ItemSweepRsp {rewards: the
/// items}. With vitality (is_sweep), then EXP_PER_VITALITY x the vitality spent as player EXP;
/// else with Starstones, Rhombites making up those short (inventory::payment), and no EXP.
pub fn quick_obtain(ctx: &mut Ctx, req: pb::ItemSweepReq) -> HandlerResult {
    let (id, count) = (req.item_id, req.count);
    let Some(price) = ctx.data().quick_obtain.price(id, ctx.player.row.level) else {
        return refuse(
            Status::CfgNotFound,
            format!("item {id} cannot be quick obtained"),
        );
    };
    ensure!(
        count > 0 && count % price.num == 0,
        Status::BadReq,
        "{count} of item {id}: it comes in batches of {}",
        price.num
    );
    let batches = i64::from(count / price.num);
    let mut gains = vec![(id, i64::from(count))];
    let cost = if req.is_sweep {
        stamina::recover(ctx);
        let vitality = batches * i64::from(price.vitality);
        gains.push((PLAYER_EXP, vitality * EXP_PER_VITALITY));
        vec![(VITALITY, vitality)]
    } else {
        inventory::payment(ctx, STARSTONE, batches * i64::from(price.starstones))
    };
    inventory::spend(ctx, &cost)?;
    let rewards = inventory::grant(ctx, &gains)?;
    ctx.reply(&pb::ItemSweepRsp {
        status: Status::Ok as i32,
        rewards,
    });
    Ok(())
}
