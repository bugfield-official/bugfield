//! Investigations (Explore*): the player sends their characters to an area for a while; one item
//! comes back, and sometimes a gap is found on the way (game::gaps).
//!
//!   ExploreInitReq{}               -> every area the player has investigated: what was found
//!                                     there (collectItemId; the client shows the rest as "?"),
//!                                     startTime while one runs
//!   ExploreReq{exploreId}          -> {explore: started now}. Only `at_once` run at a time:
//!                                     EXPLORE_NUM_LIMIT; this one already EXPLORE_IN_PROGRESS;
//!                                     without the area's item, or level: SCENE_NOT_UNLOCK,
//!                                     PLAYER_LEVEL_LIMIT.
//!   ExploreQuickFinishReq{exploreId} -> {explore: isQuickFinish}: done now, for Starstones by the
//!                                     whole minutes left (ITEM_NOT_ENOUGH)
//!   ExploreCancelReq{exploreId}    -> {exploreId, explore: not running}
//!   ExploreRewardReq{exploreId}    -> {exploreId, explore, rewardItem: one of the area's items,
//!                                     intervalId: the gap found, if one was}. Before its time
//!                                     EXPLORE_NOT_FINISH.
//!   ExploreCollectRewardReq{exploreId} -> {exploreId, explore: collectReward, rewardItem}: once an
//!                                     area, for everything found in it (EXPLORE_COLLECT_NOT_FINISH,
//!                                     then AlreadyGotReward)
//!   None running: EXPLORE_NOT_EXISTS. No such area ({} too), or an event's (isActivity; the last
//!   one ended in 2023): CFG_NOT_FOUND.
//!
//! All of it asks for the Interstice's unlock (PlayerUnlock Explore): FunctionUnlock.
//! Records of System::Explores, kind 0, by area.

use super::{Ctx, HandlerResult, Refused, gaps, inventory, refuse};
use crate::ensure;
use crate::gamedata::investigations::Area;
use crate::log;
use crate::log::unix_ms;
use crate::proto::Status;
use crate::proto::pb::{self, PlayerExploreInfo};
use crate::store::System;

const AREAS: i64 = 0;
const STARSTONES: u32 = 102;
const MINUTE_MS: i64 = 60_000;

/// Refused without the item that opens investigations and gaps.
pub(super) fn unlocked(ctx: &Ctx) -> HandlerResult {
    let item = (ctx.data().items).unlock_item(pb::EUnlockFunctionType::Explore);
    ensure!(
        item.is_some_and(|i| ctx.player.count(i) > 0),
        Status::FunctionUnlock,
        "the gaps' unlock ({item:?}) not held"
    );
    Ok(())
}

/// What getting rid of the time until `end` (ms) costs: the price of a minute for each whole one.
pub(super) fn price((item, count): (u32, i64), end: i64, now: i64) -> (u32, i64) {
    (item, (end - now).max(0) / MINUTE_MS * count)
}

fn area(ctx: &Ctx, id: u32, event: bool) -> Result<Area, Refused> {
    unlocked(ctx)?;
    match ctx.data().investigations.areas.get(&id) {
        Some(area) if !event => Ok(area.clone()),
        _ => refuse(Status::CfgNotFound, format!("no area {id} to investigate")),
    }
}

fn state(ctx: &Ctx, id: u32) -> PlayerExploreInfo {
    let kept = ctx.player.record(System::Explores, AREAS, id.into());
    kept.unwrap_or(PlayerExploreInfo {
        explore_id: id,
        ..Default::default()
    })
}

/// The investigation running in an area.
fn running(ctx: &Ctx, id: u32) -> Result<PlayerExploreInfo, Refused> {
    let state = state(ctx, id);
    if state.start_time == 0 {
        return refuse(
            Status::ExploreNotExists,
            format!("no investigation of area {id} runs"),
        );
    }
    Ok(state)
}

fn keep(ctx: &mut Ctx, state: &PlayerExploreInfo) {
    let id = state.explore_id.into();
    ctx.player
        .put_record(System::Explores, AREAS, id, state, &mut ctx.uow);
}

fn end(area: &Area, state: &PlayerExploreInfo) -> i64 {
    state.start_time + area.seconds * 1000
}

fn over(area: &Area, state: &PlayerExploreInfo, now: i64) -> bool {
    state.is_quick_finish || end(area, state) <= now
}

pub fn list(ctx: &mut Ctx, _req: pb::ExploreInitReq) -> HandlerResult {
    let explore = ctx.player.records(System::Explores, AREAS);
    ctx.reply(&pb::ExploreInitRsp {
        status: Status::Ok as i32,
        explore,
        activity_explore: vec![],
    });
    Ok(())
}

