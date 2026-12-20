//! Changing the bag: the one way any system (rewards, the shop, item use, battles) adds or
//! takes items.
//!
//! The reply lists what was gained (ItemDetail, num = the amount gained); after the reply one
//! PackNotice lists every item the request touched with its new total, spent currency included.
//! An item the player had none of before comes with isNew in both (the client's "New item
//! discovered"). A character gained is in the PackNotice too, whole: the client adds it to its
//! list from there. Player EXP (bag tag PlayerExp, item 1) is not a stack: it raises the player's
//! EXP and level (PlayerLevelExpNotice) and shows in the PackNotice without a count.
//!
//! Grants and spends are all or nothing: every item is checked before anything changes.
//! Weapons and armor arrive as new instances rolled for the player's and world level
//! (game::equipment), posters as new instances at star 1; instance ids are never given twice.
//! A chest rolls its gear when opened (`roll_new`) and the pickup puts that very piece in the
//! bag (`grant_rolled`). A weapon attachment is one item whose level each copy raises
//! (game::attachments). Pets and cards that are no character are not granted this way (refused
//! CFG_NOT_FOUND, logged as "not built").

use super::state::Item;
use super::{
    Ctx, HandlerResult, Refused, ability, actions, attachments, collection, dye, equipment, quests,
    refuse,
};
use crate::gamedata::GameData;
use crate::gamedata::gacha::Duplicate;
use crate::gamedata::shop::{RHOMBITE, STARSTONE};
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, item_info::Item as Kind};

/// What one request changed in the bag.
#[derive(Debug, Default)]
pub struct Changes {
    /// Item rows, in the order first touched.
    rows: Vec<i64>,
    /// EXP items granted (shown without a count).
    exp_items: Vec<u32>,
    level: bool,
    /// Whole items to show first, as given (see `show`).
    details: Vec<pb::ItemDetail>,
    /// Items the player had none of before this request (shown with isNew).
    new_items: Vec<u32>,
    /// An action was unlocked by an item gained (AchieveActionUnLockNotice after the bag's).
    actions: bool,
}

