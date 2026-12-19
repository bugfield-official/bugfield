//! The battle pass (gamedata::battle_pass): a free track, and a paid one that a Pass Activation
//! Card opens (payments are closed). One pass runs a month. Its quests are event quests
//! (game::quests: questId 0, the pass's activityId, one condition), daily, weekly and for the
//! whole pass; a claimed quest adds its EXP, at most the pass's MaxExp a week; each 1000 EXP is
//! a level, and each level reached gives its free reward when claimed.
//!
//!   at login     the running pass's quests the player lacks are made (a quest left from an
//!                earlier pass starts afresh), and its daily quests start again on a new game
//!                day, its weekly ones on a new week (Monday 04:00) with the week's EXP back to
//!                0 (the season's kept); then ActivityBattlePassInfoNotice{info: the pass and
//!                the player's state; questInfoLst empty} among the
//!                event notices. Online across 04:00: the same, and the notice again.
//!   GetActivityBattlePassQuestRewardReq{pass, achieveId} -> {addExp, currentLv,
//!                currentWeekExp, currentTotalExp, currentExp}: the quest's EXP added (what the
//!                week's cap leaves), the quest Finished and listed among the claimed ones of its
//!                kind. No achieveId: every completed quest of the pass at once.
//!                A quest claimed already BattlePass_QuestRewarded; not completed (or none to
//!                claim, for all) Quest_Not_Finish; not one of the pass's CFG_NOT_FOUND; every
//!                level reached BattlePass_MaxLevel.
//!   GetActivityBattlePassLevelRewardReq{pass, level, isGetFreeReward} -> {rewards}: the level's
//!                free reward. No level (Claim All, which always sends isGetFreeReward true):
//!                every reached level's not yet claimed, of the paid track as well once it is
//!                open. A level claimed already BattlePass_LvRewarded; above the player's
//!                BattlePass_LevelLimit; not a level of the pass CFG_NOT_FOUND; none left to
//!                claim, for all, BattlePass_LvRewarded.
//!                isGetFreeReward false: the same for the paid track's reward, once it is open;
//!                before, BattlePass_Not_Buy.
//!   ItemUseReq of a Pass Activation Card (128, bag tag BattlePassCard) -> one card opens the
//!                running pass's paid track (hasBuy) and gives BattlePass_Buys_Reward (100
//!                Starstones): ItemUseRsp{items}, then ActivityBattlePassInfoNotice. Its paid
//!                rewards of levels reached are then claimable. Refused, nothing used: the
//!                track open already BattlePass_HasBuy; no pass running FAIL; no card
//!                ITEM_NOT_ENOUGH.
//!   ActivityBattlePassBuyExpReq{pass} -> {pass, battlePassLv, totalExp, currentExp}: EXP bought
//!                at BattlePass_BuyExp_Currency (50 Starstones for 1000, a level), no more than
//!                the last level takes; Rhombites pay what Starstones lack. The week's EXP
//!                stays. At the last level BattlePass_MaxLevel; too few of both
//!                ITEM_NOT_ENOUGH.
//!   Any of them, for no running pass ({}): FAIL.
//! No notice follows a claim (the replies carry the state).
//! Quests the server can't count yet stay in progress: "Complete 3 Part-time Quests" (Side Jobs,
//! not built), "Dismantle Weapons" (dismantling not built).
//! Records: Activities, kind BATTLE_PASS, id = the pass, data = PlayerActivityBattlePass (the
//! times added when sent); counters `battle_pass_day` / `battle_pass_week`: the game day and the
//! week whose quests the player has.

use super::periods::{self, Period};
use super::{Ctx, HandlerResult, inventory, quests, refuse};
use crate::ensure;
use crate::gamedata::battle_pass::{Every, Level, Pass};
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::System;

/// Activities record kind of battle passes (Activity NewActivityType BattlePass).
const BATTLE_PASS: i64 = 3;
const DAY: &str = "battle_pass_day";
const WEEK: &str = "battle_pass_week";

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

fn running(ctx: &Ctx) -> Option<Pass> {
    ctx.data().battle_passes.running(unix_now()).cloned()
}

