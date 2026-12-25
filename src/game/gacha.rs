//! Recruitment (gacha): the banners, pulling, and the pull history.
//!
//!   GachaListReq              -> the banners open now, each with its pull count and pity
//!   GachaReq{id, isSingle}    -> 1 or 10 pulls: the items with their extras, the banner's
//!                                GachaInfo; then a PackNotice (the items, then the new totals)
//!   GachaRecordReq{id, page}  -> the history of that banner's kind, newest first, 5 a page
//!                                (every limited banner shares one history; the reply carries
//!                                the page count, not the id or page)
//!
//! Rules, from the game's own banner text (StringGacha: Beginners' Backup, Regular Recruitment
//! and every limited banner):
//!   - base rates: SSR Salvager 1%, SR Salvager 6%, SSR Footage 0.8%, SR Footage 92.2%
//!   - pity: an SSR Salvager within 70 pulls, 50 on Beginners' (`guarantee` = pulls left); any
//!     SSR Salvager resets it. A limited banner's SSR is the featured Salvager half the time,
//!     its pity gives the featured one and only the featured one resets it. Each kind keeps
//!     its own counter: Beginners', Regular, and all limited banners together.
//!   - every 10th pull without an SR Salvager gives one (an SSR does not reset that count;
//!     comprehensive SR 13%, as the text says). A flat 1%, no soft pity; a lost 50/50 does
//!     not reset the limited pity.
//!   - every item also gives Skin Coupons (107): SSR / SR Salvager 1500 / 500, SSR / SR
//!     Footage 500 / 50
//!   - a duplicate Salvager below 5 stars: 3 of its Promotion Certificates + Stardust (111)
//!     16 (SSR) / 3 (SR); at 5 stars: Stardust 40 / 12
//!   - Footage is a new poster instance every time; a duplicate also gives Stardust: 111 x20
//!     (SSR) / 112 x15 (SR) (the duplicates' pay is GlobalConfig's, gamedata::gacha::Duplicate)
//!   - cost: 1 ticket a pull, the banner's ConsumeItem2Num for 10 (8 on Beginners'); the
//!     Beginners' banner closes after MaxTimes (50) pulls
//!   - the tutorial's pull (Regular Recruitment while quest 100013 is in progress, see
//!     gamedata::gacha::TutorialPull) gives Shiika, counted as an SR Salvager
//!
//!   - recruitment opens in the tutorial: a player with neither its unlock item nor its quest is
//!     refused, GACHA_UNLOCK ("Gacha Locked"). A banner without any items is
//!     GACHA_CARD_POOL_FAIL, one without items of the tier drawn GACHA_CARD_REWARD_FAIL.
//!   - Story Footage (the commemorative imprints the main story mails, gamedata::items::
//!     story_gift) is in the Footage pool only for a player who has had it: "After completing
//!     the main story and obtaining special commemorative Footage, it will automatically be
//!     added to the Gacha pool."
//!
//! Rota Featured has rules of its own: game::rota. The Salvager to choose after 300 pulls on
//! Regular Recruitment: game::full_pick.

use super::{
    Ctx, HandlerResult, PlayerState, buffs, collection, gacha_news, inventory, quests, refuse, rota,
};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::gacha::{BEGINNER, Banner, Duplicate, LIMITED, REGULAR, ROTA};
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::{PityRow, System};

const PER_PAGE: usize = 5;
/// Pulls within which an SSR (the featured one on a limited banner) is guaranteed.
pub const HARD_PITY: u32 = 70;
/// The same on the Beginners' banner.
pub const BEGINNER_PITY: u32 = 50;
/// Every this many pulls hold at least one SR Salvager.
pub const SALVAGER_EVERY: u32 = 10;
const SSR_SALVAGER: f64 = 0.01;
const SR_SALVAGER: f64 = 0.06;
const SSR_FOOTAGE: f64 = 0.008;
const SKIN_COUPON: u32 = 107;

/// What one pull is, before the item is picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Featured: the limited banner's own Salvager (always true on other banners).
    SsrSalvager {
        featured: bool,
    },
    SrSalvager,
    SsrFootage,
    SrFootage,
}

impl Tier {
    fn salvager(self) -> bool {
        matches!(self, Tier::SsrSalvager { .. } | Tier::SrSalvager)
    }
}

/// Pulls within which an SSR is guaranteed, by pity group: the banner kind (every limited
/// banner shares one).
pub fn hard_pity(grp: i32) -> u32 {
    if grp == BEGINNER {
        BEGINNER_PITY
    } else {
        HARD_PITY
    }
}

