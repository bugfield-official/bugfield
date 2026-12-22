//! The Astral Atlas (the client's AbilityBadge requests; tables in gamedata::atlas): per field a
//! page of boxes bought with that field's star keys, and goals that give the keys.
//!
//!   AbilityBadgeListReq -> every page (its bought boxes, whether its reward was claimed), every
//!     goal's progress, where each box condition stands (held items, player level), the goals
//!     whose key was claimed.
//!   AbilityBadgePageBoxActiveReq{page, boxId} -> {page, boxId, items: what the box gave}: the
//!     box's keys are paid, it is bought, its items granted (bag slots widen the exploration
//!     bag). Refused, in this order: an empty slot or no such box
//!     CFG_NOT_FOUND; a player without the Atlas (its UnlockItemID) ABILITY_BADGE_NOT_UNLOCK;
//!     bought already ABILITY_BADGE_BOX_ALREADY_ACTIVE; no bought neighbour or an unmet condition
//!     ABILITY_BADGE_ACTIVE_PRE_CONDITION_NOT_FINISH; too few keys ITEM_NOT_ENOUGH.
//!   AbilityBadgePageRewardReq{page} -> {page, items}: the page's reward once enough boxes are
//!     bought. A page with nothing bought ABILITY_BADGE_NOT_UNLOCK, too few boxes
//!     ABILITY_BADGE_PAGE_BOX_ACTIVE_LIMIT, claimed already ABILITY_BADGE_PAGE_REWARDED.
//!   AbilityBadgeAchieveRewardReq{achieveIds} -> {achieveIds, items}: one star key of its page
//!     per goal; none asked is a plain OK. Not finished ABILITY_BADGE_ACHIEVE_NOT_COMPLETE,
//!     claimed already ABILITY_BADGE_ACHIEVE_REWARDED, not an Atlas goal CFG_NOT_FOUND; one
//!     refused goal refuses them all, a goal asked twice counts once.
//!
//! Records (AbilityBadges): kind 0 a page's AbilityBadgePageInfo (id = page), kind 1 a goal's
//! progress (Achieve), kind 2 a claimed goal (id = goal).
//!
//! Goals count what is done in their field (Param: the scene; the player's scene, an area
//! unlock's own): each of a kind's tiers keeps its own count, stopped at its target (42 chests
//! opened show 20/20, 40/40, 42/70, 42/100). Collectibles goals (documents, archives,
//! tapes, books, crystals, photos, collectibles, teleport points) are what the field's
//! collection of that type holds (`found`), not counted. Counted (`count`, from the events
//! quests count): field chests opened, scenic spots discovered, area terminals, encounters,
//! event quests (side quests finished), aberrant fields (dungeons), monsters, gathering by
//! tool, challenge runs finished (repeats too).
//!
//! The client asks for the list only at login. Whatever moves after that (a goal counted, a
//! collectible found, a box condition met by a box bought) goes out as AchieveNotice{achieves},
//! which updates the client's conditions, the Atlas and its red dot (ConditionSystem registers
//! AchieveNotice; MoonStoneSystem.OnQuestUpdate re-checks the goals).
//!
//! Not built: world puzzles (RiddleStateUpdateReq is not answered); the client's
//! MoonStone_UnlockPage_ItemCount steps (0/8/16/24/32 bought boxes) are not checked; a widened
//! exploration bag shows in the client at the next login.

use std::collections::{HashMap, HashSet};

use super::quests::Event;
use super::{Ctx, HandlerResult, inventory, refuse};
use crate::ensure;
use crate::gamedata::quests::Condition;
use crate::gamedata::quests::kind::{ITEM_NUM, PLAYER_LV};
use crate::proto::pb::{EAchieveCondition as Goal, ECollectionType as Found, EGatherType as Tool};
use crate::proto::{Status, pb};
use crate::store::System;

const PAGES: i64 = 0;
const PROGRESS: i64 = 1;
const CLAIMED: i64 = 2;

fn page_info(ctx: &Ctx, page: u32) -> Option<pb::AbilityBadgePageInfo> {
    ctx.player.record(System::AbilityBadges, PAGES, page.into())
}

