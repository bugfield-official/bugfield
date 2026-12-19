//! The battle pass (game::battle_pass) on the tables' pass running now: claims of one quest, of
//! every completed quest at once, of every level left on either track, a level claimed
//! (BattlePass_LvRewarded), {} FAIL; the paid track opened by a Pass Activation Card; the state
//! at login and after Monday's reset. Stock test players have the pass's quests claimed
//! (common::event_quests_claimed); the tests here start without them (`no_pass_quests`).

use std::collections::BTreeMap;

use bugfield::game::periods::Period;
use bugfield::gamedata::battle_pass::{Every, Pass};
use bugfield::log::unix_now;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, OutboxMail, PlayerRow, System};

use crate::common::{
    Client, Frame, TestServer, claimed_quest, daily_tasks, game_data, game_day, give, login,
    login_main, next_named, no_pass_quests, reply_named, server_with,
};

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;
/// The activities records' kind for battle passes.
const BATTLE_PASS: i64 = 3;

/// The daily "Daily Login" (LoginDays 1, 200 EXP) and "Complete 2 Wish Quests" (450 EXP); the
/// weekly "Send any emoji 3 times" (500 EXP); the season's first "Perform 10 Recruitment".
const DAILY_LOGIN: u32 = 80_200_100;
const WISHES_2: u32 = 80_200_105;
const EMOJI_3: u32 = 80_200_203;
const RECRUIT_10: u32 = 80_200_500;
/// Pass Activation Card (bag tag BattlePassCard).
const PASS_CARD: u32 = 128;
const STARSTONE: u32 = 102;
const RHOMBITE: u32 = 108;
/// The pass before (November): its level 31's free reward is 2000 gold.
const NOVEMBER: u32 = 260_628_074;

fn pass() -> &'static Pass {
    game_data()
        .battle_passes
        .running(unix_now())
        .expect("a battle pass running now (the tables run them to 2027-02)")
}

fn stored(db: &Db, pid: u32, st: pb::PlayerActivityBattlePass) {
    db.put_record(
        pid,
        System::Activities,
        BATTLE_PASS,
        st.activity_id.into(),
        &st.encode_to_vec(),
    )
    .unwrap();
}

/// A quest of the pass Completed (its count reached), not claimed.
fn completed(db: &Db, pid: u32, achieve: u32) {
    let count = game_data().battle_passes.conditions[&achieve].count;
    let q = pb::Quest {
        conditions: vec![pb::Condition {
            condition_id: achieve,
            progress: count,
            status: COMPLETED,
        }],
        status: COMPLETED,
        bonus_times: 1,
        activity_id: pass().activity,
        ..Default::default()
    };
    db.put_record(pid, System::Quests, 4, achieve.into(), &q.encode_to_vec())
        .unwrap();
}

/// The pass's quests are the player's for today and this week (no refresh at login).
fn this_day_and_week(db: &Db, pid: u32) {
    let tz: i64 = crate::common::settings().time_zone.into();
    db.put_counter(pid, "battle_pass_day", game_day()).unwrap();
    db.put_counter(
        pid,
        "battle_pass_week",
        Period::Week.start_at(unix_now(), tz),
    )
    .unwrap();
}

/// A server with one player whose pass quests and day counts are gone (`more` sets up the
/// rest), and the player.
async fn fresh_with(more: impl FnOnce(&Db, u32)) -> (TestServer, (PlayerRow, String)) {
    let (srv, players) = server_with(&["a"], move |db, rows| {
        no_pass_quests(db, rows[0].player_id);
        more(db, rows[0].player_id);
    })
    .await;
    (srv, players.into_iter().next().unwrap())
}

