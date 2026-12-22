//! The achievement book and the player's levels: progress and rewards. (The Astral Atlas's
//! goals are game::atlas, the world level's game::world_level.)
//!
//!   GetAchieveGroupListReq      -> the groups whose own reward was claimed
//!   GetAchieveOneGroupReq       -> one group's goals with any progress (stopped at their target),
//!                                  when each was reached and which are claimed
//!   GetOneAchieveAwardReq{achieveId}  -> {rewards}: a reached goal's, once. Not reached
//!                                  Quest_Not_Finish, claimed AlreadyGotReward.
//!   GetAchieveGroupAwardReq{groupId}  -> {rewards}: once every goal of the group is reached
//!                                  (NotFinishAllTask), once (AlreadyGotReward).
//!   PlayerLevelRewardReq{level} -> {level, items}: a level's, once it is reached
//!                                  (PLAYER_LEVEL_LIMIT with the level), once (AlreadyGotReward)
//!   No such goal, group (or one the book does not show) or level: CFG_NOT_FOUND.
//!   TreasureIllustrationInfoReq -> treasure book goals and the claimed rewards per book part
//!   AchieveNotice{achieves}: the goals a request moved (the Atlas's too), once after its reply and
//!                                  bag notice, before its quests'.
//!
//! A goal's progress is what the player did (quests::step, or a deed in the goal's field:
//! atlas::in_field) or what they have (`held`): their level, a character's level breaks, a field's
//! share explored, collectibles, areas and spots found, side quests done. What they have counts
//! from before the book was kept too, taken in when a group is looked at (`caught_up`).
//!
//! Records of System::AchieveGroups: kind 0 a group's OneGroupAchieveInfo, 1 the groups and 2 the
//! levels claimed.
//!
//! Not built: goals counting world puzzles; the treasure book's rewards (they need treasure
//! digging).

use std::collections::BTreeMap;

use super::quests::{self, Event};
use super::{Ctx, HandlerResult, Refused, areas, atlas, explore, inventory, refuse, rolls};
use crate::ensure;
use crate::gamedata::quests::{Condition, kind};
use crate::log;
use crate::log::unix_now;
use crate::proto::pb::{EAchieveCondition as Kind, OneGroupAchieveInfo};
use crate::proto::{Status, pb};
use crate::store::System;

const GROUPS: i64 = 0;
const GROUPS_CLAIMED: i64 = 1;
const LEVELS_CLAIMED: i64 = 2;

const AREAS: u32 = Kind::CollectArea12 as u32;
const SCENIC: u32 = Kind::CollectScenic12 as u32;
const SIDE_QUESTS: u32 = Kind::SideQuest12 as u32;