fn claimed(ctx: &Ctx, goal: u32) -> bool {
    ctx.player
        .record::<()>(System::AbilityBadges, CLAIMED, goal.into())
        .is_some()
}

/// At login, before main data: the items opening areas to investigate that the player's boxes hold
/// and did not give when they were bought.
pub fn owed(ctx: &mut Ctx) -> HandlerResult {
    let data = ctx.shared.data.clone();
    let opens = |item| (data.investigations.areas.values()).any(|a| a.needs == Some(item));
    let bought: Vec<pb::AbilityBadgePageInfo> = ctx.player.records(System::AbilityBadges, PAGES);
    let owed: Vec<(u32, i64)> = (bought.iter())
        .filter_map(|info| Some((info, data.atlas.pages.get(&info.page)?)))
        .flat_map(|(info, page)| info.active_box_ids.iter().filter_map(|b| page.boxes.get(b)))
        .flat_map(|b| b.items.iter().copied())
        .filter(|&(item, _)| opens(item) && ctx.player.count(item) == 0)
        .collect();
    inventory::grant(ctx, &owed).map(|_| ())
}

/// Collectibles goal kinds and the collection (ECollectionType) each counts.
const COLLECTIBLES: [(Goal, Found); 8] = [
    (Goal::CollectFile12, Found::CollectFile),
    (Goal::CollectData12, Found::CollectData),
    (Goal::CollectTape12, Found::CollectTape),
    (Goal::CollectBook12, Found::CollectBook),
    (Goal::CollectCrystal12, Found::CollectCrystal),
    (Goal::CollectPhoto12, Found::CollectPhoto),
    (Goal::CollectItem12, Found::CollectItem),
    (Goal::CollectPortal12, Found::CollectPortal),
];

/// The collection a collectibles goal kind counts, if it is one.
fn collection_of(kind: u32) -> Option<u32> {
    (COLLECTIBLES.iter())
        .find(|(goal, _)| *goal as u32 == kind)
        .map(|(_, found)| *found as u32)
}

/// The collectibles goal kind counting a collection, if any.
fn goal_of_collection(collection: u32) -> Option<Goal> {
    (COLLECTIBLES.iter())
        .find(|(_, found)| *found as u32 == collection)
        .map(|(goal, _)| *goal)
}

/// Tells the client where Atlas goals or box conditions stand now: it updates its conditions,
/// the Atlas and its red dot from this (ConditionSystem.OnUpdateAchievement ->
/// MoonStoneSystem.UpdateAchievementAchieved), and asks for the whole list only at login.
fn tell(ctx: &mut Ctx, achieves: Vec<pb::Achieve>) {
    if !achieves.is_empty() {
        ctx.notify(&pb::AchieveNotice {
            status: Status::Ok as i32,
            achieves,
        });
    }
}

/// Where each box condition stands, stopped at its target.
fn box_conditions(ctx: &Ctx) -> Vec<pb::Achieve> {
    let data = ctx.data();
    (data.atlas.box_conditions.iter())
        .filter_map(|id| data.atlas.conditions.get(id))
        .map(|c| pb::Achieve {
            achieve_id: c.id,
            count: standing(ctx, c).min(u64::from(c.count)),
        })
        .collect()
}

/// A collectibles goal's field and the collection type it counts, if it is one.
fn collectibles(c: &Condition) -> Option<(u32, u32)> {
    Some((*c.params.first()?, collection_of(c.kind)?))
}

/// A collectibles goal's progress: what the player holds in that field's collection of its type
/// (`held`: the field's counts, PlayerState::found_in), stopped at the target (64 crystals found
/// in Garden Day show 50/50, 64/100, 64/200), so finds from before the Atlas count too.
fn found(c: &Condition, kind: u32, held: &HashMap<u32, usize>) -> u64 {
    let n = held.get(&kind).copied().unwrap_or(0) as u64;
    n.min(u64::from(c.count))
}