/// One pull's tier from two rolls in [0, 1) (`roll` the rarity, `coin` the limited 50/50),
/// updating the pity counters. `luck`: added to the SSR Salvager rate (the luck buff, else
/// 0), taken from the SR Footage, the rest.
pub fn tier(p: &mut PityRow, limited: bool, roll: f64, coin: f64, luck: f64) -> Tier {
    let ssr = SSR_SALVAGER + luck;
    let mut t = if p.ssr_left <= 1 {
        Tier::SsrSalvager { featured: true }
    } else if roll < ssr {
        Tier::SsrSalvager {
            featured: !limited || coin < 0.5,
        }
    } else if roll < ssr + SR_SALVAGER {
        Tier::SrSalvager
    } else if roll < ssr + SR_SALVAGER + SSR_FOOTAGE {
        Tier::SsrFootage
    } else {
        Tier::SrFootage
    };
    // The 10-pull guarantee replaces only an SR Footage (the text: SSR Footage 0.8% with or
    // without pity); the SR count runs from the last SR Salvager only (an SSR does not reset it).
    if t == Tier::SrFootage && p.sr_since + 1 >= SALVAGER_EVERY {
        t = Tier::SrSalvager;
    }
    count(p, t);
    t
}

/// Count one pull of tier `t` in the pity counters.
fn count(p: &mut PityRow, t: Tier) {
    p.sr_since = if t == Tier::SrSalvager {
        0
    } else {
        p.sr_since + 1
    };
    p.ssr_left = match t {
        Tier::SsrSalvager { featured: true } => hard_pity(p.grp),
        _ => p.ssr_left.saturating_sub(1).max(1),
    };
}

/// The tier of an item by its bag tag and quality (as Pools sorts them).
fn tier_of(data: &GameData, item_id: u32) -> Tier {
    let card = data.items.tag(item_id) == Some(pb::EBagItemTag::Card as i32);
    match (card, data.items.quality(item_id) >= 4) {
        (true, true) => Tier::SsrSalvager { featured: true },
        (true, false) => Tier::SrSalvager,
        (false, true) => Tier::SsrFootage,
        (false, false) => Tier::SrFootage,
    }
}

/// The unlock item of recruitment (PlayerUnlock, EUnlockFunctionType Gacha).
const UNLOCK_ITEM: u32 = 100_000_007;
/// The tutorial quest that gives it, the one before the tutorial's pull.
const UNLOCK_QUEST: u32 = 100_012;

/// Whether the player has recruitment: its unlock item, or its quest done, or the tutorial's
/// pull before them.
fn unlocked(ctx: &Ctx) -> bool {
    let quest = |id: u32| quests::quest(ctx.player, id);
    ctx.player.count(UNLOCK_ITEM) > 0
        || quest(UNLOCK_QUEST).is_some_and(|q| q.complete_count > 0)
        || (ctx.data().gacha.tutorial.as_ref()).is_some_and(|t| quest(t.quest).is_some())
}

/// The tutorial pull's items, if this pull on `b` is it: the banner the tutorial's quest opens,
/// pulled while that quest is in progress (gamedata::gacha::TutorialPull).
fn tutorial_items(ctx: &Ctx, b: &Banner, now: i64) -> Option<Vec<u32>> {
    let t = ctx.data().gacha.tutorial.as_ref()?;
    let doing = quests::quest(ctx.player, t.quest)
        .is_some_and(|q| q.status == pb::QuestStatus::InProgress as i32);
    if b.id != t.banner || !doing {
        return None;
    }
    let items: Vec<u32> = t
        .pools
        .iter()
        .flat_map(|&pool| ctx.data().gacha.pool_items(pool, now))
        .collect();
    (!items.is_empty()).then_some(items)
}

/// A banner's item pools by tier, at `now` (pools by their items' bag tag and quality; a
/// limited banner's BigGuaranteePoolID is its featured Salvager).
#[derive(Debug, Default)]
pub struct Pools {
    pub featured: Vec<u32>,
    pub ssr_salvager: Vec<u32>,
    pub sr_salvager: Vec<u32>,
    pub ssr_footage: Vec<u32>,
    pub sr_footage: Vec<u32>,
}

impl Pools {
    pub fn of(data: &GameData, b: &Banner, now: i64) -> Self {
        let mut p = Pools::default();
        for &pool in &b.pools {
            let items = data.gacha.pool_items(pool, now);
            let Some(&first) = items.first() else {
                continue;
            };
            let card = data.items.tag(first) == Some(pb::EBagItemTag::Card as i32);
            let ssr = data.items.quality(first) >= 4;
            let list = match (card, ssr) {
                (true, true) if b.kind == LIMITED && b.guarantee_pool == Some(pool) => {
                    &mut p.featured
                }
                (true, true) => &mut p.ssr_salvager,
                (true, false) => &mut p.sr_salvager,
                (false, true) => &mut p.ssr_footage,
                (false, false) => &mut p.sr_footage,
            };
            list.extend(items);
        }
        if p.featured.is_empty() {
            p.featured = p.ssr_salvager.clone();
        }
        p
    }

