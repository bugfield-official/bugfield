//! The abyss: seasons of ranked dungeons (gamedata::abyss, game::abyss_ranks), and the boss rush
//! menu.
//!
//! The player's abyss is one AbyssInfo (record Abyss 0/0): per season, per bonus tier
//! (BONUS_100 dungeonInfo, BONUS_50 dungeonInfo_50, BONUS_0 dungeonInfo_0), per dungeon the
//! saved teams and the best clear time (ms). Claimed goals are records Abyss 2/<condition id> for
//! the permanent season, and 3/<season id, condition id> for a dated one: the dated seasons share
//! most of their goals, and each starts with none claimed.
//!
//! The client shows the goals from the login data's quests without an id, one for each goal of the
//! seasons open now: in progress, completed (to claim) or finished (claimed). A clear that moves
//! some is followed by a QuestNotice of those.
//!
//!   AbyssInfoReq       -> the player's seasons and the dated season open now
//!   AbyssTeamUpdateReq{abyssTeam, dungeonId, teamIndex, bonus_type} -> the team saved for
//!                         that dungeon of its open season in that tier (index 1 only for
//!                         two-team dungeons; owned characters only); Hard and Extreme open
//!                         with the stage cleared on Normal, else DUNGEON_UNLOCK
//!   AbyssTeamSwitchReq{bonus_type} -> in a two-team dungeon its second team takes over:
//!                         {team: its view, placed at the level's spawn point}
//!   DungeonEnterReq of an abyss dungeon: DUNGEON_UNLOCK unless its season is open, the stage
//!                         before it is cleared and, for a dated season, the permanent one's last
//!   DungeonOperateReq{bonusType} -> the tier the run counts for
//!   DungeonFinishReq in an abyss dungeon -> its clear time kept if better, in a tier open to
//!                         the player (`record_clear`); a player whose title changes by it gets
//!                         AbyssServerRankNotice{rank} (0: none), and those who see them
//!                         UPDATE_ABYSS_RANK
//!   AbyssQuestRewardReq{seasonId, conditionId} -> a season goal met is rewarded once:
//!                         clear N stages, all stages within a total time, a dungeon cleared,
//!                         N stars (a stage's best time against its star timers)
//!   AbyssAllServerRankReq{bonus_type} -> the ranking of that tier, whichever season is asked
//!   AbyssFriendRankReq{seasonId} -> the player and the friends who cleared a stage in it, with
//!                         their times
//!   AbyssServerRankNotice at login -> the player's title
//!   BossRushInfoReq    -> no boss rush records
//! Not built: boss rush.

use std::collections::{BTreeMap, HashMap};

use super::{
    Ctx, Game, HandlerResult, PlayerState, character, dungeon, friend, inventory, others, profile,
    quests, refuse, rolls, scene,
};
use crate::ensure;
use crate::gamedata::abyss::Season;
use crate::gamedata::dungeons::Dungeon;
use crate::gamedata::quests::{Condition, kind};
use crate::log::unix_now;
use crate::proto::pb::{self, AbyssRankType as Tier, QuestStatus, SceneActionType};
use crate::proto::{Message, Status};
use crate::store::System;

const CLAIMED: i64 = 2;
const CLAIMED_DATED: i64 = 3;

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