/// A goal's progress: found collectibles, else its counted progress.
fn progress(ctx: &Ctx, c: &Condition) -> u64 {
    match collectibles(c) {
        Some((scene, kind)) => found(c, kind, &ctx.player.found_in(scene)),
        None => ctx
            .player
            .record::<pb::Achieve>(System::AbilityBadges, PROGRESS, c.id.into())
            .map_or(0, |a| a.count),
    }
}

/// Where a condition stands now: items held, the player's level, else its progress.
fn standing(ctx: &Ctx, c: &Condition) -> u64 {
    match (c.kind, c.params.first()) {
        (ITEM_NUM, Some(&item)) => ctx.player.count(item).max(0) as u64,
        (PLAYER_LV, _) => ctx.player.row.level.into(),
        _ => progress(ctx, c),
    }
}

fn met(ctx: &Ctx, c: &Condition) -> bool {
    standing(ctx, c) >= u64::from(c.count)
}

/// The goal kind an event counts for, if any (collectibles are not counted: `found`).
fn goal_kind(ev: Event) -> Option<Goal> {
    Some(match ev {
        Event::Chest(_) => Goal::OpenBox,
        Event::Gather { tool: t, .. } => match Tool::try_from(t as i32).ok()? {
            Tool::CollectionGloves => Goal::CollectionGloves12,
            Tool::InsectNet => Goal::InsectNet12,
            Tool::MiningHammer => Goal::MiningHammer12,
            Tool::LoggingAxe => Goal::LoggingAxe12,
            Tool::WaterBottle => Goal::WaterBottle12,
            _ => return None,
        },
        Event::AreaUnlock(_) => Goal::CollectArea12,
        Event::Encounter { .. } => Goal::BattleEncounter12,
        Event::Scenic => Goal::CollectScenic12,
        Event::SideQuest => Goal::SideQuest12,
        Event::Dungeon { .. } => Goal::Dungeon12,
        Event::Kill(_) => Goal::Monster12,
        Event::Challenge(_) => Goal::Challenge12,
        _ => return None,
    })
}

/// One more of what an event counts, on the goals of its field: each tier stops at its target.
/// The goals that moved are told to the client.
pub fn count(ctx: &mut Ctx, ev: Event) {
    let moved = match ev {
        Event::Collect(collection) => found_one(ctx, collection),
        _ => counted(ctx, ev),
    };
    tell(ctx, moved);
}

/// A collectible just found in the player's field: the goals of its collection there that it
/// moves (those not yet at their target), with what the field now holds.
fn found_one(ctx: &Ctx, collection: u32) -> Vec<pb::Achieve> {
    let Some(kind) = goal_of_collection(collection) else {
        return Vec::new();
    };
    let scene = ctx.player.row.scene_id;
    let held = ctx.player.found_in(scene);
    let n = held.get(&collection).copied().unwrap_or(0) as u64;
    let data = ctx.data();
    (data.atlas.goals(kind as u32, scene).iter())
        .filter_map(|g| data.atlas.conditions.get(g))
        .filter(|c| n <= u64::from(c.count))
        .map(|c| pb::Achieve {
            achieve_id: c.id,
            count: n,
        })
        .collect()
}

/// One more on the counted goals an event moves in its field; those that moved.
fn counted(ctx: &mut Ctx, ev: Event) -> Vec<pb::Achieve> {
    let mut moved = Vec::new();
    let Some(kind) = goal_kind(ev) else {
        return moved;
    };
    let scene = match ev {
        Event::AreaUnlock(scene) => scene,
        _ => ctx.player.row.scene_id,
    };
    let data = ctx.shared.data.clone();
    for &goal in data.atlas.goals(kind as u32, scene) {
        let Some(target) = data.atlas.conditions.get(&goal).map(|c| u64::from(c.count)) else {
            continue;
        };
        let mut progress = ctx
            .player
            .record::<pb::Achieve>(System::AbilityBadges, PROGRESS, goal.into())
            .unwrap_or(pb::Achieve {
                achieve_id: goal,
                count: 0,
            });
        if progress.count < target {
            progress.count += 1;
            ctx.player.put_record(
                System::AbilityBadges,
                PROGRESS,
                goal.into(),
                &progress,
                &mut ctx.uow,
            );
            moved.push(progress);
        }
    }
    moved
}