    /// Story Footage stays out until the player has had it (from its story's mail; an
    /// imported account's poster book counts too).
    fn keep_earned_story_footage(&mut self, p: &PlayerState, data: &GameData) {
        let earned = |i: &u32| {
            !data.items.story_footage.contains(i)
                || collection::ever_had(p, *i)
                || p.record::<()>(System::PosterBook, 0, (*i).into()).is_some()
        };
        self.ssr_footage.retain(earned);
        self.sr_footage.retain(earned);
    }

    fn of_tier(&self, t: Tier) -> &[u32] {
        match t {
            Tier::SsrSalvager { featured: true } => &self.featured,
            Tier::SsrSalvager { featured: false } => &self.ssr_salvager,
            Tier::SrSalvager => &self.sr_salvager,
            Tier::SsrFootage => &self.ssr_footage,
            Tier::SrFootage => &self.sr_footage,
        }
    }
}

/// The pity counter of a banner kind.
fn pity(ctx: &Ctx, grp: i32) -> PityRow {
    ctx.player.gacha_pity.get(&grp).copied().unwrap_or(PityRow {
        grp,
        ssr_left: hard_pity(grp),
        sr_since: 0,
    })
}

/// A banner's GachaInfo as the player has it, with the pity of its group.
pub(super) fn info(ctx: &Ctx, b: &Banner) -> pb::GachaInfo {
    let mut info = ctx
        .player
        .record::<pb::GachaInfo>(System::Gachas, 0, b.id.into())
        .unwrap_or(pb::GachaInfo {
            gacha_id: b.id,
            ..Default::default()
        });
    if matches!(b.kind, BEGINNER | REGULAR | LIMITED) {
        info.guarantee = pity(ctx, b.kind).ssr_left;
    }
    info
}

pub(super) fn save(ctx: &mut Ctx, info: &pb::GachaInfo) {
    ctx.player
        .put_record(System::Gachas, 0, info.gacha_id.into(), info, &mut ctx.uow);
}

/// One pulled item into the history of the banner's kind.
pub(super) fn record(ctx: &mut Ctx, b: &Banner, item_id: u32, now: i64) {
    let kind = b.kind.into();
    let id = ctx.player.next_record_id(System::GachaRecords, kind);
    let rec = pb::PlayerGachaRecord {
        gacha_id: b.id,
        item_id,
        gacha_time: now,
    };
    ctx.player
        .put_record(System::GachaRecords, kind, id, &rec, &mut ctx.uow);
}

fn listed(b: &Banner, info: &pb::GachaInfo, now: i64) -> bool {
    b.open_at(now) && b.max_times.is_none_or(|m| info.gacha_times < m)
}

pub fn list(ctx: &mut Ctx, _req: pb::GachaListReq) -> HandlerResult {
    let now = unix_now();
    let gachas = ctx
        .data()
        .gacha
        .banners
        .iter()
        .map(|b| (b, info(ctx, b)))
        .filter(|(b, i)| listed(b, i, now))
        .map(|(_, i)| i)
        .collect();
    ctx.reply(&pb::GachaListRsp {
        status: Status::Ok as i32,
        gachas,
    });
    Ok(())
}