fn ids(ctx: &Ctx, system: System, kind: i64) -> Vec<u32> {
    ctx.player
        .record_ids(system, kind)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

fn group(ctx: &Ctx, id: u32) -> OneGroupAchieveInfo {
    let kept = ctx.player.record(System::AchieveGroups, GROUPS, id.into());
    kept.unwrap_or(OneGroupAchieveInfo {
        group_id: id,
        ..Default::default()
    })
}

fn keep(ctx: &mut Ctx, info: &OneGroupAchieveInfo) {
    let id = info.group_id.into();
    ctx.player
        .put_record(System::AchieveGroups, GROUPS, id, info, &mut ctx.uow);
}

fn count_of(info: &OneGroupAchieveInfo, goal: u32) -> u64 {
    let kept = info.achieve_lst.iter().find(|a| a.achieve_id == goal);
    kept.map_or(0, |a| a.count)
}

fn reached(info: &OneGroupAchieveInfo, goal: &Condition) -> bool {
    count_of(info, goal.id) >= u64::from(goal.count)
}

/// Raises a goal to a count, stopped at its target; None if it stood there or further.
fn raise(info: &mut OneGroupAchieveInfo, goal: &Condition, count: u64) -> Option<pb::Achieve> {
    let count = count.min(goal.count.into());
    if count <= count_of(info, goal.id) {
        return None;
    }
    let now = pb::Achieve {
        achieve_id: goal.id,
        count,
    };
    match (info.achieve_lst.iter_mut()).find(|a| a.achieve_id == goal.id) {
        Some(kept) => *kept = now,
        None => info.achieve_lst.push(now),
    }
    if reached(info, goal) {
        info.finish_achieve_lst.push(pb::FinishAchieveInfo {
            achieve_id: goal.id,
            finish_time: unix_now(),
        });
    }
    Some(now)
}

/// The count of a goal on what the player has, if it is one.
fn held(ctx: &Ctx, c: &Condition) -> Option<u64> {
    let of = c.params.first().copied().unwrap_or(0);
    Some(match c.kind {
        kind::PLAYER_LV => ctx.player.row.level.into(),
        kind::BREAKS_OF => {
            let cap = ctx.player.character(of).map(|c| c.max_level);
            let breaks = ctx.data().characters.get(&of).map(|c| &c.breaks);
            let passed = |cap| breaks.map(|b| b.iter().filter(|b| b.to <= cap).count());
            cap.and_then(passed).unwrap_or(0) as u64
        }
        kind::SCENE_EXPLORE => explore::ratio(ctx.data(), ctx.player, of).into(),
        kind::GET_ITEM => ctx.player.collected_in(of).map(|_| 1)?,
        AREAS => areas::open_in(ctx, of) as u64,
        SCENIC => areas::spots_in(ctx, of) as u64,
        SIDE_QUESTS => quests::side_quests_in(ctx, of) as u64,
        kind => {
            let collection = atlas::collection_of(kind)?;
            let found = ctx.player.found_in(of);
            found.get(&collection).copied().unwrap_or(0) as u64
        }
    })
}

/// Whether a deed may change what a goal on what the player has counts.
fn touches(ev: Event, here: u32, c: &Condition) -> bool {
    let of = c.params.first().copied().unwrap_or(0);
    match ev {
        Event::LevelUp => c.kind == kind::PLAYER_LV,
        Event::LevelBreak => c.kind == kind::BREAKS_OF,
        Event::Explored(scene) => c.kind == kind::SCENE_EXPLORE && of == scene,
        Event::Collect { kind, .. } => of == here && atlas::collection_of(c.kind) == Some(kind),
        Event::AreaUnlock(scene) => c.kind == AREAS && of == scene,
        Event::Scenic => c.kind == SCENIC && of == here,
        Event::Finished {
            scene: Some(scene), ..
        } => c.kind == SIDE_QUESTS && of == scene,
        _ => false,
    }
}

/// The goals a request moved, where each stands now.
#[derive(Debug, Default)]
pub struct Moved(Vec<pb::Achieve>);

impl Moved {
    pub fn add(&mut self, achieves: Vec<pb::Achieve>) {
        for now in achieves {
            match self.0.iter_mut().find(|a| a.achieve_id == now.achieve_id) {
                Some(before) => *before = now,
                None => self.0.push(now),
            }
        }
    }
}

/// Tells the client the goals the request moved.
pub fn flush(ctx: &mut Ctx) {
    let achieves = std::mem::take(&mut ctx.goals.0);
    if !achieves.is_empty() {
        ctx.notify(&pb::AchieveNotice {
            status: Status::Ok as i32,
            achieves,
        });
    }
}

/// Counts a deed on the book's goals.
pub fn count(ctx: &mut Ctx, ev: Event) {
    let data = ctx.shared.data.clone();
    let (here, field) = (ctx.player.row.scene_id, atlas::in_field(ctx, ev));
    let mut groups: BTreeMap<u32, OneGroupAchieveInfo> = BTreeMap::new();
    let mut moved = vec![];
    for goal in data.achieve_book.goals.values() {
        let c = &goal.condition;
        let in_field = field.is_some_and(|(k, scene)| k == c.kind && c.params == [scene]);
        let more = u64::from(quests::step(c, ev).max(in_field.into()));
        let has = (touches(ev, here, c).then(|| held(ctx, c)).flatten()).unwrap_or(0);
        if more == 0 && has == 0 {
            continue;
        }
        let info = (groups.entry(goal.group)).or_insert_with(|| group(ctx, goal.group));
        // The count kept can be ahead of what the player has (an imported account's).
        let count = has.max(count_of(info, c.id) + more);
        moved.extend(raise(info, c, count));
    }
    if moved.is_empty() {
        return;
    }
    let changed = |id: &u32| {
        moved
            .iter()
            .any(|a| data.achieve_book.goals[&a.achieve_id].group == *id)
    };
    for (_, info) in groups.into_iter().filter(|(id, _)| changed(id)) {
        keep(ctx, &info);
    }
    ctx.goals.add(moved);
}

/// A group with what the player has counted in, kept if that moved a goal.
fn caught_up(ctx: &mut Ctx, id: u32) -> OneGroupAchieveInfo {
    let mut info = group(ctx, id);
    let data = ctx.shared.data.clone();
    let mut moved = false;
    for goal in data.achieve_book.of_group(id) {
        let c = &goal.condition;
        if !reached(&info, c)
            && let Some(count) = held(ctx, c)
        {
            moved |= raise(&mut info, c, count).is_some();
        }
    }
    if moved {
        keep(ctx, &info);
    }
    info
}

pub fn group_list(ctx: &mut Ctx, _req: pb::GetAchieveGroupListReq) -> HandlerResult {
    let rewarded_group_id_lst = ids(ctx, System::AchieveGroups, GROUPS_CLAIMED);
    ctx.reply(&pb::GetAchieveGroupListRsp {
        status: Status::Ok as i32,
        rewarded_group_id_lst,
    });
    Ok(())
}

pub fn one_group(ctx: &mut Ctx, req: pb::GetAchieveOneGroupReq) -> HandlerResult {
    let info = caught_up(ctx, req.group_id);
    let is_reward = claimed(ctx, GROUPS_CLAIMED, req.group_id);
    ctx.reply(&pb::GetAchieveOneGroupRsp {
        status: Status::Ok as i32,
        current_group_achieve_info: Some(info),
        is_reward,
    });
    Ok(())
}

fn claimed(ctx: &Ctx, kind: i64, id: u32) -> bool {
    (ctx.player
        .record::<()>(System::AchieveGroups, kind, id.into()))
    .is_some()
}

/// Gives a reward of the book.
fn give(ctx: &mut Ctx, what: &str, id: u32, reward: u32) -> Result<Vec<pb::ItemDetail>, Refused> {
    let gains = rolls::reward(ctx, reward);
    let items = inventory::grant(ctx, &gains)?;
    log!(
        ctx.shared.log,
        "achievement-reward",
        player = ctx.player.id(),
        of = format!("{what} {id}"),
        items = gains
    );
    Ok(items)
}

pub fn goal_reward(ctx: &mut Ctx, req: pb::GetOneAchieveAwardReq) -> HandlerResult {
    let id = req.achieve_id;
    let Some(goal) = ctx.data().achieve_book.goals.get(&id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no achievement {id}"));
    };
    let mut info = caught_up(ctx, goal.group);
    ensure!(
        !info.rewarded_achieve_id_lst.contains(&id),
        Status::AlreadyGotReward,
        "achievement {id} is claimed"
    );
    ensure!(
        reached(&info, &goal.condition),
        Status::QuestNotFinish,
        "achievement {id}: {} of {}",
        count_of(&info, id),
        goal.condition.count
    );
    let rewards = give(ctx, "goal", id, goal.reward)?;
    info.rewarded_achieve_id_lst.push(id);
    keep(ctx, &info);
    ctx.reply(&pb::GetOneAchieveAwardRsp {
        status: Status::Ok as i32,
        rewards,
    });
    Ok(())
}

pub fn group_reward(ctx: &mut Ctx, req: pb::GetAchieveGroupAwardReq) -> HandlerResult {
    let id = req.group_id;
    let data = ctx.shared.data.clone();
    let Some(&Some(reward)) = data.achieve_book.groups.get(&id) else {
        return refuse(Status::CfgNotFound, format!("no achievement group {id}"));
    };
    ensure!(
        !claimed(ctx, GROUPS_CLAIMED, id),
        Status::AlreadyGotReward,
        "achievement group {id} is claimed"
    );
    let info = caught_up(ctx, id);
    let mut goals = data.achieve_book.of_group(id);
    ensure!(
        goals.all(|g| reached(&info, &g.condition)),
        Status::NotFinishAllTask,
        "achievement group {id} has goals not reached"
    );
    let rewards = give(ctx, "group", id, reward)?;
    ctx.player.put_record(
        System::AchieveGroups,
        GROUPS_CLAIMED,
        id.into(),
        &(),
        &mut ctx.uow,
    );
    ctx.reply(&pb::GetAchieveGroupAwardRsp {
        status: Status::Ok as i32,
        rewards,
    });
    Ok(())
}

pub fn level_reward(ctx: &mut Ctx, req: pb::PlayerLevelRewardReq) -> HandlerResult {
    let level = req.level;
    if level > ctx.player.row.level {
        ctx.reply(&pb::PlayerLevelRewardRsp {
            status: Status::PlayerLevelLimit as i32,
            level,
            items: vec![],
        });
        return Ok(());
    }
    let Some(&reward) = ctx.data().achieve_book.levels.get(&level) else {
        return refuse(Status::CfgNotFound, format!("no player level {level}"));
    };
    ensure!(
        !claimed(ctx, LEVELS_CLAIMED, level),
        Status::AlreadyGotReward,
        "level {level}'s reward is claimed"
    );
    let items = give(ctx, "level", level, reward)?;
    ctx.player.put_record(
        System::AchieveGroups,
        LEVELS_CLAIMED,
        level.into(),
        &(),
        &mut ctx.uow,
    );
    ctx.reply(&pb::PlayerLevelRewardRsp {
        status: Status::Ok as i32,
        level,
        items,
    });
    Ok(())
}

pub fn treasure_book(ctx: &mut Ctx, _req: pb::TreasureIllustrationInfoReq) -> HandlerResult {
    let rsp = pb::TreasureIllustrationInfoRsp {
        status: Status::Ok as i32,
        achieves: ctx.player.records(System::TreasureBook, 0),
        utensil_reward: ids(ctx, System::TreasureBook, 1),
        book_reward: ids(ctx, System::TreasureBook, 2),
        treasure_reward: ids(ctx, System::TreasureBook, 3),
        shovel_reward: ids(ctx, System::TreasureBook, 4),
    };
    ctx.reply(&rsp);
    Ok(())
}