pub fn list(ctx: &mut Ctx, _req: pb::AbilityBadgeListReq) -> HandlerResult {
    let ability_badge_reward_achieve_ids = ctx
        .player
        .record_ids(System::AbilityBadges, CLAIMED)
        .into_iter()
        .map(|i| i as u32)
        .collect();
    // Counted goals as stored (collectibles goals counted before `found` are dropped), then the
    // collectibles goals with anything found.
    let data = ctx.shared.data.clone();
    let mut ability_badge_achieves: Vec<pb::Achieve> = ctx
        .player
        .records::<pb::Achieve>(System::AbilityBadges, PROGRESS)
        .into_iter()
        .filter(|a| {
            data.atlas
                .conditions
                .get(&a.achieve_id)
                .is_none_or(|c| collection_of(c.kind).is_none())
        })
        .collect();
    let mut goals: Vec<&Condition> = (data.atlas.pages.values())
        .flat_map(|p| &p.goals)
        .filter_map(|g| data.atlas.conditions.get(g))
        .collect();
    goals.sort_by_key(|c| c.id);
    // Each field's scene data decoded once, not once per goal.
    let mut fields: HashMap<u32, HashMap<u32, usize>> = HashMap::new();
    for c in goals {
        let Some((scene, kind)) = collectibles(c) else {
            continue;
        };
        let held = fields
            .entry(scene)
            .or_insert_with(|| ctx.player.found_in(scene));
        let count = found(c, kind, held);
        if count > 0 {
            ability_badge_achieves.push(pb::Achieve {
                achieve_id: c.id,
                count,
            });
        }
    }
    // Where the boxes' conditions stand: the client shows a box's condition met only from here
    // (50001000 x5, 50001001 x1).
    ability_badge_achieves.extend(box_conditions(ctx).into_iter().filter(|a| a.count > 0));
    ctx.reply(&pb::AbilityBadgeListRsp {
        status: Status::Ok as i32,
        ability_badge_pages: ctx.player.records(System::AbilityBadges, PAGES),
        ability_badge_achieves,
        ability_badge_reward_achieve_ids,
    });
    Ok(())
}

pub fn buy_box(ctx: &mut Ctx, req: pb::AbilityBadgePageBoxActiveReq) -> HandlerResult {
    let data = ctx.shared.data.clone();
    let (page_id, box_id) = (req.page, req.box_id);
    let page = data.atlas.pages.get(&page_id);
    let Some((page, b)) = page.and_then(|p| Some((p, p.boxes.get(&box_id)?))) else {
        return refuse(
            Status::CfgNotFound,
            format!("no box {box_id} on page {page_id}"),
        );
    };
    ensure!(
        ctx.player.count(page.opener) > 0,
        Status::AbilityBadgeNotUnlock,
        "the Atlas is not open (item {} not held)",
        page.opener
    );
    let mut info = page_info(ctx, page_id).unwrap_or(pb::AbilityBadgePageInfo {
        page: page_id,
        ..Default::default()
    });
    ensure!(
        !info.active_box_ids.contains(&box_id),
        Status::AbilityBadgeBoxAlreadyActive,
        "box {box_id} is bought"
    );
    let neighbour =
        b.neighbours.is_empty() || b.neighbours.iter().any(|n| info.active_box_ids.contains(n));
    let conditions = b
        .conditions
        .iter()
        .all(|c| data.atlas.conditions.get(c).is_some_and(|c| met(ctx, c)));
    ensure!(
        neighbour && conditions,
        Status::AbilityBadgeActivePreConditionNotFinish,
        "box {box_id}: neighbour bought {neighbour}, conditions {:?} met {conditions}",
        b.conditions
    );
    ensure!(
        ctx.player.count(page.key) >= b.cost,
        Status::ItemNotEnough,
        "box {box_id} costs {} of key {}",
        b.cost,
        page.key
    );
    let before = box_conditions(ctx);
    // Granted before paying: a grant refused leaves the keys.
    let items = inventory::grant(ctx, &b.items)?;
    inventory::spend(ctx, &[(page.key, b.cost)])?;
    if b.bag_slots > 0 {
        let now = ctx
            .player
            .row
            .temp_pack_max
            .unwrap_or(ctx.shared.settings.temp_pack_max);
        ctx.player
            .set_temp_pack_max(now + b.bag_slots, &mut ctx.uow);
    }
    info.active_box_ids.push(box_id);
    ctx.player.put_record(
        System::AbilityBadges,
        PAGES,
        page_id.into(),
        &info,
        &mut ctx.uow,
    );
    ctx.reply(&pb::AbilityBadgePageBoxActiveRsp {
        status: Status::Ok as i32,
        page: page_id,
        box_id,
        items,
    });
    // A box can give what another box's condition asks for (Double Jump).
    let changed = (box_conditions(ctx).into_iter())
        .filter(|a| !before.contains(a))
        .collect();
    tell(ctx, changed);
    super::quests::on(ctx, Event::AtlasBox);
    Ok(())
}