pub fn pull(ctx: &mut Ctx, req: pb::GachaReq) -> HandlerResult {
    let now = unix_now();
    let Some(b) = ctx.data().gacha.banner(req.gacha_id).cloned() else {
        return refuse(
            Status::GachaTypeNotExist,
            format!("no banner {}", req.gacha_id),
        );
    };
    ensure!(
        b.open_at(now),
        Status::GachaTypeNotExist,
        "banner {} is closed",
        b.id
    );
    ensure!(
        unlocked(ctx),
        Status::GachaUnlock,
        "player {} has not unlocked recruitment",
        ctx.player.id()
    );
    let pools = &ctx.data().gacha;
    ensure!(
        b.pools.iter().any(|&pool| !pools.pool(pool).is_empty()),
        Status::GachaCardPoolFail,
        "banner {}: no items at all",
        b.id
    );
    if b.kind == ROTA {
        return rota::pull(ctx, &b, req.is_single, now);
    }
    ensure!(
        matches!(b.kind, BEGINNER | REGULAR | LIMITED),
        Status::ModuleClose,
        "not built: banner {} of kind {}",
        b.id,
        b.kind
    );
    let n: u32 = if req.is_single { 1 } else { 10 };
    let mut gi = info(ctx, &b);
    if let Some(max) = b.max_times {
        ensure!(
            gi.gacha_times + n <= max,
            Status::GachaNumMax,
            "banner {} allows {max} pulls, {} done",
            b.id,
            gi.gacha_times
        );
    }
    let mut pools = Pools::of(ctx.data(), &b, now);
    pools.keep_earned_story_footage(ctx.player, ctx.data());
    // Draw everything first: a refusal below leaves nothing changed.
    let mut p = pity(ctx, b.kind);
    let mut drawn = Vec::with_capacity(n as usize);
    if let Some(items) = tutorial_items(ctx, &b, now) {
        // The tutorial's pull: its first item is the tutorial pool's (Shiika).
        let item_id = items[rand::random_range(0..items.len())];
        let t = tier_of(ctx.data(), item_id);
        count(&mut p, t);
        drawn.push((t, item_id));
    }
    let luck = (ctx.data().gacha.luck)
        .filter(|l| buffs::has_global(ctx, l.buff))
        .map_or(0.0, |l| l.ssr_bonus);
    for _ in drawn.len()..n as usize {
        let t = tier(
            &mut p,
            b.kind == LIMITED,
            rand::random::<f64>(),
            rand::random::<f64>(),
            luck,
        );
        let list = pools.of_tier(t);
        ensure!(
            !list.is_empty(),
            Status::GachaCardRewardFail,
            "banner {}: no items for {t:?}",
            b.id
        );
        drawn.push((t, list[rand::random_range(0..list.len())]));
    }
    let cost = if req.is_single { 1 } else { b.ten_cost };
    inventory::spend(ctx, &[(b.cost_item, cost)])?;
    let mut items = Vec::with_capacity(drawn.len());
    for &(t, item_id) in &drawn {
        let d = give(ctx, t, item_id)?;
        inventory::show(ctx, d.clone());
        items.push(d);
        record(ctx, &b, item_id, now);
    }
    ctx.player.put_gacha_pity(p, &mut ctx.uow);
    gi.gacha_times += n;
    gi.guarantee = p.ssr_left;
    save(ctx, &gi);
    quests::on(ctx, quests::Event::Gacha(n));
    ctx.reply(&pb::GachaRsp {
        status: Status::Ok as i32,
        items,
        info: Some(gi),
    });
    let got: Vec<u32> = drawn.iter().map(|(_, item)| *item).collect();
    gacha_news::pulled(ctx, &got);
    log!(
        ctx.shared.log,
        "gacha-pull",
        player = ctx.player.id(),
        banner = b.id,
        n = n,
        got = drawn
            .iter()
            .map(|(t, i)| format!("{t:?}:{i}"))
            .collect::<Vec<_>>(),
        guarantee = p.ssr_left
    );
    Ok(())
}

/// Give one pulled item with its extras; the ItemDetail for the reply. A character, new or a
/// duplicate, as inventory::give_character, with the pull's skin coupons.
fn give(ctx: &mut Ctx, t: Tier, item_id: u32) -> Result<pb::ItemDetail, super::Refused> {
    let ssr = matches!(t, Tier::SsrSalvager { .. } | Tier::SsrFootage);
    let mut d = if t.salvager() {
        let coupons = (SKIN_COUPON, if ssr { 1500 } else { 500 });
        inventory::give_character(ctx, item_id, &[coupons])?
    } else {
        let mut extras: Vec<(u32, i64)> = Vec::new();
        if ctx.player.items_of(item_id).next().is_some() {
            let quality = ctx.data().items.quality(item_id);
            extras.extend(ctx.data().gacha.duplicate_pay(Duplicate::Poster, quality));
        }
        extras.push((SKIN_COUPON, if ssr { 500 } else { 50 }));
        let main = inventory::add_poster(ctx, item_id);
        pb::ItemDetail {
            main_item: Some(main),
            extras: (inventory::grant(ctx, &extras)?.into_iter())
                .filter_map(|d| d.main_item)
                .collect(),
            ..Default::default()
        }
    };
    d.extra_quality = ctx.data().items.quality(item_id);
    Ok(d)
}

pub fn records(ctx: &mut Ctx, req: pb::GachaRecordReq) -> HandlerResult {
    let kind = ctx
        .data()
        .gacha
        .banner(req.gacha_id)
        .map_or(-1, |b| i64::from(b.kind));
    let mut all: Vec<pb::PlayerGachaRecord> = ctx.player.records(System::GachaRecords, kind);
    all.reverse();
    let total_page = all.len().div_ceil(PER_PAGE) as u32;
    let page = req.page.max(1) as usize;
    let records = all
        .into_iter()
        .skip((page - 1) * PER_PAGE)
        .take(PER_PAGE)
        .collect();
    ctx.reply(&pb::GachaRecordRsp {
        status: Status::Ok as i32,
        total_page,
        records,
        ..Default::default()
    });
    Ok(())
}