/// A server with one player whose pass quests are as stock (all claimed, today's), with
/// `more` set up.
async fn stock_with(more: impl FnOnce(&Db, u32)) -> (TestServer, Client) {
    let (srv, players) = server_with(&["a"], move |db, rows| more(db, rows[0].player_id)).await;
    let (c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    (srv, c)
}

async fn until(c: &mut Client, name: &str) -> Vec<Frame> {
    let mut got = Vec::new();
    loop {
        let f = c.recv_one().await;
        let done = f.name == name && f.head.packet_id.is_some();
        got.push(f);
        if done {
            return got;
        }
    }
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

/// The pass's quests that moved since the last call: achievement -> (progress, status).
async fn moved(c: &mut Client) -> BTreeMap<u32, (u32, i32)> {
    let id = pass().activity;
    c.send(&pb::PlayerVitalityReq {}).await;
    (until(c, "PlayerVitalityRsp").await.iter())
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .filter(|q| q.activity_id == id)
        .map(|q| {
            let c = &q.conditions[0];
            (c.condition_id, (c.progress, q.status))
        })
        .collect()
}

async fn quest_claim(
    c: &mut Client,
    pass: u32,
    achieve_id: u32,
) -> pb::GetActivityBattlePassQuestRewardRsp {
    ask(
        c,
        &pb::GetActivityBattlePassQuestRewardReq {
            activity_battle_pass_id: pass,
            achieve_id,
        },
    )
    .await
}

async fn level_claim(
    c: &mut Client,
    pass: u32,
    level: u32,
    free: bool,
) -> pb::GetActivityBattlePassLevelRewardRsp {
    ask(
        c,
        &pb::GetActivityBattlePassLevelRewardReq {
            activity_battle_pass_id: pass,
            level,
            is_get_free_reward: free,
        },
    )
    .await
}

fn amounts(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let mut v: Vec<_> = (items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect();
    v.sort();
    v
}

fn info(frames: &[Frame]) -> pb::PlayerActivityBattlePass {
    let n: pb::ActivityBattlePassInfoNotice = (frames.iter())
        .find(|f| f.name == "ActivityBattlePassInfoNotice")
        .expect("the pass's notice")
        .msg();
    assert!(n.quest_info_lst.is_empty(), "empty");
    assert_eq!(n.info.len(), 1, "the running pass");
    n.info[0].clone()
}

#[test]
fn the_tables_passes() {
    let p = pass();
    assert_eq!(
        (p.max_level(), p.week_cap, p.total_exp()),
        (70, 15_000, 70_000)
    );
    assert!(
        p.levels
            .values()
            .all(|l| l.exp == 1000 && l.free.len() == 1 && l.paid.len() == 1)
    );
    assert_eq!(
        game_data().battle_passes.opening_reward,
        Some((STARSTONE, 100)),
        "BattlePass_Buys_Reward"
    );
    assert_eq!(
        game_data().battle_passes.exp_price,
        Some(((STARSTONE, 50), 1000)),
        "BattlePass_BuyExp_Currency"
    );
    let n = |every| p.quests.values().filter(|q| q.every == every).count();
    assert_eq!(
        (n(Every::Day), n(Every::Week), n(Every::Season)),
        (6, 6, 10)
    );
    assert_eq!(p.quests[&DAILY_LOGIN].exp, 200);
    // The November pass's level 31 free reward.
    let nov = game_data().battle_passes.get(NOVEMBER).unwrap();
    assert_eq!(nov.levels[&31].free, [(101, 2000)]);
    assert_eq!(nov.opens, Some(1_793_462_400), "its openTime");
    assert_eq!(nov.closes, Some(1_796_054_399), "its closeTime");
    assert_eq!(
        p.level_of(30_950),
        (30, 950),
        "30950 EXP: level 30, 950 into 31"
    );
    assert_eq!(p.level_of(0), (0, 0));
    assert_eq!(p.level_of(70_000), (70, 0));
}

/// A player new to the pass gets its 22 quests (questId 0, the pass's activityId, in progress)
/// in main data, and its notice, hasBuy false; a later login makes none.
#[tokio::test]
async fn a_new_pass_makes_its_quests() {
    let (srv, (p, token)) = fresh_with(|_, _| {}).await;
    let (mut c, main, notices) = login_main(srv.gate, &p, &token).await;
    let id = pass().activity;
    let listed: Vec<pb::Quest> = (main.quest_detail.unwrap().quests.into_iter())
        .filter(|q| q.activity_id == id)
        .collect();
    assert_eq!(listed.len(), 22);
    assert!(
        listed
            .iter()
            .all(|q| q.quest_id == 0 && q.status == IN_PROGRESS)
    );
    // Among the login's notices (the event notices in any order).
    let st = info(&notices);
    assert_eq!(
        (st.activity_id, st.open_time, st.close_time),
        (
            id,
            pass().opens.unwrap() * 1000,
            pass().closes.unwrap() * 1000
        )
    );
    assert_eq!(
        (st.level, st.total_exp, st.week_exp, st.has_buy),
        (0, 0, 0, false)
    );
    assert_eq!(moved(&mut c).await.len(), 22, "the new quests' notice");
    drop(c);
    let (mut c, _) = login(srv.gate, &p, &token).await;
    assert_eq!(moved(&mut c).await, BTreeMap::new(), "none made again");
}

/// The day's first login counts for "Daily Login" (LoginDays), once a day.
#[tokio::test]
async fn the_days_first_login_counts() {
    let (srv, (p, token)) = fresh_with(|db, pid| {
        db.put_counter(pid, "sign_in_day", game_day() - 1).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    assert_eq!(moved(&mut c).await[&DAILY_LOGIN], (1, COMPLETED));
    drop(c);
    let (mut c, _) = login(srv.gate, &p, &token).await;
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::new(),
        "the same day: nothing"
    );
}

/// A quest's claim adds its EXP (week and total), Finishes it, lists it among its kind's
/// claimed; the refusals; no achieveId claims every completed one.
#[tokio::test]
async fn claiming_quests() {
    let id = pass().activity;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        this_day_and_week(db, pid);
        for a in [DAILY_LOGIN, EMOJI_3, RECRUIT_10] {
            completed(db, pid, a);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    assert_eq!(moved(&mut c).await.len(), 19, "the others made");

    for (pass_id, achieve, status, what) in [
        (0, DAILY_LOGIN, Status::Fail, "{}"),
        (NOVEMBER, DAILY_LOGIN, Status::Fail, "a pass not running"),
        (id, 424_242, Status::CfgNotFound, "not one of its quests"),
        (id, WISHES_2, Status::QuestNotFinish, "in progress"),
    ] {
        let r = quest_claim(&mut c, pass_id, achieve).await;
        assert_eq!(r.status, status as i32, "{what}");
    }
    let r = quest_claim(&mut c, id, DAILY_LOGIN).await;
    assert_eq!(
        (
            r.status,
            r.add_exp,
            r.current_lv,
            r.current_week_exp,
            r.current_total_exp,
            r.current_exp
        ),
        (Status::Ok as i32, 200, 0, 200, 200, 200)
    );
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(DAILY_LOGIN, (1, FINISH))])
    );
    let r = quest_claim(&mut c, id, DAILY_LOGIN).await;
    assert_eq!(r.status, Status::BattlePassQuestRewarded as i32, "claimed");

    // The rest at once: 500 + 1400.
    let r = quest_claim(&mut c, id, 0).await;
    assert_eq!(
        (
            r.status,
            r.add_exp,
            r.current_lv,
            r.current_total_exp,
            r.current_exp
        ),
        (Status::Ok as i32, 1900, 2, 2100, 100)
    );
    let r = quest_claim(&mut c, id, 0).await;
    assert_eq!(r.status, Status::QuestNotFinish as i32, "none left");

    drop(c);
    let (_c, notices) = login(srv.gate, &p, &token).await;
    let st = info(&notices);
    assert_eq!(
        (st.level, st.total_exp, st.week_exp, st.current_exp),
        (2, 2100, 2100, 100)
    );
    assert_eq!(st.daily_achieve_reward_lst, [DAILY_LOGIN]);
    assert_eq!(st.weekly_achieve_reward_lst, [EMOJI_3]);
    assert_eq!(st.season_achieve_reward_lst, [RECRUIT_10]);
}

/// The week adds at most the pass's MaxExp (15000); the last level takes no more.
#[tokio::test]
async fn the_weeks_cap_and_the_last_level() {
    let id = pass().activity;
    let (_srv, mut c) = stock_with(|db, pid| {
        stored(
            db,
            pid,
            pb::PlayerActivityBattlePass {
                activity_id: id,
                level: 30,
                total_exp: 30_000,
                week_exp: 14_900,
                ..Default::default()
            },
        );
        completed(db, pid, RECRUIT_10); // 1400
        completed(db, pid, EMOJI_3); // 500
    })
    .await;
    let r = quest_claim(&mut c, id, RECRUIT_10).await;
    assert_eq!(
        (r.status, r.add_exp, r.current_week_exp, r.current_total_exp),
        (Status::Ok as i32, 100, 15_000, 30_100),
        "what the week leaves"
    );
    let r = quest_claim(&mut c, id, EMOJI_3).await;
    assert_eq!(
        (r.status, r.add_exp),
        (Status::Ok as i32, 0),
        "claimed, nothing added"
    );

    let (_srv, mut c) = stock_with(|db, pid| {
        stored(
            db,
            pid,
            pb::PlayerActivityBattlePass {
                activity_id: id,
                level: 70,
                total_exp: 70_000,
                ..Default::default()
            },
        );
        completed(db, pid, EMOJI_3);
    })
    .await;
    let r = quest_claim(&mut c, id, EMOJI_3).await;
    assert_eq!(r.status, Status::BattlePassMaxLevel as i32);
}

/// EXP bought: 50 Starstones for 1000, the week's EXP left alone (a full week included), up to
/// the last level; the levels reached are then claimable. Rhombites pay what Starstones lack. Refused, nothing spent: no such pass
/// running, too few Starstones, the last level.
#[tokio::test]
async fn exp_bought() {
    let id = pass().activity;
    let state = |total_exp: u32| pb::PlayerActivityBattlePass {
        activity_id: id,
        level: total_exp / 1000,
        total_exp,
        current_exp: total_exp % 1000,
        week_exp: 15_000,
        ..Default::default()
    };
    async fn buy(c: &mut Client, pass: u32) -> pb::ActivityBattlePassBuyExpRsp {
        ask(
            c,
            &pb::ActivityBattlePassBuyExpReq {
                activity_battle_pass_id: pass,
            },
        )
        .await
    }
    let (srv, players) = server_with(&["buyer", "last"], move |db, rows| {
        for (r, exp, n) in [(&rows[0], 35_200, 165), (&rows[1], 69_400, 200)] {
            stored(db, r.player_id, state(exp));
            give(db, r.player_id, STARSTONE, n);
            give(db, r.player_id, RHOMBITE, 40);
        }
    })
    .await;
    let (player, token) = &players[0];
    let (mut c, _) = login(srv.gate, player, token).await;
    for (pass_id, what) in [(0, "{}"), (NOVEMBER, "a pass not running")] {
        assert_eq!(
            buy(&mut c, pass_id).await.status,
            Status::Fail as i32,
            "{what}"
        );
    }
    let r = buy(&mut c, id).await;
    assert_eq!(
        r,
        pb::ActivityBattlePassBuyExpRsp {
            status: Status::Ok as i32,
            activity_battle_pass_id: id,
            battle_pass_lv: 36,
            total_exp: 36_200,
            current_exp: 200,
        }
    );
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(amounts(&pack.items), [(STARSTONE, 115)], "what is left");
    assert_eq!(
        level_claim(&mut c, id, 36, true).await.status,
        Status::Ok as i32,
        "the level bought is claimable"
    );
    for level in [37, 38] {
        assert_eq!(buy(&mut c, id).await.battle_pass_lv, level);
    }
    let r = buy(&mut c, id).await;
    assert_eq!(
        (r.status, r.battle_pass_lv),
        (Status::Ok as i32, 39),
        "15 Starstones and 35 of 40 Rhombites"
    );
    let r = buy(&mut c, id).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32, "5 Rhombites left");

    let (player, token) = &players[1];
    let (mut c, _) = login(srv.gate, player, token).await;
    let r = buy(&mut c, id).await;
    assert_eq!(
        (r.status, r.battle_pass_lv, r.total_exp, r.current_exp),
        (Status::Ok as i32, 70, 70_000, 0),
        "no more than the last level takes"
    );
    let r = buy(&mut c, id).await;
    assert_eq!(r.status, Status::BattlePassMaxLevel as i32);
}

/// Level rewards: the free track's, once each, up to the player's level; no level claims every
/// one left; the paid track not open: BattlePass_Not_Buy.
#[tokio::test]
async fn level_rewards() {
    let p = pass();
    let id = p.activity;
    let (_srv, mut c) = stock_with(|db, pid| {
        stored(
            db,
            pid,
            pb::PlayerActivityBattlePass {
                activity_id: id,
                level: 3,
                total_exp: 3_500,
                current_exp: 500,
                free_lv_reward_lst: vec![1],
                ..Default::default()
            },
        );
    })
    .await;
    for (pass_id, level, free, status, what) in [
        (0, 2, true, Status::Fail, "{}"),
        (NOVEMBER, 2, true, Status::Fail, "a pass not running"),
        (id, 2, false, Status::BattlePassNotBuy, "the paid track"),
        (id, 71, true, Status::CfgNotFound, "no such level"),
        (id, 1, true, Status::BattlePassLvRewarded, "claimed"),
        (id, 4, true, Status::BattlePassLevelLimit, "not reached"),
    ] {
        let r = level_claim(&mut c, pass_id, level, free).await;
        assert_eq!(r.status, status as i32, "{what}");
    }
    let r = level_claim(&mut c, id, 2, true).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(amounts(&r.rewards), p.levels[&2].free);
    let r = level_claim(&mut c, id, 0, true).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(amounts(&r.rewards), p.levels[&3].free, "the one left");
    let r = level_claim(&mut c, id, 0, true).await;
    assert_eq!(r.status, Status::BattlePassLvRewarded as i32, "none left");
}

/// With the paid track open, its rewards go as the free track's, on their own claimed list:
/// once each, up to the player's level, no level for every one left; the free track's stay.
#[tokio::test]
async fn paid_track_rewards_once_open() {
    let p = pass();
    let id = p.activity;
    let (_srv, mut c) = stock_with(|db, pid| {
        stored(
            db,
            pid,
            pb::PlayerActivityBattlePass {
                activity_id: id,
                level: 3,
                total_exp: 3_500,
                current_exp: 500,
                has_buy: true,
                payment_lv_reward_lst: vec![1],
                ..Default::default()
            },
        );
    })
    .await;
    for (level, status, what) in [
        (71, Status::CfgNotFound, "no such level"),
        (1, Status::BattlePassLvRewarded, "claimed"),
        (4, Status::BattlePassLevelLimit, "not reached"),
    ] {
        let r = level_claim(&mut c, id, level, false).await;
        assert_eq!(r.status, status as i32, "{what}");
        assert!(r.rewards.is_empty(), "{what}");
    }
    let r = level_claim(&mut c, id, 2, false).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(amounts(&r.rewards), sorted(&p.levels[&2].paid));
    let r = level_claim(&mut c, id, 0, false).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        amounts(&r.rewards),
        sorted(&p.levels[&3].paid),
        "the one left"
    );
    assert_eq!(
        level_claim(&mut c, id, 0, false).await.status,
        Status::BattlePassLvRewarded as i32,
        "none left"
    );
    let r = level_claim(&mut c, id, 1, true).await;
    assert_eq!(r.status, Status::Ok as i32, "the free track's own list");
    assert_eq!(amounts(&r.rewards), sorted(&p.levels[&1].free));
}