fn stored(ctx: &Ctx, pass: u32) -> pb::PlayerActivityBattlePass {
    (ctx.player)
        .record(System::Activities, BATTLE_PASS, pass.into())
        .unwrap_or(pb::PlayerActivityBattlePass {
            activity_id: pass,
            ..Default::default()
        })
}

fn save(ctx: &mut Ctx, st: &pb::PlayerActivityBattlePass) {
    // The times come from the table each time.
    let kept = pb::PlayerActivityBattlePass {
        open_time: 0,
        close_time: 0,
        ..st.clone()
    };
    (ctx.player).put_record(
        System::Activities,
        BATTLE_PASS,
        st.activity_id.into(),
        &kept,
        &mut ctx.uow,
    );
}

/// The running pass with the player's state.
pub fn info_notice(ctx: &Ctx) -> pb::ActivityBattlePassInfoNotice {
    let info = running(ctx).map(|p| pb::PlayerActivityBattlePass {
        open_time: p.opens.map_or(0, |t| t * 1000),
        close_time: p.closes.map_or(0, |t| t * 1000),
        ..stored(ctx, p.activity)
    });
    pb::ActivityBattlePassInfoNotice {
        status: Status::Ok as i32,
        info: info.into_iter().collect(),
        quest_info_lst: Vec::new(),
    }
}

fn fresh(pass: u32, achieve: u32) -> pb::Quest {
    pb::Quest {
        conditions: vec![pb::Condition {
            condition_id: achieve,
            progress: 0,
            status: IN_PROGRESS,
        }],
        status: IN_PROGRESS,
        bonus_times: 1,
        activity_id: pass,
        ..Default::default()
    }
}

/// Brings the running pass's quests up to date for the game day and week.
///
/// Quests the player lacks (or holds from another pass) are made; the daily ones start again
/// on a new game day, and the weekly ones on a new week with the week's EXP back to 0. Returns
/// whether anything changed.
pub fn refresh(ctx: &mut Ctx) -> bool {
    let Some(p) = running(ctx) else {
        return false;
    };
    let today = periods::today(ctx);
    let week = Period::Week.start(ctx);
    let new_day = ctx.player.counter(DAY) != today;
    let new_week = ctx.player.counter(WEEK) != week;
    let mut st = stored(ctx, p.activity);
    let mut made = 0;
    for (&achieve, q) in &p.quests {
        let held = quests::event_quest(ctx.player, achieve).filter(|h| h.activity_id == p.activity);
        let again = match q.every {
            Every::Day => new_day,
            Every::Week => new_week,
            Every::Season => false,
        };
        if held.is_none() || again {
            quests::put(ctx, &fresh(p.activity, achieve));
            made += 1;
        }
    }
    if !(new_day || new_week || made > 0) {
        return false;
    }
    if new_day {
        st.daily_achieve_reward_lst.clear();
        ctx.player.set_counter(DAY, today, &mut ctx.uow);
    }
    if new_week {
        st.weekly_achieve_reward_lst.clear();
        st.week_exp = 0;
        ctx.player.set_counter(WEEK, week, &mut ctx.uow);
    }
    save(ctx, &st);
    log!(
        ctx.shared.log,
        "battle-pass-refresh",
        player = ctx.player.id(),
        pass = p.activity,
        quests = made,
        new_day = new_day,
        new_week = new_week
    );
    true
}

