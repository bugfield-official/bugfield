//! World levels: the goals that open each one (gamedata::world_levels), unlocking them and
//! choosing which one the player's world is at (PlayerMainDataRsp.worldLevel: the level of the
//! monsters, of new gear and of world-level reward pools).
//!
//! A goal's count (record WorldLevel GOALS, by condition) is the player's level up to the goal's
//! target (PlayerLv), 1 once its battle was cleared (DungeonPass: the dungeon finished at least
//! once), or what was counted before if that is higher. The counts are taken at login without
//! telling the client; a count that rises later goes out as AchieveNotice{achieves} after the
//! request that raised it.
//!
//! A level's breakthrough battle stands in its field as its quest's flag
//! (gamedata::world_levels). The quest starts once the player reaches the level's player level
//! (at login, or after the request that gave the level, with QuestNotice and then
//! FlagUnlockAddNotice). It finishes when the battle is cleared (game::quests), which closes the
//! flag.
//!
//!   WorldLevelAchieveListReq -> {achieves: the goals counted so far (count above 0),
//!     unlockWorldLevels: the levels unlocked (record WorldLevel UNLOCKED; level 0 is not
//!     listed because it is always open)}.
//!   UnlockWorldLevelReq{worldLevel} -> {worldLevel}: the level is unlocked; the player stays at
//!     the level they are at. Refused with WORLD_LEVEL_ALREADY_UNLOCK for level 0 or a level
//!     already unlocked, WORLD_LEVEL_UNLOCK_FAIL for a level the table does not hold,
//!     WORLD_LEVEL_LOCKED when the level below is not unlocked, and
//!     WORLD_LEVEL_ACHIEVE_NOT_FINISH when a goal is short of its target.
//!   ChangeWorldLevelReq{worldLevel} -> {worldLevel}: the player's world is now at that level
//!     (0 or an unlocked one). Refused with WORLD_LEVEL_NOW_IN for the level the player is
//!     already at, WORLD_SWITCH_FAIL for a level the table does not hold, and
//!     WORLD_LEVEL_LOCKED for one not unlocked.

use super::{Ctx, HandlerResult, quests};
use crate::ensure;
use crate::gamedata::quests::{Condition, kind};
use crate::log;
use crate::proto::{Status, pb};
use crate::store::System;

/// Kinds of WorldLevel records: a goal's count (pb::Achieve), by condition id.
const GOALS: i64 = 0;
/// An unlocked world level (no payload), by level.
const UNLOCKED: i64 = 1;

fn counted(ctx: &Ctx, goal: &Condition) -> u64 {
    ctx.player
        .record::<pb::Achieve>(System::WorldLevel, GOALS, goal.id.into())
        .map_or(0, |a| a.count)
}

/// Where the player stands on a goal now: what the player has, or what was counted before.
fn progress(ctx: &Ctx, goal: &Condition) -> u64 {
    let target = u64::from(goal.count);
    let has = match goal.kind {
        kind::PLAYER_LV => u64::from(ctx.player.row.level).min(target),
        kind::DUNGEON_PASS => goal.params.first().map_or(0, |&d| {
            u64::from(ctx.player.dungeon(d).finish_times > 0).min(target)
        }),
        _ => 0,
    };
    has.max(counted(ctx, goal))
}

fn unlocked(ctx: &Ctx, level: u32) -> bool {
    level == 0
        || ctx
            .player
            .record_ids(System::WorldLevel, UNLOCKED)
            .contains(&level.into())
}

/// Keeps and returns the goals' counts that rose since they were last counted.
fn count(ctx: &mut Ctx) -> Vec<pb::Achieve> {
    let goals: Vec<Condition> = ctx.data().world_levels.all_goals().cloned().collect();
    let mut changed = vec![];
    for goal in &goals {
        let now = progress(ctx, goal);
        if now > counted(ctx, goal) {
            let a = pb::Achieve {
                achieve_id: goal.id,
                count: now,
            };
            ctx.player
                .put_record(System::WorldLevel, GOALS, goal.id.into(), &a, &mut ctx.uow);
            changed.push(a);
        }
    }
    changed
}