fn sorted(items: &[(u32, i64)]) -> Vec<(u32, i64)> {
    let mut v = items.to_vec();
    v.sort();
    v
}

/// Item -> amount, whatever the order or the split.
fn totals<'a>(items: impl IntoIterator<Item = &'a (u32, i64)>) -> BTreeMap<u32, i64> {
    let mut m = BTreeMap::new();
    for (id, n) in items {
        *m.entry(*id).or_insert(0) += n;
    }
    m
}

/// The pass's free (`free`) or paid rewards of `levels`.
fn rewards_of(levels: &[u32], free: bool) -> Vec<(u32, i64)> {
    let p = pass();
    (levels.iter())
        .flat_map(|l| {
            let level = &p.levels[l];
            if free { &level.free } else { &level.paid }.clone()
        })
        .collect()
}

/// Claim All (no level; the client always sends isGetFreeReward true) claims every reached
/// level's free reward left and, with the paid track open, every paid one left, in one reply;
/// then nothing is left (BattlePass_LvRewarded); both lists are kept. With only paid ones left
/// it claims those; with the paid track closed, the free ones only (the paid stay refused).
#[tokio::test]
async fn claim_all_takes_both_tracks_once_the_paid_one_is_open() {
    let id = pass().activity;
    let at_level_3 = |has_buy, free: Vec<u32>, paid: Vec<u32>| pb::PlayerActivityBattlePass {
        activity_id: id,
        level: 3,
        total_exp: 3_500,
        current_exp: 500,
        has_buy,
        free_lv_reward_lst: free,
        payment_lv_reward_lst: paid,
        ..Default::default()
    };

    // Both tracks, some of each claimed.
    let st = at_level_3(true, vec![1], vec![2]);
    let (srv, (p, token)) = fresh_with(move |db, pid| stored(db, pid, st)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    let r = level_claim(&mut c, id, 0, true).await;
    assert_eq!(r.status, Status::Ok as i32);
    let want: Vec<_> = [rewards_of(&[2, 3], true), rewards_of(&[1, 3], false)].concat();
    assert_eq!(totals(&amounts(&r.rewards)), totals(&want));
    let r = level_claim(&mut c, id, 0, true).await;
    assert_eq!(r.status, Status::BattlePassLvRewarded as i32, "none left");
    assert!(r.rewards.is_empty());
    drop(c);
    let (_c, notices) = login(srv.gate, &p, &token).await;
    let st = info(&notices);
    assert_eq!(
        (
            sorted_ids(&st.free_lv_reward_lst),
            sorted_ids(&st.payment_lv_reward_lst)
        ),
        (vec![1, 2, 3], vec![1, 2, 3])
    );

    // Only paid ones left.
    let st = at_level_3(true, vec![1, 2, 3], vec![]);
    let (_srv, mut c) = stock_with(move |db, pid| stored(db, pid, st)).await;
    let r = level_claim(&mut c, id, 0, true).await;
    assert_eq!(r.status, Status::Ok as i32, "the paid ones");
    assert_eq!(
        totals(&amounts(&r.rewards)),
        totals(&rewards_of(&[1, 2, 3], false))
    );

    // The paid track closed: the free ones only.
    let st = at_level_3(false, vec![], vec![]);
    let (_srv, mut c) = stock_with(move |db, pid| stored(db, pid, st)).await;
    let r = level_claim(&mut c, id, 0, true).await;
    assert_eq!(
        totals(&amounts(&r.rewards)),
        totals(&rewards_of(&[1, 2, 3], true))
    );
    let r = level_claim(&mut c, id, 1, false).await;
    assert_eq!(r.status, Status::BattlePassNotBuy as i32, "still closed");
}

fn sorted_ids(v: &[u32]) -> Vec<u32> {
    let mut v = v.to_vec();
    v.sort();
    v
}

async fn use_card(c: &mut Client) -> pb::ItemUseRsp {
    ask(
        c,
        &pb::ItemUseReq {
            item_id: PASS_CARD,
            num: 1,
            ..Default::default()
        },
    )
    .await
}

/// A Pass Activation Card, mailed and claimed, opens the running pass's paid track when used:
/// one card spent, BattlePass_Buys_Reward (100 Starstones) in the reply, then the pass's notice
/// with hasBuy; the paid rewards of levels reached become claimable; it stays open at the next
/// login. Refused, nothing spent: a second card (BattlePass_HasBuy), no card (ITEM_NOT_ENOUGH).
#[tokio::test]
async fn a_pass_activation_card_opens_the_paid_track() {
    let p = pass();
    let id = p.activity;
    let (srv, players) = server_with(&["mailed", "none"], move |db, rows| {
        for r in rows {
            stored(
                db,
                r.player_id,
                pb::PlayerActivityBattlePass {
                    activity_id: id,
                    level: 2,
                    total_exp: 2_000,
                    ..Default::default()
                },
            );
        }
    })
    .await;
    let (player, token) = &players[0];
    let (mut c, _) = login(srv.gate, player, token).await;
    assert_eq!(
        level_claim(&mut c, id, 0, false).await.status,
        Status::BattlePassNotBuy as i32,
        "not open yet"
    );
    let mail = OutboxMail {
        player_id: Some(player.player_id),
        sender: "Bugfield".into(),
        title: "A pass".into(),
        content: String::new(),
        items: format!("{PASS_CARD}:2"),
        keep_days: 30,
        template: None,
    };
    srv.store
        .call(move |db| db.queue_mail(&mail))
        .await
        .unwrap();
    let mail = crate::common::next_named(&mut c, "ReceiveMailNotice")
        .await
        .msg::<pb::ReceiveMailNotice>()
        .mail
        .unwrap();
    let claimed: pb::OperateMailsRsp = ask(
        &mut c,
        &pb::OperateMailsReq {
            operate_type: pb::MailOperateType::Claim as i32,
            mail_id: mail.mail_id,
        },
    )
    .await;
    assert_eq!(claimed.status, Status::Ok as i32);

    c.send(&pb::ItemUseReq {
        item_id: PASS_CARD,
        num: 1,
        ..Default::default()
    })
    .await;
    let got = until(&mut c, "ItemUseRsp").await;
    let r: pb::ItemUseRsp = got.last().unwrap().msg();
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(amounts(&r.items), [(STARSTONE, 100)]);
    let mut after = vec![];
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        after.push(f);
    }
    assert!(info(&after).has_buy, "the notice after the reply");
    let pack: pb::PackNotice = (got.iter().chain(&after))
        .rfind(|f| f.name == "PackNotice")
        .expect("the bag")
        .msg();
    assert_eq!(
        crate::common::held_in(&pack, PASS_CARD),
        1,
        "one card spent"
    );

    let r = level_claim(&mut c, id, 0, false).await;
    assert_eq!(r.status, Status::Ok as i32);
    let both: Vec<(u32, i64)> = [1, 2]
        .iter()
        .flat_map(|l| p.levels[l].paid.clone())
        .collect();
    assert_eq!(
        amounts(&r.rewards),
        sorted(&both),
        "levels 1 and 2's paid rewards"
    );
    let again = use_card(&mut c).await;
    assert_eq!(again.status, Status::BattlePassHasBuy as i32);
    assert!(c.silent(300).await, "nothing spent");

    let (_c, frames) = login(srv.gate, player, token).await;
    assert!(info(&frames).has_buy, "kept");
    assert_eq!(crate::common::held(&frames, PASS_CARD), 1);

    let (mut none, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        use_card(&mut none).await.status,
        Status::ItemNotEnough as i32
    );
    let (_c, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert!(!info(&frames).has_buy);
}

/// A new game day starts the daily quests again and empties their claimed list; a new week the
/// weekly ones, with the week's EXP back to 0 (Monday's reset); the season's stay. A
/// quest held from another pass starts afresh.
#[tokio::test]
async fn days_and_weeks_start_the_quests_again() {
    const RECRUIT_20: u32 = 80_200_501;
    let id = pass().activity;
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        stored(
            db,
            pid,
            pb::PlayerActivityBattlePass {
                activity_id: id,
                level: 1,
                total_exp: 1_400,
                week_exp: 1_400,
                current_exp: 400,
                daily_achieve_reward_lst: vec![DAILY_LOGIN],
                weekly_achieve_reward_lst: vec![EMOJI_3],
                season_achieve_reward_lst: vec![RECRUIT_10],
                ..Default::default()
            },
        );
        db.put_counter(pid, "battle_pass_day", game_day() - 7)
            .unwrap();
        db.put_counter(pid, "battle_pass_week", 0).unwrap();
        claimed_quest(db, pid, NOVEMBER, RECRUIT_20); // Last month's
    })
    .await;
    let (mut c, notices) = login(srv.gate, &players[0].0, &players[0].1).await;
    let st = info(&notices);
    assert_eq!(
        (st.level, st.total_exp, st.week_exp, st.current_exp),
        (1, 1_400, 0, 400),
        "the week's EXP back to 0"
    );
    assert!(st.daily_achieve_reward_lst.is_empty() && st.weekly_achieve_reward_lst.is_empty());
    assert_eq!(
        st.season_achieve_reward_lst,
        [RECRUIT_10],
        "the season's kept"
    );
    let m = moved(&mut c).await;
    let again: Vec<u32> = (pass().quests.iter())
        .filter(|(a, q)| q.every != Every::Season || **a == RECRUIT_20)
        .map(|(a, _)| *a)
        .collect();
    assert_eq!(m.keys().copied().collect::<Vec<_>>(), again);
    assert!(m.values().all(|v| *v == (0, IN_PROGRESS)));
}

