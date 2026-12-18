//! The abyss: seasons of ranked dungeons (gamedata::abyss), and the boss rush menu.
//!
//! The player's abyss is one AbyssInfo (record Abyss 0/0): per season, per bonus tier
//! (BONUS_100 dungeonInfo, BONUS_50 dungeonInfo_50, BONUS_0 dungeonInfo_0), per dungeon the
//! saved teams and the best clear time (ms). Claimed season rewards are records Abyss
//! 2/<the goal's condition id>.
//!
//!   AbyssInfoReq       -> the player's seasons and the dated season open now
//!   AbyssTeamUpdateReq{abyssTeam, dungeonId, teamIndex, bonus_type} -> the team saved for
//!                         that dungeon of its open season in that tier (index 1 only for
//!                         two-team dungeons; owned characters only); runs count for that tier
//!   AbyssTeamSwitchReq{bonus_type} -> in a two-team dungeon its second team takes over:
//!                         {team: its view, placed at the level's spawn point}
//!   DungeonFinishReq in an abyss dungeon -> its clear time kept if better (`record_clear`)
//!   AbyssQuestRewardReq{seasonId, conditionId} -> a season goal met is rewarded once:
//!                         clear N stages, all stages within a total time, a dungeon cleared
//!   BossRushInfoReq    -> no boss rush records
//! Not built: the rankings (all-server, friends), boss rush.

use std::collections::HashMap;

use super::{Ctx, HandlerResult, character, dungeon, inventory, refuse, rolls};
use crate::ensure;
use crate::gamedata::abyss::Season;
use crate::gamedata::quests::kind;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, AbyssRankType as Tier};
use crate::store::System;

const CLAIMED: i64 = 2;

type Dungeons = HashMap<u32, pb::AbyssDungeonInfo>;

fn load(ctx: &Ctx) -> pb::AbyssInfo {
    let mut info = ctx
        .player
        .record::<pb::AbyssInfo>(System::Abyss, 0, 0)
        .unwrap_or_default();
    info.player_id = ctx.player.id();
    info
}

fn save(ctx: &mut Ctx, info: &pb::AbyssInfo) {
    ctx.player
        .put_record(System::Abyss, 0, 0, info, &mut ctx.uow);
}

/// A tier's dungeons in a season record.
fn tier_mut(s: &mut pb::AbyssSeasonInfo, tier: Tier) -> &mut Dungeons {
    match tier {
        Tier::Bonus50 => &mut s.dungeon_info_50,
        Tier::Bonus0 => &mut s.dungeon_info_0,
        Tier::Bonus100 | Tier::Challenge => &mut s.dungeon_info,
    }
}

fn tiers(s: &pb::AbyssSeasonInfo) -> [&Dungeons; 3] {
    [&s.dungeon_info, &s.dungeon_info_50, &s.dungeon_info_0]
}

fn season_mut(info: &mut pb::AbyssInfo, id: u32) -> &mut pb::AbyssSeasonInfo {
    info.season_info
        .entry(id)
        .or_insert_with(|| pb::AbyssSeasonInfo {
            season_id: id,
            ..Default::default()
        })
}

/// The tier's record of a dungeon, made if missing.
fn dungeon_mut<'a>(
    info: &'a mut pb::AbyssInfo,
    season: &Season,
    tier: Tier,
    dungeon: u32,
) -> &'a mut pb::AbyssDungeonInfo {
    let challenge = season.stage(dungeon).is_some_and(|s| s.challenge);
    tier_mut(season_mut(info, season.id), tier)
        .entry(dungeon)
        .or_insert_with(|| pb::AbyssDungeonInfo {
            dungeon_id: dungeon,
            is_challenge: challenge,
            ..Default::default()
        })
}

fn tier_of(v: i32) -> Tier {
    Tier::try_from(v).unwrap_or(Tier::Bonus100)
}

pub fn info(ctx: &mut Ctx, _req: pb::AbyssInfoReq) -> HandlerResult {
    let in_progress_season_id = ctx.data().abyss.current(unix_now()).map_or(0, |s| s.id);
    ctx.reply(&pb::AbyssInfoRsp {
        status: Status::Ok as i32,
        abyss_info: Some(load(ctx)),
        in_progress_season_id,
    });
    Ok(())
}