impl Changes {
    pub fn row(&mut self, row: i64) {
        if !self.rows.contains(&row) {
            self.rows.push(row);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && self.exp_items.is_empty()
            && !self.level
            && self.details.is_empty()
            && !self.actions
    }

    /// An action was unlocked: the client hears its unlocks after the bag's notice.
    pub fn action_unlocked(&mut self) {
        self.actions = true;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Stack,
    Exp,
    Outfit,
    /// One new instance per item: weapons, armor, posters.
    Instance,
    /// A character (bag tag Card): new, or a duplicate's pay (`give_character`).
    Character,
    /// A weapon attachment: new, or a level more (game::attachments).
    Attachment,
    /// Days of the Monthly Pass (bag tag MoonCard: RelateID days each), never in the bag.
    MonthCardDays,
}

/// Whether the bag can take an item (known, of a kind granted this way).
pub fn grantable(data: &GameData, item_id: u32) -> bool {
    way(data, item_id).is_ok()
}

/// Whether each copy of an item is an instance of its own (weapons, armor, posters).
pub fn is_instance(data: &GameData, item_id: u32) -> bool {
    matches!(way(data, item_id), Ok((_, Way::Instance)))
}

/// How an item is held, by its bag tag; refused for unknown items and kinds not built yet.
fn way(data: &GameData, item_id: u32) -> Result<(i32, Way), Refused> {
    let Some(tag) = data.items.tag(item_id) else {
        return refuse(Status::CfgNotFound, format!("no item {item_id}"));
    };
    let way = match Tag::try_from(tag) {
        Ok(Tag::PlayerExp) => Way::Exp,
        Ok(Tag::MoonCard) => Way::MonthCardDays,
        Ok(Tag::Fashion) => Way::Outfit,
        Ok(Tag::Weapon | Tag::Armor | Tag::Poster) => Way::Instance,
        Ok(Tag::Card) if data.characters.contains_key(&item_id) => Way::Character,
        Ok(Tag::Inscription) if data.attachments.get(item_id).is_some() => Way::Attachment,
        Ok(Tag::Card | Tag::Pet | Tag::Inscription) => {
            return refuse(
                Status::CfgNotFound,
                format!("not built: granting item {item_id} (bag tag {tag})"),
            );
        }
        _ => Way::Stack,
    };
    Ok((tag, way))
}

/// The same items with their amounts added up, in first-seen order; refused for amounts <= 0.
fn merged(list: &[(u32, i64)]) -> Result<Vec<(u32, i64)>, Refused> {
    let mut out: Vec<(u32, i64)> = Vec::new();
    for &(id, n) in list {
        if n <= 0 {
            return refuse(Status::BadReq, format!("amount {n} of item {id}"));
        }
        match out.iter_mut().find(|(i, _)| *i == id) {
            Some((_, m)) => *m += n,
            None => out.push((id, n)),
        }
    }
    Ok(out)
}

pub fn stack_info(item_id: u32, tag: i32, num: i64) -> pb::ItemInfo {
    pb::ItemInfo {
        item_id,
        item_tag: tag,
        item: Some(Kind::BaseItem(pb::BaseItem { item_id, num })),
        ..Default::default()
    }
}

/// A new outfit, with its own colours alone.
fn outfit_info(item_id: u32, tag: i32) -> pb::ItemInfo {
    pb::ItemInfo {
        item_id,
        item_tag: tag,
        item: Some(Kind::Outfit(pb::Outfit {
            outfit_id: item_id,
            dye_schemes: vec![pb::OutfitDyeScheme {
                scheme_index: 0,
                is_un_lock: true,
                ..Default::default()
            }],
        })),
        ..Default::default()
    }
}

pub fn detail(info: pb::ItemInfo) -> pb::ItemDetail {
    pb::ItemDetail {
        main_item: Some(info),
        ..Default::default()
    }
}

/// How many of an item the player has.
pub fn count(ctx: &Ctx, item_id: u32) -> i64 {
    ctx.player.count(item_id)
}

/// A look the player chose (a wallpaper, frame, pendant, badge, umbrella): `item` must be of bag
/// tag `tag` (else `unknown`) and held (else `locked`). Holding it is its unlock, wherever it
/// came from (shops, wishing trees, rewards, mail).
pub fn check_held(
    ctx: &Ctx,
    item: u32,
    tag: Tag,
    unknown: Status,
    locked: Status,
) -> Result<(), Refused> {
    let name = tag.as_str_name();
    crate::ensure!(
        ctx.data().items.tag(item) == Some(tag as i32),
        unknown,
        "{item} is no {name} item"
    );
    crate::ensure!(count(ctx, item) > 0, locked, "{name} {item} is not held");
    Ok(())
}

/// Whether every item can be granted (known, of a kind that is built).
pub fn can_grant(data: &GameData, gains: &[(u32, i64)]) -> HandlerResult {
    for &(id, _) in gains {
        way(data, id)?;
    }
    Ok(())
}

/// The most of one item a player holds: the client counts a stack in 32 bits (ItemModel.Count),
/// so more would show wrong there.
pub const STACK_MAX: i64 = i32::MAX as i64;

/// Add items to the bag. Returns what was gained, for the reply: a stack stops at STACK_MAX,
/// the rest is lost (logged "stack-full") and the reply lists only what was added (nothing for
/// a stack already full).
pub fn grant(ctx: &mut Ctx, gains: &[(u32, i64)]) -> Result<Vec<pb::ItemDetail>, Refused> {
    let gains = merged(gains)?;
    if gains.is_empty() {
        return Ok(vec![]);
    }
    let ways = gains
        .iter()
        .map(|&(id, _)| way(ctx.data(), id))
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(gains.len());
    for (&(item_id, n), (tag, way)) in gains.iter().zip(ways) {
        let new = !matches!(way, Way::Exp | Way::Character | Way::MonthCardDays)
            && ctx.player.count(item_id) == 0;
        let first = out.len();
        match way {
            Way::Stack => {
                let held = ctx.player.count(item_id);
                let total = held.saturating_add(n).min(STACK_MAX);
                if total - held < n {
                    log!(
                        ctx.shared.log,
                        "stack-full",
                        player = ctx.player.id(),
                        item = item_id,
                        lost = n - (total - held)
                    );
                }
                let shared = ctx.shared;
                let row = ctx.player.set_stack(
                    item_id,
                    tag,
                    total,
                    || shared.new_item_row(),
                    &mut ctx.uow,
                );
                ctx.bag.row(row);
                if total > held {
                    out.push(detail(stack_info(item_id, tag, total - held)));
                }
            }
            Way::Exp => {
                add_exp(ctx, n);
                if !ctx.bag.exp_items.contains(&item_id) {
                    ctx.bag.exp_items.push(item_id);
                }
                out.push(detail(stack_info(item_id, tag, n)));
            }
            Way::Outfit => {
                let info = outfit_info(item_id, tag);
                // The first copy is the outfit; each one more adds a dye slot.
                for _ in 0..n {
                    if ctx.player.count(item_id) > 0 {
                        dye::duplicate(ctx, item_id);
                        continue;
                    }
                    let row = ctx.player.add_item(
                        Item {
                            row_id: ctx.shared.new_item_row(),
                            item_id,
                            tag,
                            instance_id: 0,
                            num: 1,
                            info: info.clone(),
                        },
                        &mut ctx.uow,
                    );
                    ctx.bag.row(row);
                }
                out.push(detail(info));
            }
            Way::Instance => {
                for _ in 0..n {
                    let info = roll_new(ctx, item_id)?;
                    out.push(detail(put_instance(ctx, info)));
                }
            }
            Way::Character => {
                for _ in 0..n {
                    let d = give_character(ctx, item_id, &[])?;
                    show(ctx, d.clone());
                    out.push(d);
                }
            }
            Way::Attachment => out.push(detail(attachments::give(ctx, item_id, n)?)),
            Way::MonthCardDays => {
                let days = ctx.data().items.item(item_id).map_or(0, |c| c.relate);
                super::month_card::got(ctx, i64::from(days) * n);
                out.push(detail(stack_info(item_id, tag, n)));
            }
        }
        if new && let Some(gained) = out.get_mut(first) {
            mark_new(ctx, gained);
        }
    }
    log!(
        ctx.shared.log,
        "bag-grant",
        player = ctx.player.id(),
        items = gains,
        by = ctx.request
    );
    collection::remember(ctx, &gains);
    actions::unlock_by_items(ctx, &gains);
    ability::opened(ctx, &gains);
    for &(item, n) in &gains {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        ctx.quests.later(quests::Event::Gained { item, n });
    }
    Ok(out)
}

/// The most copies of one item `preview` lists one by one.
const PREVIEW_MAX: i64 = 20;

/// Items as a reward window shows them before the player has them (they wait in a mail): each of
/// its kind, as `grant` would return it, but of no instance. Ones that cannot be granted are
/// left out.
pub fn preview(ctx: &Ctx, items: &[(u32, i64)]) -> Vec<pb::ItemDetail> {
    let data = ctx.data();
    let level = equipment::new_level(data, ctx.player.row.level, ctx.player.profile.world_level);
    let mut out = Vec::new();
    for &(item_id, n) in items {
        let Ok((tag, way)) = way(data, item_id) else {
            continue;
        };
        let of = |kind| pb::ItemInfo {
            item_id,
            item_tag: tag,
            item: Some(kind),
            ..Default::default()
        };
        match way {
            Way::Stack | Way::Exp | Way::MonthCardDays => out.push(stack_info(item_id, tag, n)),
            Way::Outfit => out.push(outfit_info(item_id, tag)),
            Way::Instance => {
                let copies = (0..n.min(PREVIEW_MAX))
                    .filter_map(|_| rolled(data, item_id, level, 0).ok())
                    .map(|(_, kind)| of(kind));
                out.extend(copies);
            }
            Way::Character => out.push(of(Kind::Character(Box::new(pb::Character {
                character_id: item_id,
                ..Default::default()
            })))),
            Way::Attachment => out.push(of(Kind::Inscription(pb::Inscription {
                inscription_id: item_id,
                level: u32::try_from(n).unwrap_or(u32::MAX),
                ..Default::default()
            }))),
        }
    }
    out.into_iter().map(detail).collect()
}

/// A character given (a pull, a reward).
///
/// One the player lacks joins them. One they have pays as a pull's duplicate: under 5 stars, 3
/// of its Promotion Certificates (transformedItem: the client's duplicate animation shows them)
/// and its quality's Gacha_Character_Quality{q}_Reward (Stardust 16 for an SSR, 3 for an SR);
/// at 5 stars, only Gacha_Character_FullStarQuality{q}_Reward (40 / 12). `more` is the
/// source's own extras (a pull's skin coupons; other rewards have none).
pub fn give_character(
    ctx: &mut Ctx,
    char_id: u32,
    more: &[(u32, i64)],
) -> Result<pb::ItemDetail, Refused> {
    let quality = ctx.data().items.quality(char_id);
    let (mut transformed, mut extras) = (Vec::new(), Vec::new());
    let main = match ctx.player.character(char_id).map(|c| c.star) {
        Some(star) => {
            let kind = if star < 5 {
                let cert = (ctx.data().characters.get(&char_id)).map_or(0, |c| c.repeat_item);
                if cert != 0 {
                    transformed.push((cert, 3));
                }
                Duplicate::Character
            } else {
                Duplicate::FullStarCharacter
            };
            extras.extend(ctx.data().gacha.duplicate_pay(kind, quality));
            pb::Character {
                character_id: char_id,
                ..Default::default()
            }
        }
        None => add_character(ctx, char_id)?,
    };
    extras.extend_from_slice(more);
    let mains = |d: Vec<pb::ItemDetail>| d.into_iter().filter_map(|d| d.main_item).collect();
    let transformed_item = mains(grant(ctx, &transformed)?);
    let extras = mains(grant(ctx, &extras)?);
    Ok(pb::ItemDetail {
        main_item: Some(pb::ItemInfo {
            item_id: char_id,
            item_tag: Tag::Card as i32,
            item: Some(Kind::Character(Box::new(main))),
            ..Default::default()
        }),
        transformed_item,
        extras,
        ..Default::default()
    })
}

/// An item the player had none of before (ItemInfo.isNew, which makes the client show "New item
/// discovered"; set in the reply and again in the PackNotice, never kept).
fn mark_new(ctx: &mut Ctx, d: &mut pb::ItemDetail) {
    if let Some(info) = d.main_item.as_mut() {
        info.is_new = true;
        if !ctx.bag.new_items.contains(&info.item_id) {
            ctx.bag.new_items.push(info.item_id);
        }
    }
}

/// The (item, amount) of an item that is no instance.
fn stack_of(info: &pb::ItemInfo) -> (u32, i64) {
    match &info.item {
        Some(Kind::BaseItem(b)) => (b.item_id, b.num),
        _ => (info.item_id, 1),
    }
}

/// Add items already rolled, as a chest showed them: weapons, armor and posters keep their
/// instance (id and stats), anything else is granted as `grant` does. All or nothing.
pub fn grant_rolled(
    ctx: &mut Ctx,
    items: Vec<pb::ItemInfo>,
) -> Result<Vec<pb::ItemDetail>, Refused> {
    let stacks: Vec<(u32, i64)> = items
        .iter()
        .filter(|i| instance_id(i) == 0)
        .map(stack_of)
        .collect();
    can_grant(ctx.data(), &stacks)?;
    let mut out = Vec::with_capacity(items.len());
    for info in items {
        if instance_id(&info) == 0 {
            out.extend(grant(ctx, &[stack_of(&info)])?);
            continue;
        }
        log!(
            ctx.shared.log,
            "bag-grant",
            player = ctx.player.id(),
            items = [(info.item_id, 1)],
            by = ctx.request
        );
        let new = ctx.player.count(info.item_id) == 0;
        let item = info.item_id;
        collection::remember(ctx, &[(item, 1)]);
        ctx.quests.later(quests::Event::Gained { item, n: 1 });
        let mut d = detail(put_instance(ctx, info));
        if new {
            mark_new(ctx, &mut d);
        }
        out.push(d);
    }
    Ok(out)
}

/// Change an owned item's data (`change` edits a copy and says whether it changed anything).
/// The item is shown in the PackNotice. False when the player lacks it or nothing changed.
pub fn change_item(
    ctx: &mut Ctx,
    item_id: u32,
    change: impl FnOnce(&mut pb::ItemInfo) -> bool,
) -> bool {
    let Some(it) = ctx.player.items_of(item_id).next() else {
        return false;
    };
    let (row, mut info) = (it.row_id, it.info.clone());
    if !change(&mut info) {
        return false;
    }
    ctx.player.set_item_info(row, info, &mut ctx.uow);
    ctx.bag.row(row);
    true
}

/// What paying `cost` of `currency` takes from the bag: a Starstone price the player can't
/// fully pay takes all their Starstones and Rhombites for the rest, one each (the client offers
/// that whenever Starstones run short: buying recruit tickets before a pull, finishing a study).
pub fn payment(ctx: &Ctx, currency: u32, cost: i64) -> Vec<(u32, i64)> {
    let have = count(ctx, currency);
    if currency != STARSTONE || have >= cost {
        return vec![(currency, cost)];
    }
    let mut pay = vec![(RHOMBITE, cost - have)];
    if have > 0 {
        pay.push((STARSTONE, have));
    }
    pay
}

/// Take items from the bag; refused (ITEM_NOT_ENOUGH) unless the player has them all. Stamina
/// spent may give Wish Fragments (game::play_rewards).
pub fn spend(ctx: &mut Ctx, costs: &[(u32, i64)]) -> HandlerResult {
    spend_runs(ctx, costs, 1)
}

/// `spend` for `runs` plays paid at once (a resource stage's run counting ×2 / ×3): Stamina in
/// it gives Wish Fragments as `runs` separate spends would.
pub fn spend_runs(ctx: &mut Ctx, costs: &[(u32, i64)], runs: u32) -> HandlerResult {
    if costs.iter().any(|c| c.0 == super::stamina::ENERGY) {
        super::stamina::refill_energy(ctx)?; // A player online across the reset
    }
    let costs = merged(costs)?;
    for &(item_id, n) in &costs {
        let (_, way) = way(ctx.data(), item_id)?;
        let have = ctx.player.count(item_id);
        if way != Way::Stack || have < n {
            return refuse(
                Status::ItemNotEnough,
                format!("item {item_id}: has {have}, needs {n}"),
            );
        }
    }
    for &(item_id, n) in &costs {
        let it = ctx.player.stack(item_id).expect("checked above");
        let (tag, total) = (it.tag, it.num - n);
        let row = ctx
            .player
            .set_stack(item_id, tag, total, || unreachable!(), &mut ctx.uow);
        ctx.bag.row(row);
    }
    log!(
        ctx.shared.log,
        "bag-spend",
        player = ctx.player.id(),
        items = costs,
        by = ctx.request
    );
    for &(item, n) in &costs {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        ctx.quests.later(quests::Event::Spent { item, n });
    }
    if costs.iter().any(|c| c.0 == super::stamina::VITALITY) {
        super::play_rewards::stamina_spent(ctx, runs);
    }
    Ok(())
}

/// Level and EXP after gaining `n` EXP: level up through the PlayerLevel table; at the top
/// level EXP stops at that level's need.
pub fn level_up(items: &crate::gamedata::items::Items, level: u32, exp: u32, n: i64) -> (u32, u32) {
    let (mut level, mut exp) = (level.max(1), u64::from(exp) + n.max(0) as u64);
    while let Some(need) = items.exp_to_next(level) {
        if exp < u64::from(need) {
            break;
        }
        exp -= u64::from(need);
        level += 1;
    }
    if items.exp_to_next(level).is_none() {
        let cap = items.player_levels.last().copied().unwrap_or(0);
        exp = exp.min(u64::from(cap));
    }
    (level, exp as u32)
}

fn add_exp(ctx: &mut Ctx, n: i64) {
    let (level, exp) = level_up(
        &ctx.shared.data.items,
        ctx.player.row.level,
        ctx.player.row.exp,
        n,
    );
    if (level, exp) != (ctx.player.row.level, ctx.player.row.exp) {
        ctx.player.set_level_exp(level, exp, &mut ctx.uow);
        ctx.bag.level = true;
    }
}

/// Holds back the items changed so far for the player's next own PackNotice, instead of sending
/// one now. This is for a change someone else caused that its own notice already showed (a
/// plaza like's reward comes alone; the fragments' new total goes with the owner's next bag
/// change).
pub fn show_later(ctx: &mut Ctx) {
    for row in std::mem::take(&mut ctx.bag.rows) {
        if !ctx.session.bag_later.contains(&row) {
            ctx.session.bag_later.push(row);
        }
    }
}

/// After the reply: one PackNotice with the new totals, then the level if it changed.
pub fn flush(ctx: &mut Ctx) {
    send_changes(ctx, false);
}

/// Now, before the reply: the changes so far as the PackNotice that empties the exploration
/// bag (isClearTempPack: its items have just moved into the inventory; game::temp_pack).
pub fn flush_clearing_temp_pack(ctx: &mut Ctx) {
    send_changes(ctx, true);
}

fn send_changes(ctx: &mut Ctx, clear_temp_pack: bool) {
    if ctx.bag.is_empty() {
        return;
    }
    let mut changes = std::mem::take(&mut ctx.bag);
    for row in std::mem::take(&mut ctx.session.bag_later) {
        changes.row(row); // Shown now, with this change (`show_later`)
    }
    let mut items: Vec<pb::ItemDetail> = changes.details;
    items.extend(
        changes
            .rows
            .iter()
            .filter_map(|r| ctx.player.item_by_row(*r))
            .map(|it| {
                detail(pb::ItemInfo {
                    is_new: changes.new_items.contains(&it.item_id),
                    ..it.info.clone()
                })
            }),
    );
    items.extend(changes.exp_items.iter().map(|&id| {
        let tag = ctx.data().items.tag(id).unwrap_or(Tag::PlayerExp as i32);
        detail(stack_info(id, tag, 0))
    }));
    if !items.is_empty() {
        ctx.notify(&pb::PackNotice {
            status: Status::Ok as i32,
            items,
            is_clear_temp_pack: clear_temp_pack,
            ..Default::default()
        });
    }
    if changes.actions {
        ctx.notify(&actions::login_notices(ctx.player).1);
    }
    if changes.level {
        ctx.notify(&pb::PlayerLevelExpNotice {
            status: Status::Ok as i32,
            level: ctx.player.row.level,
            exp: ctx.player.row.exp,
        });
    }
}

// --- whole things: posters and characters (recruitment) --------------------------------

/// Show an item first in this request's PackNotice, as the game shows what a recruitment gave
/// (the item with its extras) and any character gained, before the new totals.
pub fn show(ctx: &mut Ctx, d: pb::ItemDetail) {
    ctx.bag.details.push(d);
}

/// A new poster instance, at star 1. Returns its ItemInfo.
pub fn add_poster(ctx: &mut Ctx, poster_id: u32) -> pb::ItemInfo {
    let poster = Kind::Poster(pb::PosterInstance {
        poster_id,
        star: 1,
        ..Default::default()
    });
    let info = with_new_id(ctx, poster_id, Tag::Poster, poster);
    put_instance(ctx, info)
}

/// A new weapon, armor piece or poster as the player gets one (equipment at a level for the
/// player's and world level), with its instance id but not yet in the bag: a chest shows it
/// so before the pickup (`grant_rolled` puts it in).
pub fn roll_new(ctx: &mut Ctx, item_id: u32) -> Result<pb::ItemInfo, Refused> {
    let (level, world) = (ctx.player.row.level, ctx.player.profile.world_level);
    let level = equipment::new_level(ctx.data(), level, world);
    roll_instance(ctx, item_id, level, 0)
}

/// A new instance of a weapon, armor piece or poster, not yet in the bag (`rolled`), with its
/// instance id.
fn roll_instance(
    ctx: &mut Ctx,
    item_id: u32,
    level: u32,
    wearer: u32,
) -> Result<pb::ItemInfo, Refused> {
    let (tag, kind) = rolled(ctx.data(), item_id, level, wearer)?;
    Ok(with_new_id(ctx, item_id, tag, kind))
}

/// A weapon, armor piece or poster of no instance yet: equipment rolled at `level` and worn by
/// `wearer` (0: nobody).
fn rolled(data: &GameData, item_id: u32, level: u32, wearer: u32) -> Result<(Tag, Kind), Refused> {
    let (tag, kind) = match data.items.tag(item_id).map(Tag::try_from) {
        Some(Ok(Tag::Weapon)) => (
            Tag::Weapon,
            equipment::weapon(data, item_id, level).map(|w| {
                Kind::Weapon(pb::WeaponInstance {
                    wearer_id: wearer,
                    ..w
                })
            }),
        ),
        Some(Ok(Tag::Armor)) => (
            Tag::Armor,
            equipment::armor(data, item_id, level).map(|a| {
                Kind::Armor(pb::ArmorInstance {
                    wearer_id: wearer,
                    ..a
                })
            }),
        ),
        Some(Ok(Tag::Poster)) => (
            Tag::Poster,
            Some(Kind::Poster(pb::PosterInstance {
                poster_id: item_id,
                star: 1,
                ..Default::default()
            })),
        ),
        _ => {
            return refuse(
                Status::CfgNotFound,
                format!("item {item_id} is no equipment or poster"),
            );
        }
    };
    let Some(kind) = kind else {
        return refuse(
            Status::CfgNotFound,
            format!("no property row for item {item_id}"),
        );
    };
    Ok((tag, kind))
}

/// The counter keeping the last instance id given for a kind.
fn id_counter(tag: Tag) -> &'static str {
    match tag {
        Tag::Weapon => "instance_weapon",
        Tag::Armor => "instance_armor",
        _ => "instance_poster",
    }
}

/// An instance with the next instance id of its kind. An id is never given twice, even to
/// gear rolled and never taken (a chest's unpicked weapon keeps its id in the mail and the next
/// chest's weapon has the one after).
fn with_new_id(ctx: &mut Ctx, item_id: u32, tag: Tag, kind: Kind) -> pb::ItemInfo {
    let name = id_counter(tag);
    let last = u32::try_from(ctx.player.counter(name)).unwrap_or(0);
    let instance_id = ctx.player.next_instance(tag).max(last + 1);
    ctx.player
        .set_counter(name, instance_id.into(), &mut ctx.uow);
    let kind = match kind {
        Kind::Weapon(w) => Kind::Weapon(pb::WeaponInstance { instance_id, ..w }),
        Kind::Armor(a) => Kind::Armor(pb::ArmorInstance { instance_id, ..a }),
        Kind::Poster(p) => Kind::Poster(pb::PosterInstance { instance_id, ..p }),
        other => other,
    };
    pb::ItemInfo {
        item_id,
        item_tag: tag as i32,
        item: Some(kind),
        ..Default::default()
    }
}

/// The instance id of a weapon, armor piece or poster (0 for anything else).
fn instance_id(info: &pb::ItemInfo) -> u32 {
    match &info.item {
        Some(Kind::Weapon(w)) => w.instance_id,
        Some(Kind::Armor(a)) => a.instance_id,
        Some(Kind::Poster(p)) => p.instance_id,
        _ => 0,
    }
}

/// Put a rolled instance in the bag.
fn put_instance(ctx: &mut Ctx, info: pb::ItemInfo) -> pb::ItemInfo {
    let row = ctx.player.add_item(
        Item {
            row_id: ctx.shared.new_item_row(),
            item_id: info.item_id,
            tag: info.item_tag,
            instance_id: instance_id(&info),
            num: 1,
            info: info.clone(),
        },
        &mut ctx.uow,
    );
    ctx.bag.row(row);
    if info.item_tag == Tag::Poster as i32 {
        super::poster_book::got(ctx, info.item_id);
    }
    super::tools::gained(ctx, &info);
    info
}

/// A character the player does not have, as the game starts one: level 1 at the first level
/// cap, star 0, the config's three skills at level 1, the default outfit in all three outfit
/// presets (its pieces owned as bag items), the default weapon in equipment preset 0, badge
/// 5000 and umbrella 4050.
pub fn add_character(ctx: &mut Ctx, char_id: u32) -> Result<pb::Character, Refused> {
    let Some(cfg) = ctx.data().characters.get(&char_id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no character {char_id}"));
    };
    let mut outfit = pb::OutfitPreset {
        hat: cfg.hat.unwrap_or(0),
        hair: cfg.hair.unwrap_or(0),
        clothes: cfg.cloth.unwrap_or(0),
        outfit_hide_info: Some(Default::default()),
        ..Default::default()
    };
    for &o in &cfg.orns {
        let slot = match ctx.data().fashion.get(&o).map_or(3, |f| f.slot) {
            4 => &mut outfit.pend_top,
            5 => &mut outfit.pend_chest,
            6 => &mut outfit.pend_pelvis,
            7 => &mut outfit.pend_up_face,
            8 => &mut outfit.pend_down_face,
            9 => &mut outfit.pend_left_hand,
            10 => &mut outfit.pend_right_hand,
            11 => &mut outfit.pend_left_foot,
            12 => &mut outfit.pend_right_foot,
            _ => &mut outfit.ornament,
        };
        *slot = o;
    }
    let pieces: Vec<(u32, i64)> = [cfg.hat, cfg.hair, cfg.cloth]
        .into_iter()
        .flatten()
        .chain(cfg.orns.iter().copied())
        .filter(|&id| ctx.player.count(id) == 0)
        .map(|id| (id, 1))
        .collect();
    if !pieces.is_empty() {
        grant(ctx, &pieces)?;
    }
    let weapon = match cfg.default_weapon {
        // A character's own weapon, at level 1.
        Some(w) if ctx.data().items.tag(w).is_some() => {
            let info = roll_instance(ctx, w, 1, char_id)?;
            instance_id(&put_instance(ctx, info))
        }
        _ => 0,
    };
    let ch = pb::Character {
        character_id: char_id,
        level: 1,
        max_level: cfg.first_max_level,
        equipment_presets: (0..3)
            .map(|i| pb::EquipmentPreset {
                preset_index: i,
                weapon: if i == 0 { weapon } else { 0 },
                ..Default::default()
            })
            .collect(),
        outfit_presets: (0..3)
            .map(|i| pb::OutfitPreset {
                preset_index: i,
                ..outfit
            })
            .collect(),
        character_appearance: Some({
            let mut a = pb::CharacterAppearance {
                badge: ctx.data().new_player.badge.unwrap_or(0),
                umbrella_id: 4050,
                ..Default::default()
            };
            super::tools::equip_held(ctx.player, ctx.data(), &mut a);
            a
        }),
        character_skill_list: cfg
            .skills
            .iter()
            .map(|&skill_id| pb::CharacterSkill {
                skill_id,
                skill_level: 1,
            })
            .collect(),
        ..Default::default()
    };
    ctx.player.put_character(ch.clone(), &mut ctx.uow);
    log!(
        ctx.shared.log,
        "character-new",
        player = ctx.player.id(),
        character = char_id,
        weapon = weapon
    );
    Ok(ch)
}