/// The weekly "Send any emoji 3 times" counts chat expressions; a claimed daily wishing task
/// counts for "Complete 2 Wish Quests".
#[tokio::test]
async fn pass_quests_count() {
    const WISH_EMOJI: u32 = 522_001; // A daily wishing task: a chat expression
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        no_pass_quests(db, pid);
        daily_tasks(db, pid, &[WISH_EMOJI]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    moved(&mut c).await;
    let r: pb::SendChatMsgRsp = ask(
        &mut c,
        &pb::SendChatMsgReq {
            expression: 102,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(EMOJI_3, (1, IN_PROGRESS))])
    );
    let r: pb::ClaimQuestRewardRsp = ask(
        &mut c,
        &pb::ClaimQuestRewardReq {
            quest_id: WISH_EMOJI,
            quest_type: pb::EQuestType::RandomEventQuest as i32,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(WISHES_2, (1, IN_PROGRESS))])
    );
}

/// The season's "Dismantle Weapons 50 times" counts every weapon dismantled, armor not.
#[tokio::test]
async fn dismantling_weapons_counts_for_the_season() {
    let conditions = &game_data().battle_passes.conditions;
    let dismantle_50 = *(pass().quests.keys())
        .find(|a| conditions.get(a).is_some_and(|c| c.kind == 150))
        .expect("the running pass's dismantling quest");
    assert_eq!(conditions[&dismantle_50].count, 50);
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        no_pass_quests(db, pid);
        for (item, instance) in [(1_000_001, 900), (1_000_001, 901), (2_111_001, 902)] {
            let tag = if item < 2_000_000 {
                pb::EBagItemTag::Weapon
            } else {
                pb::EBagItemTag::Armor
            };
            let kind = if tag == pb::EBagItemTag::Weapon {
                pb::item_info::Item::Weapon(pb::WeaponInstance {
                    weapon_id: item,
                    instance_id: instance,
                    level: 1,
                    property_index: 1,
                    ..Default::default()
                })
            } else {
                pb::item_info::Item::Armor(pb::ArmorInstance {
                    armor_id: item,
                    instance_id: instance,
                    level: 1,
                    property_index: 1,
                    ..Default::default()
                })
            };
            let info = pb::ItemInfo {
                item_id: item,
                item_tag: tag as i32,
                item: Some(kind),
                ..Default::default()
            };
            db.add_item(pid, item, tag as i32, &info.encode_to_vec(), instance, 1)
                .unwrap();
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    moved(&mut c).await;
    let req = pb::EquipDisassembleReq {
        weapon_ids: vec![900, 901],
        armor_ids: vec![902],
    };
    let r: pb::EquipDisassembleRsp = ask(&mut c, &req).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await.get(&dismantle_50),
        Some(&(2, IN_PROGRESS)),
        "the two weapons"
    );
}