pub fn start(ctx: &mut Ctx, req: pb::ExploreReq) -> HandlerResult {
    let id = req.explore_id;
    let area = area(ctx, id, req.is_activity)?;
    ensure!(
        area.needs.is_none_or(|item| ctx.player.count(item) > 0),
        Status::SceneNotUnlock,
        "area {id} of scene {} is not open",
        area.scene
    );
    ensure!(
        ctx.player.row.level >= area.level,
        Status::PlayerLevelLimit,
        "area {id} needs level {}",
        area.level
    );
    let mut state = state(ctx, id);
    ensure!(
        state.start_time == 0,
        Status::ExploreInProgress,
        "area {id} is being investigated"
    );
    let all: Vec<PlayerExploreInfo> = ctx.player.records(System::Explores, AREAS);
    let run = all.iter().filter(|s| s.start_time != 0).count();
    ensure!(
        run < ctx.data().investigations.at_once,
        Status::ExploreNumLimit,
        "{run} investigations run"
    );
    state.start_time = unix_ms();
    keep(ctx, &state);
    ctx.reply(&pb::ExploreRsp {
        status: Status::Ok as i32,
        explore: Some(state),
        ..Default::default()
    });
    Ok(())
}

pub fn hurry(ctx: &mut Ctx, req: pb::ExploreQuickFinishReq) -> HandlerResult {
    let id = req.explore_id;
    let area = area(ctx, id, req.is_activity)?;
    let mut state = running(ctx, id)?;
    let now = unix_ms();
    ensure!(
        !over(&area, &state, now),
        Status::BadReq,
        "the investigation of area {id} is over"
    );
    let (item, count) = price(area.hurry, end(&area, &state), now);
    if count > 0 {
        inventory::spend(ctx, &[(item, count)])?;
    }
    state.is_quick_finish = true;
    keep(ctx, &state);
    ctx.reply(&pb::ExploreQuickFinishRsp {
        status: Status::Ok as i32,
        explore: Some(state),
        ..Default::default()
    });
    Ok(())
}

pub fn cancel(ctx: &mut Ctx, req: pb::ExploreCancelReq) -> HandlerResult {
    let id = req.explore_id;
    area(ctx, id, req.is_activity)?;
    let mut state = running(ctx, id)?;
    (state.start_time, state.is_quick_finish) = (0, false);
    keep(ctx, &state);
    ctx.reply(&pb::ExploreCancelRsp {
        status: Status::Ok as i32,
        explore_id: id,
        explore: Some(state),
        ..Default::default()
    });
    Ok(())
}

pub fn collect(ctx: &mut Ctx, req: pb::ExploreRewardReq) -> HandlerResult {
    let id = req.explore_id;
    let area = area(ctx, id, req.is_activity)?;
    let mut state = running(ctx, id)?;
    let now = unix_ms();
    ensure!(
        over(&area, &state, now),
        Status::ExploreNotFinish,
        "area {id} is still being investigated"
    );
    let found = area.items[rand::random_range(0..area.items.len())];
    let reward_item = inventory::grant(ctx, &[found])?;
    (state.start_time, state.is_quick_finish) = (0, false);
    if !state.collect_item_id.contains(&found.0) {
        state.collect_item_id.push(found.0);
    }
    keep(ctx, &state);
    let gap = gaps::look(ctx, area.gap, now);
    log!(
        ctx.shared.log,
        "investigated",
        player = ctx.player.id(),
        area = id,
        found = found,
        gap = gap
    );
    ctx.reply(&pb::ExploreRewardRsp {
        status: Status::Ok as i32,
        explore_id: id,
        explore: Some(state),
        reward_item,
        interval_id: gap.unwrap_or(0),
        ..Default::default()
    });
    Ok(())
}

pub fn perfect(ctx: &mut Ctx, req: pb::ExploreCollectRewardReq) -> HandlerResult {
    let id = req.explore_id;
    let area = area(ctx, id, req.is_activity)?;
    let mut state = state(ctx, id);
    let all = |(item, _): &(u32, i64)| state.collect_item_id.contains(item);
    ensure!(
        area.items.iter().all(all),
        Status::ExploreCollectNotFinish,
        "{} of {} items found in area {id}",
        state.collect_item_id.len(),
        area.items.len()
    );
    ensure!(
        !state.collect_reward,
        Status::AlreadyGotReward,
        "the reward for all of area {id} is claimed"
    );
    let perfect = ctx.shared.settings.gaps.perfect;
    let count = perfect[area.difficulty.min(perfect.len() - 1)];
    let reward_item = inventory::grant(ctx, &[(STARSTONES, count)])?;
    state.collect_reward = true;
    keep(ctx, &state);
    ctx.reply(&pb::ExploreCollectRewardRsp {
        status: Status::Ok as i32,
        explore_id: id,
        explore: Some(state),
        reward_item,
        ..Default::default()
    });
    Ok(())
}