/// Whether a tier of a stage is open: Hard and Extreme once it was cleared on Normal. The
/// challenge has no tiers.
fn tier_open(info: &pb::AbyssInfo, season: &Season, tier: Tier, dungeon: u32) -> bool {
    let challenge = season.stage(dungeon).is_some_and(|s| s.challenge);
    let on_normal = || {
        let s = info.season_info.get(&season.id);
        s.and_then(|s| s.dungeon_info.get(&dungeon))
            .is_some_and(|d| d.finish_time > 0)
    };
    challenge || !matches!(tier, Tier::Bonus50 | Tier::Bonus0) || on_normal()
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

/// Whether an abyss dungeon may be entered; any other dungeon may, as far as the abyss goes.
pub fn check_open(ctx: &Ctx, dungeon: &Dungeon) -> HandlerResult {
    let (abyss, id) = (&ctx.data().abyss, dungeon.id);
    if !abyss.seasons.values().any(|s| s.stage(id).is_some()) {
        return Ok(());
    }
    let Some(season) = abyss.season_of(id, unix_now()) else {
        return refuse(
            Status::DungeonUnlock,
            format!("the abyss season of stage {id} is not open"),
        );
    };
    let info = load(ctx);
    for before in season.unlock.into_iter().chain(dungeon.previous) {
        ensure!(
            info.season_info.values().any(|s| cleared(Some(s), before)),
            Status::DungeonUnlock,
            "stage {id} opens once stage {before} is cleared"
        );
    }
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
    let chosen = [team.char1, team.char2, team.char3];
    character::check_team(ctx.player, chosen, max, Status::DungeonTeamError)?;
    let tier = tier_of(req.bonus_type);
    let mut info = load(ctx);
    ensure!(
        tier_open(&info, &season, tier, dungeon),
        Status::DungeonUnlock,
        "stage {dungeon} is not cleared on Normal"
    );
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
    if !tier_open(&info, &season, tier, dungeon) {
        return;
    }
    let d = dungeon_mut(&mut info, &season, tier, dungeon);
    if d.finish_time == 0 || run_ms < d.finish_time {
        let before = goals(ctx);
        d.finish_time = run_ms;
        save(ctx, &info);
        let moved = (goals(ctx).into_iter())
            .filter(|q| !before.contains(q))
            .collect();
        quests::tell(ctx, moved);
        rank(ctx, &season, &info);
    }
}

/// The player's new times in the rankings, and the titles that change by them.
fn rank(ctx: &mut Ctx, season: &Season, info: &pb::AbyssInfo) {
    let me = ctx.player.id();
    if let Some(times) = info.season_info.get(&season.id) {
        ctx.world.abyss.enter(season, me, times);
    }
    if ctx.data().abyss.ranked(unix_now()).map(|s| s.id) != Some(season.id) {
        return;
    }
    for (player, rank) in ctx.world.abyss.retitle(season.id) {
        if player == me {
            show_title(ctx, rank);
        } else {
            ctx.defer(async {}, move |game: &mut Game, ()| {
                others::in_session(game, player, "abyss title", |ctx| show_title(ctx, rank));
            });
        }
    }
}

/// Tells the player, and those who see them, of a new title.
fn show_title(ctx: &mut Ctx, rank: u32) {
    ctx.notify(&pb::AbyssServerRankNotice {
        status: Status::Ok as i32,
        rank,
    });
    show_title_to_others(ctx);
}

/// Tells those who see the player of the title they are shown now.
pub fn show_title_to_others(ctx: &mut Ctx) {
    let changed = pb::ScenePlayer {
        abyss_rank: shown_title(ctx),
        ..Default::default()
    };
    scene::announce_change(ctx, SceneActionType::UpdateAbyssRank, changed);
}

/// The title on the player's scene card: none while they hide it.
pub fn shown_title(ctx: &Ctx) -> u32 {
    if profile::hides(ctx, pb::HideType::AbyssRankType) {
        return 0;
    }
    title(ctx)
}

/// The player's title: their rank among the best of Extreme, 0 for none.
pub fn title(ctx: &Ctx) -> u32 {
    (ctx.data().abyss.ranked(unix_now())).map_or(0, |season| {
        ctx.world.abyss.title(season.id, ctx.player.id())
    })
}

pub fn server_rank(ctx: &mut Ctx, req: pb::AbyssAllServerRankReq) -> HandlerResult {
    let Ok(tier) = Tier::try_from(req.bonus_type) else {
        return refuse(
            Status::BadReq,
            format!("no abyss ranking {}", req.bonus_type),
        );
    };
    let top = (ctx.data().abyss.ranked(unix_now()))
        .map_or(vec![], |season| ctx.world.abyss.top(season.id, tier));
    let ids = top.iter().map(|(player, _)| *player).collect();
    friend::cards(ctx, ids, move |ctx, cards| {
        let rank_list = (top.into_iter().zip(cards))
            .filter_map(|((_, total_time), card)| {
                Some(pb::AbyssAllServerRankInfo {
                    total_time,
                    player_info: Some(card?),
                    ..Default::default()
                })
            })
            .collect();
        ctx.reply(&pb::AbyssAllServerRankRsp {
            status: Status::Ok as i32,
            rank_list,
        });
    });
    Ok(())
}

/// A player's season for their friends: with a stage cleared, else None.
fn shared_season(info: Option<pb::AbyssInfo>, season: u32) -> Option<pb::AbyssSeasonInfo> {
    info?.season_info.remove(&season).filter(|s| {
        (tiers(s).into_iter())
            .flat_map(HashMap::values)
            .any(|d| d.finish_time > 0)
    })
}

pub fn friend_rank(ctx: &mut Ctx, req: pb::AbyssFriendRankReq) -> HandlerResult {
    let season = req.season_id;
    let of = |p: &PlayerState| p.record::<pb::AbyssInfo>(System::Abyss, 0, 0);
    let friends = (ctx.player).record_ids(System::Friends, pb::FriendListType::Friend as i64);
    // Online friends' times from memory, the others' from the database.
    let mut times: BTreeMap<u32, pb::AbyssSeasonInfo> = shared_season(of(ctx.player), season)
        .map(|s| (ctx.player.id(), s))
        .into_iter()
        .collect();
    let mut offline = vec![];
    for id in friends.into_iter().map(|id| id as u32) {
        match ctx.others.get(&id) {
            Some(p) => times.extend(shared_season(of(p), season).map(|s| (id, s))),
            None => offline.push(id),
        }
    }
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move {
            store
                .call(move |db| {
                    (offline.into_iter())
                        .map(|id| db.record(id, System::Abyss, 0, 0).map(|r| (id, r)))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .await
        },
        move |game: &mut Game, stored| {
            for (id, record) in stored.unwrap_or_default() {
                let info = record.and_then(|b| pb::AbyssInfo::decode(b.as_slice()).ok());
                times.extend(shared_season(info, season).map(|s| (id, s)));
            }
            game.with_ctx(sid, pkt, move |ctx| {
                let ids = times.keys().copied().collect();
                friend::cards(ctx, ids, move |ctx, cards| {
                    let rank_list = (times.into_values().zip(cards))
                        .filter_map(|(season, card)| {
                            Some(pb::AbyssFriendRankInfo {
                                player_info: Some(card?),
                                abyss_info: Some(season),
                            })
                        })
                        .collect();
                    ctx.reply(&pb::AbyssFriendRankRsp {
                        status: Status::Ok as i32,
                        rank_list,
                    });
                });
            });
        },
    );
    Ok(())
}

/// Each stage cleared (not the challenge), with its best time over the tiers.
fn best_times(season: &Season, s: Option<&pb::AbyssSeasonInfo>) -> Vec<(u32, u32)> {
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
                .map(|t| (st.dungeon, t))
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

/// How far a goal is, at most its count; None for a kind that is not built.
fn progress(ctx: &Ctx, season: &Season, info: &pb::AbyssInfo, goal: &Condition) -> Option<u32> {
    let s = info.season_info.get(&season.id);
    let times = best_times(season, s);
    let done = |met: bool| if met { goal.count } else { 0 };
    let param = goal.params.first().copied();
    let reached = match goal.kind {
        kind::ABYSS_STAGE_CLEAR => times.len() as u32,
        kind::ABYSS_TIME => {
            let stages = season.stages.iter().filter(|st| !st.challenge).count();
            let total = times.iter().map(|(_, ms)| ms).sum::<u32>();
            done(times.len() == stages && param.is_some_and(|max| total <= max))
        }
        kind::ABYSS_STAR => {
            let dungeons = &ctx.data().dungeons;
            let stars = |(dungeon, ms): &(u32, u32)| {
                (dungeons.get(dungeon)).map_or(0, |d| dungeon::stars(&d.star_timers, (*ms).into()))
            };
            times.iter().map(stars).sum()
        }
        kind::DUNGEON_PASS => done(param.is_some_and(|d| cleared(s, d))),
        _ => return None,
    };
    Some(reached.min(goal.count))
}

/// The record of a claimed goal.
fn claim_record(season: &Season, goal: u32) -> (i64, i64) {
    match season.start {
        None => (CLAIMED, goal.into()),
        Some(_) => (CLAIMED_DATED, i64::from(season.id) << 32 | i64::from(goal)),
    }
}

/// Whether a goal's reward was claimed: here, or for the permanent season before an import.
fn claimed(p: &PlayerState, season: &Season, goal: u32) -> bool {
    let (kind, id) = claim_record(season, goal);
    p.record::<()>(System::Abyss, kind, id).is_some()
        || (season.start.is_none() && quests::finished_before(p, goal))
}

/// The goals of the seasons open now, as the client is shown them.
pub fn goals(ctx: &Ctx) -> Vec<pb::Quest> {
    let (abyss, info, now) = (&ctx.data().abyss, load(ctx), unix_now());
    let mut open: Vec<&Season> = abyss.seasons.values().filter(|s| s.open_at(now)).collect();
    open.sort_unstable_by_key(|s| s.id);
    let mut all = vec![];
    for season in open {
        for c in season
            .goals
            .iter()
            .filter_map(|g| abyss.conditions.get(&g.condition))
        {
            let Some(reached) = progress(ctx, season, &info, c) else {
                continue;
            };
            let (reached, status) = if claimed(ctx.player, season, c.id) {
                (c.count, QuestStatus::Finish)
            } else if reached >= c.count {
                (reached, QuestStatus::Completed)
            } else {
                (reached, QuestStatus::InProgress)
            };
            all.push(pb::Quest {
                conditions: vec![pb::Condition {
                    condition_id: c.id,
                    progress: reached,
                    status: status as i32,
                }],
                status: status as i32,
                complete_count: u32::from(status == QuestStatus::Finish),
                bonus_times: 1,
                ..Default::default()
            });
        }
    }
    all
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
        !claimed(ctx.player, &season, cond),
        Status::BadReq,
        "goal {cond} is claimed"
    );
    let Some(reached) = progress(ctx, &season, &load(ctx), &c) else {
        return refuse(
            Status::ModuleClose,
            format!("abyss goal kind {} is not built", c.kind),
        );
    };
    ensure!(
        reached >= c.count,
        Status::QuestNotFinish,
        "goal {cond} is not met"
    );
    let gains = rolls::reward(ctx, goal.reward);
    let rewards = inventory::grant(ctx, &gains)?;
    let (kind, id) = claim_record(&season, cond);
    ctx.player
        .put_record(System::Abyss, kind, id, &(), &mut ctx.uow);
    ctx.reply(&pb::AbyssQuestRewardRsp {
        status: Status::Ok as i32,
        rewards,
    });
    Ok(())
}

/// The rewards of the goals met in dated seasons that ended since `since` and not claimed, by
/// season with its end; they count as claimed now.
pub fn left_unclaimed(ctx: &mut Ctx, since: i64) -> Vec<(i64, Vec<(u32, i64)>)> {
    let (data, info, now) = (ctx.shared.data.clone(), load(ctx), unix_now());
    let mut ended: Vec<(i64, &Season)> = (data.abyss.seasons.values())
        .filter_map(|s| Some((s.end?, s)))
        .filter(|(end, _)| (since..now).contains(end))
        .collect();
    ended.sort_unstable_by_key(|(end, s)| (*end, s.id));
    let mut all = vec![];
    for (end, season) in ended {
        let mut rewards = vec![];
        for goal in &season.goals {
            let met = (data.abyss.conditions.get(&goal.condition))
                .is_some_and(|c| progress(ctx, season, &info, c) == Some(c.count));
            if met && !claimed(ctx.player, season, goal.condition) {
                rewards.extend(rolls::reward(ctx, goal.reward));
                let (kind, id) = claim_record(season, goal.condition);
                ctx.player
                    .put_record(System::Abyss, kind, id, &(), &mut ctx.uow);
            }
        }
        if let Ok(rewards) = inventory::merged(&rewards)
            && !rewards.is_empty()
        {
            all.push((end, rewards));
        }
    }
    all
}

pub fn boss_rush(ctx: &mut Ctx, _req: pb::BossRushInfoReq) -> HandlerResult {
    ctx.reply(&pb::BossRushInfoRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}