pub fn claim_quest(ctx: &mut Ctx, req: pb::GetActivityBattlePassQuestRewardReq) -> HandlerResult {
    let Some(p) = running(ctx).filter(|p| p.activity == req.activity_battle_pass_id) else {
        return refuse(
            Status::Fail,
            format!("no battle pass {} running", req.activity_battle_pass_id),
        );
    };
    let mut st = stored(ctx, p.activity);
    let (level, _) = p.level_of(st.total_exp);
    ensure!(
        level < p.max_level(),
        Status::BattlePassMaxLevel,
        "battle pass {} at its last level",
        p.activity
    );
    let asked: Vec<u32> = match req.achieve_id {
        0 => (p.quests.keys().copied())
            .filter(|&a| quests::event_quest(ctx.player, a).is_some_and(|q| q.status == COMPLETED))
            .collect(),
        a => vec![a],
    };
    ensure!(
        !asked.is_empty(),
        Status::QuestNotFinish,
        "battle pass {}: no quest to claim",
        p.activity
    );
    let mut add = 0;
    for &achieve in &asked {
        let Some(cfg) = p.quests.get(&achieve) else {
            return refuse(
                Status::CfgNotFound,
                format!("{achieve} is not a quest of battle pass {}", p.activity),
            );
        };
        let q = quests::event_quest(ctx.player, achieve).filter(|q| q.activity_id == p.activity);
        ensure!(
            q.as_ref().is_none_or(|q| q.status != FINISH),
            Status::BattlePassQuestRewarded,
            "battle pass quest {achieve} claimed"
        );
        let Some(mut q) = q.filter(|q| q.status == COMPLETED) else {
            return refuse(
                Status::QuestNotFinish,
                format!("battle pass quest {achieve} not completed"),
            );
        };
        q.status = FINISH;
        q.complete_count += 1;
        for c in &mut q.conditions {
            c.status = FINISH;
        }
        quests::put(ctx, &q);
        match cfg.every {
            Every::Day => st.daily_achieve_reward_lst.push(achieve),
            Every::Week => st.weekly_achieve_reward_lst.push(achieve),
            Every::Season => st.season_achieve_reward_lst.push(achieve),
        }
        add += cfg.exp;
    }
    // What the week's cap leaves, and no more than the last level takes.
    let add = (add.min(p.week_cap.saturating_sub(st.week_exp)))
        .min(p.total_exp().saturating_sub(st.total_exp));
    st.week_exp += add;
    st.total_exp += add;
    (st.level, st.current_exp) = p.level_of(st.total_exp);
    save(ctx, &st);
    log!(
        ctx.shared.log,
        "battle-pass-exp",
        player = ctx.player.id(),
        pass = p.activity,
        quests = asked,
        exp = add,
        level = st.level
    );
    ctx.reply(&pb::GetActivityBattlePassQuestRewardRsp {
        status: Status::Ok as i32,
        add_exp: add,
        current_lv: st.level,
        current_week_exp: st.week_exp,
        current_total_exp: st.total_exp,
        current_exp: st.current_exp,
    });
    Ok(())
}

pub fn claim_level(ctx: &mut Ctx, req: pb::GetActivityBattlePassLevelRewardReq) -> HandlerResult {
    let Some(p) = running(ctx).filter(|p| p.activity == req.activity_battle_pass_id) else {
        return refuse(
            Status::Fail,
            format!("no battle pass {} running", req.activity_battle_pass_id),
        );
    };
    let mut st = stored(ctx, p.activity);
    let free = req.is_get_free_reward;
    ensure!(
        free || st.has_buy,
        Status::BattlePassNotBuy,
        "battle pass {}: the paid track is not open",
        p.activity
    );
    // Claim All sends no level with the free flag: the paid track too, once it is open.
    let tracks: &[Track] = match (req.level, free) {
        (0, true) if st.has_buy => &[Track::Free, Track::Paid],
        (_, true) => &[Track::Free],
        (_, false) => &[Track::Paid],
    };
    let mut claims: Vec<(Track, Vec<u32>)> = Vec::new();
    for &track in tracks {
        let claimed = track.claimed(&st);
        let levels: Vec<u32> = match req.level {
            0 => (1..=st.level)
                .filter(|l| p.levels.contains_key(l) && !claimed.contains(l))
                .collect(),
            l => {
                ensure!(
                    p.levels.contains_key(&l),
                    Status::CfgNotFound,
                    "battle pass {} has no level {l}",
                    p.activity
                );
                ensure!(
                    !claimed.contains(&l),
                    Status::BattlePassLvRewarded,
                    "battle pass {} level {l} claimed",
                    p.activity
                );
                ensure!(
                    l <= st.level,
                    Status::BattlePassLevelLimit,
                    "battle pass {} level {l} not reached ({})",
                    p.activity,
                    st.level
                );
                vec![l]
            }
        };
        claims.push((track, levels));
    }
    ensure!(
        claims.iter().any(|(_, levels)| !levels.is_empty()),
        Status::BattlePassLvRewarded,
        "battle pass {}: no level to claim",
        p.activity
    );
    let items: Vec<(u32, i64)> = (claims.iter())
        .flat_map(|(track, levels)| levels.iter().map(move |l| (*track, l)))
        .flat_map(|(track, l)| track.reward(&p.levels[l]).iter().copied())
        .collect();
    let rewards = inventory::grant(ctx, &items)?;
    for (track, levels) in &claims {
        track.claimed_mut(&mut st).extend(levels);
    }
    save(ctx, &st);
    ctx.reply(&pb::GetActivityBattlePassLevelRewardRsp {
        status: Status::Ok as i32,
        rewards,
    });
    Ok(())
}

