//! Aberrant Field objectives (gamedata::dungeons::Objective) and the reward for completing them.
//!
//! Counted in the field the player is in (record DungeonObjectives, each count stopped at its
//! objective's target):
//!   - a monster the first time its spawn dies (MonsterDeadReq.monsterIndex, kept in
//!     DungeonData.monsters, so a monster counts once however often the field is entered; the
//!     boss and the guards of sealed chests share UNNUMBERED, and each of them counts): the
//!     objectives on its tag (the boss) and on its id;
//!   - a chest in the open or a sealed one opened (game::dungeon);
//!   - a Yellow Star collected (CollectCoinReq).
//!
//! Each change goes out as AchieveNotice{achieves}, which moves the client's objective list in
//! the field. Every objective at its target sets DungeonData.allTaskFinished.
//!
//!   DungeonViewRsp.taskDataLst: the objectives counted so far (count above 0).
//!   DungeonTaskFinishRewardReq{dungeonId} -> {rewards}: the field's RewardID, once every
//!     objective is complete (the card's "Claim Reward"); DungeonData.taskFinishReward Reward.
//!     Refused: not every objective complete NOT_FINISH_ALL_TASK, claimed before
//!     ALREADY_GOT_REWARD, a dungeon without objectives or a reward CFG_NOT_FOUND.

use super::{Ctx, HandlerResult, inventory, refuse, rolls};
use crate::ensure;
use crate::gamedata::dungeons::{Dungeon, Goal};
use crate::log;
use crate::proto::pb::RewardStatus;
use crate::proto::{Status, pb};
use crate::store::System;

/// Where the player stands on one objective of a field.
fn count_of(ctx: &Ctx, dungeon: u32, objective: u32) -> u64 {
    ctx.player
        .record::<pb::Achieve>(System::DungeonObjectives, dungeon.into(), objective.into())
        .map_or(0, |a| a.count)
}

fn complete(ctx: &Ctx, d: &Dungeon) -> bool {
    objectives_done(ctx, d) == d.objectives.len()
}

/// How many of a field's objectives are at their target.
pub fn objectives_done(ctx: &Ctx, d: &Dungeon) -> usize {
    (d.objectives.iter())
        .filter(|o| count_of(ctx, d.id, o.id) >= u64::from(o.target))
        .count()
}

/// The objectives of a field counted so far, in the table's order (DungeonViewRsp.taskDataLst).
pub fn progress(ctx: &Ctx, d: &Dungeon) -> Vec<pb::Achieve> {
    (d.objectives.iter())
        .map(|o| pb::Achieve {
            achieve_id: o.id,
            count: count_of(ctx, d.id, o.id),
        })
        .filter(|a| a.count > 0)
        .collect()
}

/// One more for each objective of the field that `counts` this goal and is short of its target.
/// The changes go to the client, and the field is marked complete once all are.
fn count(ctx: &mut Ctx, d: &Dungeon, counts: impl Fn(Goal) -> bool) {
    let mut changed = vec![];
    for o in d.objectives.iter().filter(|o| counts(o.goal)) {
        let n = count_of(ctx, d.id, o.id);
        if n >= u64::from(o.target) {
            continue;
        }
        let a = pb::Achieve {
            achieve_id: o.id,
            count: n + 1,
        };
        ctx.player.put_record(
            System::DungeonObjectives,
            d.id.into(),
            o.id.into(),
            &a,
            &mut ctx.uow,
        );
        changed.push(a);
    }
    if changed.is_empty() {
        return;
    }
    log!(
        ctx.shared.log,
        "dungeon-objectives",
        player = ctx.player.id(),
        dungeon = d.id,
        counted = changed
            .iter()
            .map(|a| (a.achieve_id, a.count))
            .collect::<Vec<_>>()
    );
    ctx.notify(&pb::AchieveNotice {
        status: Status::Ok as i32,
        achieves: changed,
    });
    let mut data = ctx.player.dungeon(d.id);
    if !data.all_task_finished && complete(ctx, d) {
        data.all_task_finished = true;
        ctx.player.put_dungeon(data, &mut ctx.uow);
    }
}

/// The monsterIndex of every monster the level gives no number of its own: the boss, the guards
/// of sealed chests and other passers-by. The numbered ones start at 1.
const UNNUMBERED: u32 = 0;

/// A monster of this field died: counted the first time its spawn (`index`) dies, one without a
/// number every time.
pub fn killed(ctx: &mut Ctx, d: &Dungeon, monster_id: u32, index: u32) {
    if d.objectives.is_empty() {
        return;
    }
    let mut data = ctx.player.dungeon(d.id);
    let died_before = data.monsters.contains(&index);
    if died_before && index != UNNUMBERED {
        return;
    }
    if !died_before {
        data.monsters.push(index);
        ctx.player.put_dungeon(data, &mut ctx.uow);
    }
    let tag = ctx.data().monsters.tag(monster_id);
    count(ctx, d, |goal| match goal {
        Goal::KillTagged(t) => tag == Some(t),
        Goal::Kill(m) => m == monster_id,
        _ => false,
    });
}

/// A chest in the open or a sealed one of this field opened.
pub fn chest_opened(ctx: &mut Ctx, d: &Dungeon) {
    count(ctx, d, |goal| goal == Goal::OpenChests);
}

/// A Yellow Star of this field collected.
pub fn star_collected(ctx: &mut Ctx, d: &Dungeon) {
    count(ctx, d, |goal| goal == Goal::Stars);
}

/// DungeonTaskFinishRewardReq: the field's RewardID for completing every objective, once.
pub fn claim(ctx: &mut Ctx, req: pb::DungeonTaskFinishRewardReq) -> HandlerResult {
    let id = req.dungeon_id;
    let Some(d) = ctx.data().dungeons.get(&id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no dungeon {id}"));
    };
    let Some(reward) = d.reward_id.filter(|_| !d.objectives.is_empty()) else {
        return refuse(
            Status::CfgNotFound,
            format!("dungeon {id} has no objectives reward"),
        );
    };
    let mut data = ctx.player.dungeon(id);
    ensure!(
        data.task_finish_reward != RewardStatus::Reward as i32,
        Status::AlreadyGotReward,
        "the objectives reward of {id} was claimed"
    );
    ensure!(
        complete(ctx, &d),
        Status::NotFinishAllTask,
        "objectives of {id} still open"
    );
    let gains = rolls::reward(ctx, reward);
    let rewards = inventory::grant(ctx, &gains)?;
    data.task_finish_reward = RewardStatus::Reward as i32;
    ctx.player.put_dungeon(data, &mut ctx.uow);
    ctx.reply(&pb::DungeonTaskFinishRewardRsp {
        status: Status::Ok as i32,
        rewards,
    });
    log!(
        ctx.shared.log,
        "dungeon-objectives-reward",
        player = ctx.player.id(),
        dungeon = id,
        reward = reward
    );
    Ok(())
}