pub fn page_reward(ctx: &mut Ctx, req: pb::AbilityBadgePageRewardReq) -> HandlerResult {
    let data = ctx.shared.data.clone();
    let page_id = req.page;
    let Some(page) = data.atlas.pages.get(&page_id) else {
        return refuse(Status::CfgNotFound, format!("no page {page_id}"));
    };
    let Some(mut info) = page_info(ctx, page_id) else {
        return refuse(Status::AbilityBadgeNotUnlock, "nothing bought on the page");
    };
    ensure!(
        !info.is_reward,
        Status::AbilityBadgePageRewarded,
        "page {page_id}'s reward was claimed"
    );
    ensure!(
        info.active_box_ids.len() >= page.to_finish,
        Status::AbilityBadgePageBoxActiveLimit,
        "{} of {} boxes bought",
        info.active_box_ids.len(),
        page.to_finish
    );
    let items = inventory::grant(ctx, &page.reward)?;
    info.is_reward = true;
    ctx.player.put_record(
        System::AbilityBadges,
        PAGES,
        page_id.into(),
        &info,
        &mut ctx.uow,
    );
    ctx.reply(&pb::AbilityBadgePageRewardRsp {
        status: Status::Ok as i32,
        page: page_id,
        items,
    });
    Ok(())
}

pub fn goal_rewards(ctx: &mut Ctx, req: pb::AbilityBadgeAchieveRewardReq) -> HandlerResult {
    let data = ctx.shared.data.clone();
    let mut goals = req.achieve_ids;
    let mut seen = HashSet::new();
    goals.retain(|g| seen.insert(*g));
    let mut keys: Vec<(u32, i64)> = Vec::new();
    for &goal in &goals {
        let (Some(page), Some(c)) = (
            data.atlas.page_of_goal(goal),
            data.atlas.conditions.get(&goal),
        ) else {
            return refuse(Status::CfgNotFound, format!("{goal} is no Atlas goal"));
        };
        ensure!(
            !claimed(ctx, goal),
            Status::AbilityBadgeAchieveRewarded,
            "goal {goal}'s key was claimed"
        );
        ensure!(
            met(ctx, c),
            Status::AbilityBadgeAchieveNotComplete,
            "goal {goal} is not finished"
        );
        match keys.iter_mut().find(|k| k.0 == page.key) {
            Some(k) => k.1 += 1,
            None => keys.push((page.key, 1)),
        }
    }
    let items = inventory::grant(ctx, &keys)?;
    for &goal in &goals {
        ctx.player.put_record(
            System::AbilityBadges,
            CLAIMED,
            goal.into(),
            &(),
            &mut ctx.uow,
        );
    }
    ctx.reply(&pb::AbilityBadgeAchieveRewardRsp {
        status: Status::Ok as i32,
        achieve_ids: goals,
        items,
    });
    Ok(())
}