/// EXP bought for the running pass.
pub fn buy_exp(ctx: &mut Ctx, req: pb::ActivityBattlePassBuyExpReq) -> HandlerResult {
    let Some(p) = running(ctx).filter(|p| p.activity == req.activity_battle_pass_id) else {
        return refuse(
            Status::Fail,
            format!("no battle pass {} running", req.activity_battle_pass_id),
        );
    };
    let Some((cost, exp)) = ctx.data().battle_passes.exp_price else {
        return refuse(Status::CfgNotFound, "no price for battle pass EXP");
    };
    let mut st = stored(ctx, p.activity);
    let (level, _) = p.level_of(st.total_exp);
    ensure!(
        level < p.max_level(),
        Status::BattlePassMaxLevel,
        "battle pass {} at its last level",
        p.activity
    );
    let pay = inventory::payment(ctx, cost.0, cost.1);
    inventory::spend(ctx, &pay)?;
    st.total_exp = (st.total_exp + exp).min(p.total_exp());
    (st.level, st.current_exp) = p.level_of(st.total_exp);
    save(ctx, &st);
    log!(
        ctx.shared.log,
        "battle-pass-bought",
        player = ctx.player.id(),
        pass = p.activity,
        level = st.level
    );
    ctx.reply(&pb::ActivityBattlePassBuyExpRsp {
        status: Status::Ok as i32,
        activity_battle_pass_id: p.activity,
        battle_pass_lv: st.level,
        total_exp: st.total_exp,
        current_exp: st.current_exp,
    });
    Ok(())
}

/// A pass's two reward tracks: the free one and the paid one (open with hasBuy).
#[derive(Clone, Copy)]
enum Track {
    Free,
    Paid,
}

impl Track {
    fn claimed(self, st: &pb::PlayerActivityBattlePass) -> &Vec<u32> {
        match self {
            Track::Free => &st.free_lv_reward_lst,
            Track::Paid => &st.payment_lv_reward_lst,
        }
    }

    fn claimed_mut(self, st: &mut pb::PlayerActivityBattlePass) -> &mut Vec<u32> {
        match self {
            Track::Free => &mut st.free_lv_reward_lst,
            Track::Paid => &mut st.payment_lv_reward_lst,
        }
    }

    fn reward(self, level: &Level) -> &[(u32, i64)] {
        match self {
            Track::Free => &level.free,
            Track::Paid => &level.paid,
        }
    }
}

/// A Pass Activation Card used (bag tag BattlePassCard): one card opens the running pass's paid
/// track, with BattlePass_Buys_Reward; then the pass's notice.
pub fn activate(ctx: &mut Ctx, card: u32) -> HandlerResult {
    let Some(p) = running(ctx) else {
        return refuse(Status::Fail, "no battle pass running");
    };
    let mut st = stored(ctx, p.activity);
    ensure!(
        !st.has_buy,
        Status::BattlePassHasBuy,
        "battle pass {}: the paid track is open already",
        p.activity
    );
    inventory::spend(ctx, &[(card, 1)])?;
    st.has_buy = true;
    save(ctx, &st);
    let opening = ctx.data().battle_passes.opening_reward;
    let items = inventory::grant(ctx, &opening.into_iter().collect::<Vec<_>>())?;
    log!(
        ctx.shared.log,
        "battle-pass-opened",
        player = ctx.player.id(),
        pass = p.activity
    );
    ctx.reply(&pb::ItemUseRsp {
        status: Status::Ok as i32,
        items,
        ..Default::default()
    });
    let notice = info_notice(ctx);
    ctx.notify(&notice);
    Ok(())
}