pub fn update_team(ctx: &mut Ctx, req: pb::AbyssTeamUpdateReq) -> HandlerResult {
    let dungeon = req.dungeon_id;
    let Some(season) = ctx.data().abyss.season_of(dungeon, unix_now()).cloned() else {
        return refuse(
            Status::BadReq,
            format!("dungeon {dungeon} is in no open abyss season"),
        );
    };
    let slots = if season.stage(dungeon).is_some_and(|s| s.double_team) {
        2
    } else {
        1
    };
    let i = req.team_index as usize;
    ensure!(
        i < slots,
        Status::BadReq,
        "dungeon {dungeon} takes {slots} team(s), not index {i}"
    );
    let team = req.abyss_team.unwrap_or_default();
    let max = ctx.data().dungeons.get(&dungeon).map_or(3, |d| d.max_chars);
    character::check_team(ctx.player, [team.char1, team.char2, team.char3], max)?;
    let tier = tier_of(req.bonus_type);
    let mut info = load(ctx);
    let d = dungeon_mut(&mut info, &season, tier, dungeon);
    if d.abyss_teams.len() <= i {
        d.abyss_teams.resize(i + 1, pb::Team::default());
    }
    d.abyss_teams[i] = team;
    save(ctx, &info);
    ctx.session.abyss_tier = tier as i32;
    ctx.reply(&pb::AbyssTeamUpdateRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

pub fn switch_team(ctx: &mut Ctx, req: pb::AbyssTeamSwitchReq) -> HandlerResult {
    let dungeon = ctx.session.dungeon_id;
    let Some(season) = ctx.data().abyss.season_of(dungeon, unix_now()).cloned() else {
        return refuse(
            Status::BadReq,
            format!("not in an abyss dungeon ({dungeon})"),
        );
    };
    let tier = tier_of(req.bonus_type);
    let mut info = load(ctx);
    let second = dungeon_mut(&mut info, &season, tier, dungeon)
        .abyss_teams
        .get(1)
        .copied();
    let Some(t) = second else {
        return refuse(
            Status::BadReq,
            format!("dungeon {dungeon} has no second team saved"),
        );
    };
    let chars = [t.char1, t.char2, t.char3];
    let mut team = character::scene_team(ctx.player, ctx.data(), &chars, None, None);
    // The second team starts where the first did (same spawn point and formation).
    if let Some(level) = ctx.data().dungeons.get(&dungeon).map(|d| d.scene_id) {
        dungeon::place_team(ctx.data(), &mut team, level);
    }
    ctx.reply(&pb::AbyssTeamSwitchRsp {
        status: Status::Ok as i32,
        team: Some(team),
    });
    Ok(())
}

/// A finished run of an abyss dungeon: its time kept if it is the tier's best.
pub fn record_clear(ctx: &mut Ctx, dungeon: u32, run_ms: i64) {
    let run_ms = u32::try_from(run_ms).unwrap_or(u32::MAX);
    let Some(season) = ctx.data().abyss.season_of(dungeon, unix_now()).cloned() else {
        return;
    };
    let tier = tier_of(ctx.session.abyss_tier);
    let mut info = load(ctx);
    let d = dungeon_mut(&mut info, &season, tier, dungeon);
    if d.finish_time == 0 || run_ms < d.finish_time {
        d.finish_time = run_ms;
        save(ctx, &info);
    }
}

/// For each stage cleared (not the challenge), the best time over the tiers.
fn best_times(season: &Season, s: Option<&pb::AbyssSeasonInfo>) -> Vec<u32> {
    let Some(s) = s else { return vec![] };
    season
        .stages
        .iter()
        .filter(|st| !st.challenge)
        .filter_map(|st| {
            tiers(s)
                .into_iter()
                .filter_map(|m| m.get(&st.dungeon))
                .map(|d| d.finish_time)
                .filter(|t| *t > 0)
                .min()
        })
        .collect()
}

fn cleared(s: Option<&pb::AbyssSeasonInfo>, dungeon: u32) -> bool {
    s.is_some_and(|s| {
        tiers(s)
            .into_iter()
            .any(|m| m.get(&dungeon).is_some_and(|d| d.finish_time > 0))
    })
}

pub fn claim(ctx: &mut Ctx, req: pb::AbyssQuestRewardReq) -> HandlerResult {
    let (season_id, cond) = (req.season_id, req.condition_id);
    let abyss = &ctx.data().abyss;
    let Some(season) = abyss.seasons.get(&season_id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no abyss season {season_id}"));
    };
    let goal = season.goals.iter().find(|g| g.condition == cond).cloned();
    let (Some(goal), Some(c)) = (goal, abyss.conditions.get(&cond).cloned()) else {
        return refuse(
            Status::CfgNotFound,
            format!("season {season_id} has no goal {cond}"),
        );
    };
    ensure!(
        ctx.player
            .record::<()>(System::Abyss, CLAIMED, cond.into())
            .is_none(),
        Status::BadReq,
        "goal {cond} is claimed"
    );
    let info = load(ctx);
    let s = info.season_info.get(&season_id);
    let times = best_times(&season, s);
    let stages = season.stages.iter().filter(|st| !st.challenge).count();
    let met = match c.kind {
        kind::ABYSS_STAGE_CLEAR => times.len() as u32 >= c.count,
        kind::ABYSS_TIME => {
            times.len() == stages
                && c.params
                    .first()
                    .is_some_and(|max| times.iter().sum::<u32>() <= *max)
        }
        kind::DUNGEON_PASS => c.params.first().is_some_and(|d| cleared(s, *d)),
        other => {
            return refuse(
                Status::ModuleClose,
                format!("abyss goal kind {other} is not built"),
            );
        }
    };
    ensure!(met, Status::QuestNotFinish, "goal {cond} is not met");
    let gains = rolls::reward(ctx, goal.reward);
    let rewards = inventory::grant(ctx, &gains)?;
    ctx.player
        .put_record(System::Abyss, CLAIMED, cond.into(), &(), &mut ctx.uow);
    ctx.reply(&pb::AbyssQuestRewardRsp {
        status: Status::Ok as i32,
        rewards,
    });
    Ok(())
}

pub fn boss_rush(ctx: &mut Ctx, _req: pb::BossRushInfoReq) -> HandlerResult {
    ctx.reply(&pb::BossRushInfoRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}