/// Starts the quest of each breakthrough battle the player's level has reached, once. A battle
/// quest the player already has, in progress or finished, stays as it is.
fn offer_battles(ctx: &mut Ctx) {
    let level = ctx.player.row.level;
    let due: Vec<u32> = (ctx.data().world_levels.all())
        .filter(|l| l.player_level().is_some_and(|n| level >= n))
        .filter_map(|l| l.battle_quest)
        .filter(|&q| quests::quest(ctx.player, q).is_none())
        .collect();
    for q in due {
        quests::start(ctx, q);
        log!(
            ctx.shared.log,
            "world-level-battle",
            player = ctx.player.id(),
            quest = q
        );
    }
}

/// At login, before main data: starts the battles reached and keeps the counts as they stand,
/// without telling the client (it asks for the list).
pub fn owed(ctx: &mut Ctx) {
    offer_battles(ctx);
    count(ctx);
}

/// After a request: starts the battles that a newly gained level reached, and keeps the counts
/// that rose and tells the player about them.
pub fn settle(ctx: &mut Ctx) {
    offer_battles(ctx);
    let achieves = count(ctx);
    ctx.goals.add(achieves);
}

pub fn list(ctx: &mut Ctx, _req: pb::WorldLevelAchieveListReq) -> HandlerResult {
    let achieves = (ctx.data().world_levels.all_goals())
        .map(|g| pb::Achieve {
            achieve_id: g.id,
            count: progress(ctx, g),
        })
        .filter(|a| a.count > 0)
        .collect();
    let unlock_world_levels = (ctx
        .player
        .record_ids(System::WorldLevel, UNLOCKED)
        .into_iter())
    .filter_map(|l| u32::try_from(l).ok())
    .collect();
    ctx.reply(&pb::WorldLevelAchieveListRsp {
        status: Status::Ok as i32,
        achieves,
        unlock_world_levels,
    });
    Ok(())
}

pub fn unlock(ctx: &mut Ctx, req: pb::UnlockWorldLevelReq) -> HandlerResult {
    let level = req.world_level;
    ensure!(
        !unlocked(ctx, level),
        Status::WorldLevelAlreadyUnlock,
        "world level {level} is unlocked"
    );
    let Some(goals) = ctx.data().world_levels.goals(level).map(<[_]>::to_vec) else {
        return super::refuse(
            Status::WorldLevelUnlockFail,
            format!("no world level {level}"),
        );
    };
    ensure!(
        unlocked(ctx, level - 1),
        Status::WorldLevelLocked,
        "world level {} is not unlocked",
        level - 1
    );
    if let Some(g) = goals.iter().find(|g| progress(ctx, g) < u64::from(g.count)) {
        return super::refuse(
            Status::WorldLevelAchieveNotFinish,
            format!("world level {level}: goal {} not met", g.id),
        );
    }
    ctx.player.put_record(
        System::WorldLevel,
        UNLOCKED,
        level.into(),
        &(),
        &mut ctx.uow,
    );
    ctx.reply(&pb::UnlockWorldLevelRsp {
        status: Status::Ok as i32,
        world_level: level,
    });
    log!(
        ctx.shared.log,
        "world-level-unlock",
        player = ctx.player.id(),
        level = level
    );
    Ok(())
}

pub fn change(ctx: &mut Ctx, req: pb::ChangeWorldLevelReq) -> HandlerResult {
    let level = req.world_level;
    ensure!(
        level != ctx.player.profile.world_level,
        Status::WorldLevelNowIn,
        "already at world level {level}"
    );
    ensure!(
        level == 0 || ctx.data().world_levels.goals(level).is_some(),
        Status::WorldSwitchFail,
        "no world level {level}"
    );
    ensure!(
        unlocked(ctx, level),
        Status::WorldLevelLocked,
        "world level {level} is not unlocked"
    );
    ctx.player.profile.world_level = level;
    ctx.player.save_profile(&mut ctx.uow);
    ctx.reply(&pb::ChangeWorldLevelRsp {
        status: Status::Ok as i32,
        world_level: level,
    });
    log!(
        ctx.shared.log,
        "world-level-change",
        player = ctx.player.id(),
        level = level
    );
    Ok(())
}
