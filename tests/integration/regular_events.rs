//! Regular events (game::regular_events), on the tables' own: 4008 Daily Dessert (always on, one
//! daily prize for logging in) and 4001 (closed since 2025-11): the prize's quest, the login's
//! notices, the claim and its reply.

use std::time::Duration;

use bugfield::gamedata::regular_events::Prize;
use bugfield::log::unix_now;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, EVENT_QUEST, Frame, game_data, game_day, held, login_main, next_named, prize_quest,
    reply_named, server_with,
};

use pb::QuestStatus::{Completed, Finish};

const DAILY_DESSERT: u32 = 4008;
/// Daily Dessert's one prize.
const PRIZE: u32 = 80_400_801;
/// A regular event with a login prize that closed (2025-11-19).
const CLOSED: u32 = 4001;
const DAILY_POOL: u32 = 1;
/// The Quest records kind for quests imported as they were and kept no other way.
const LOOSE: i64 = 1;

fn prize() -> &'static Prize {
    let e = game_data().regular_events.get(DAILY_DESSERT).unwrap();
    e.daily_prize(PRIZE).unwrap()
}

fn closed_prize() -> u32 {
    game_data().regular_events.get(CLOSED).unwrap().daily[0].achieve
}

/// The prize's quest stored in this status (None: the player never had it).
fn prize_stored(db: &Db, pid: u32, status: Option<pb::QuestStatus>) {
    match status {
        Some(s) => {
            let q = prize_quest(DAILY_DESSERT, PRIZE, s);
            db.put_record(
                pid,
                System::Quests,
                EVENT_QUEST,
                PRIZE.into(),
                &q.encode_to_vec(),
            )
            .unwrap();
        }
        None => db
            .delete_record(pid, System::Quests, EVENT_QUEST, PRIZE.into())
            .unwrap(),
    }
}

/// The player's login last counted `days` game days ago.
fn last_day(db: &Db, pid: u32, days: i64) {
    db.put_counter(pid, "sign_in_day", game_day() - days)
        .unwrap();
}

fn notices(frames: &[Frame]) -> Vec<pb::ActivityRegularDataNotice> {
    (frames.iter())
        .filter(|f| f.name == "ActivityRegularDataNotice")
        .map(|f| f.msg())
        .collect()
}

fn of(n: &pb::ActivityRegularDataNotice, activity: u32) -> Option<pb::PlayerActivityRegular> {
    n.info.iter().find(|i| i.activity_id == activity).cloned()
}

/// Daily Dessert's prize as a notice shows it: claimed or not.
fn shown(n: &pb::ActivityRegularDataNotice) -> Vec<(u32, bool)> {
    (of(n, DAILY_DESSERT)
        .expect("Daily Dessert listed")
        .daily_achieve
        .iter())
    .map(|a| (a.achieve_id, a.is_reward))
    .collect()
}

/// The quests with condition `achieve` in a list.
fn quests_of(list: &[pb::Quest], achieve: u32) -> Vec<pb::Quest> {
    (list.iter())
        .filter(|q| q.conditions.iter().any(|c| c.condition_id == achieve))
        .cloned()
        .collect()
}

fn main_quests(main: &pb::PlayerMainDataRsp) -> &[pb::Quest] {
    &main.quest_detail.as_ref().unwrap().quests
}

/// Every QuestNotice among these frames, its quests.
fn noticed(frames: &[Frame]) -> Vec<pb::Quest> {
    (frames.iter())
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .collect()
}

/// What the server sends until it is quiet for `ms` milliseconds.
async fn drain(c: &mut Client, ms: u64) -> Vec<Frame> {
    let mut frames = Vec::new();
    while let Some(f) = c.try_recv(Duration::from_millis(ms)).await {
        frames.push(f);
    }
    frames
}

async fn claim(
    c: &mut Client,
    activity_id: u32,
    param: u32,
    pool_type: u32,
) -> pb::ActivityRegularRewardRsp {
    let req = pb::ActivityRegularRewardReq {
        activity_id,
        param,
        pool_type,
    };
    c.send(&req).await;
    reply_named(c, "ActivityRegularRewardRsp").await.msg()
}

async fn claim_prize(c: &mut Client) -> pb::ActivityRegularRewardRsp {
    claim(c, DAILY_DESSERT, PRIZE, DAILY_POOL).await
}

fn items(r: &pb::ActivityRegularRewardRsp) -> Vec<(u32, i64)> {
    (r.rewards.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => (i.item_id, b.num),
            _ => (i.item_id, 1),
        })
        .collect()
}

#[test]
fn the_tables_regular_events() {
    let events = &game_data().regular_events;
    let dessert = events.get(DAILY_DESSERT).unwrap();
    assert_eq!((dessert.opens, dessert.closes), (None, None), "always on");
    assert_eq!(
        dessert.daily,
        [Prize {
            achieve: PRIZE,
            items: vec![(170, 6), (180, 6), (191, 2)],
        }],
        "energy x6, vitality x6, exp books x2"
    );
    let closed = events.get(CLOSED).unwrap();
    assert!(closed.closes.is_some_and(|t| t < unix_now()));
    assert_eq!(closed.daily.len(), 1, "its login prize");
    // Daily prizes of another kind (4007: kind 84) and events without daily prizes (4002,
    // 5071: event pools only) are not built: not listed.
    for id in [4007, 4002, 5071] {
        assert!(events.get(id).is_none(), "{id}");
    }
    let running: Vec<u32> = events.open_at(unix_now()).map(|e| e.activity).collect();
    assert_eq!(running, [DAILY_DESSERT], "the one running now");
}

/// The first login of a game day after yesterday's claim: the main data lists the prize's quest
/// Finished, the login's notice shows it claimed; the day's notice (before the sign-ins') shows
/// it unclaimed, and the day's QuestNotice has its quest Completed: then it can be claimed.
#[tokio::test]
async fn a_new_day_offers_the_prize_again() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        last_day(db, pid, 1);
        prize_stored(db, pid, Some(Finish));
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, main, frames) = login_main(srv.gate, p, token).await;
    assert_eq!(
        quests_of(main_quests(&main), PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Finish)],
        "yesterday's claim in the main data"
    );
    let login = notices(&frames);
    assert_eq!(login.len(), 1, "one in the login's notices");
    assert_eq!(shown(&login[0]), [(PRIZE, true)], "yesterday's claim");
    let dessert = of(&login[0], DAILY_DESSERT).unwrap();
    assert_eq!(
        (dessert.open_time, dessert.close_time),
        (0, 0),
        "always on: no dates"
    );
    assert_eq!(login[0].info.len(), 1, "running events only");

    let day = next_named(&mut c, "ActivityRegularDataNotice").await;
    assert_eq!(shown(&day.msg()), [(PRIZE, false)]);
    let next = c.recv_one().await;
    assert_eq!(next.name, "ActivitySignInDataNotice", "then the sign-ins");
    let rest = drain(&mut c, 300).await;
    assert_eq!(
        quests_of(&noticed(&rest), PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Completed)],
        "offered in the day's QuestNotice, once"
    );

    let r = claim_prize(&mut c).await;
    assert_eq!(r.status, Status::Ok as i32, "today's prize");
    assert_eq!(items(&r), prize().items);
}

/// A player who never had the prize (new, or never offered it yet) is offered it at the first
/// login of a day, and only for the events running: a closed event's prize gets no quest.
#[tokio::test]
async fn a_first_login_day_offers_the_prize() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        last_day(db, pid, 30);
        prize_stored(db, pid, None);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, main, frames) = login_main(srv.gate, p, token).await;
    assert!(quests_of(main_quests(&main), PRIZE).is_empty());
    assert_eq!(shown(&notices(&frames)[0]), [(PRIZE, false)]);
    let day = next_named(&mut c, "QuestNotice")
        .await
        .msg::<pb::QuestNotice>();
    assert_eq!(
        quests_of(&day.quests, PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Completed)]
    );
    assert!(
        quests_of(&day.quests, closed_prize()).is_empty(),
        "a closed event's prize is not offered"
    );
    assert_eq!(claim_prize(&mut c).await.status, Status::Ok as i32);

    drop(c);
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    assert!(
        quests_of(main_quests(&main), closed_prize()).is_empty(),
        "nor kept"
    );
}

/// A claim: {param, poolType, rewards}, the quest Finished with no notice after; once a day.
/// The items reach the bag once, and the claim is kept: another login the same day lists the
/// quest Finished, shows the prize claimed and offers nothing new.
#[tokio::test]
async fn the_prize_is_claimed_once_a_day() {
    let (srv, players) = server_with(&["me"], |_, _| {}).await;
    let (p, token) = &players[0];
    let (mut c, _, frames) = login_main(srv.gate, p, token).await;
    assert_eq!(
        shown(&notices(&frames)[0]),
        [(PRIZE, false)],
        "offered, not claimed"
    );
    let before: Vec<i64> = (prize().items.iter())
        .map(|(i, _)| held(&frames, *i))
        .collect();

    let r = claim_prize(&mut c).await;
    assert_eq!(
        (r.status, r.param, r.pool_type),
        (Status::Ok as i32, PRIZE, DAILY_POOL)
    );
    assert_eq!(items(&r), prize().items);
    let after = drain(&mut c, 300).await;
    assert!(
        quests_of(&noticed(&after), PRIZE).is_empty(),
        "no QuestNotice of the claimed prize"
    );
    let again = claim_prize(&mut c).await;
    assert_eq!(again.status, Status::RepeatGetReward as i32);
    assert!(again.rewards.is_empty());

    drop(c);
    let (mut c, main, frames) = login_main(srv.gate, p, token).await;
    assert_eq!(
        quests_of(main_quests(&main), PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Finish)],
        "kept Finished"
    );
    assert_eq!(shown(&notices(&frames)[0]), [(PRIZE, true)], "kept");
    for ((item, n), was) in prize().items.iter().zip(before) {
        assert_eq!(held(&frames, *item), was + n, "item {item}: once");
    }
    assert!(c.silent(300).await, "the same day: no day notice");
    assert_eq!(
        claim_prize(&mut c).await.status,
        Status::RepeatGetReward as i32
    );
}

/// Logging in again the same day before claiming: the quest stays Completed (main data), the
/// prize unclaimed, nothing offered twice; the claim still works.
#[tokio::test]
async fn the_offer_waits_across_logins() {
    let (srv, players) = server_with(&["me"], |db, ps| last_day(db, ps[0].player_id, 1)).await;
    let (p, token) = &players[0];
    let (c, _, _) = login_main(srv.gate, p, token).await;
    drop(c);
    let (mut c, main, frames) = login_main(srv.gate, p, token).await;
    assert_eq!(
        quests_of(main_quests(&main), PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Completed)]
    );
    assert_eq!(shown(&notices(&frames)[0]), [(PRIZE, false)]);
    assert!(
        c.silent(300).await,
        "the day was counted at the first login"
    );
    assert_eq!(claim_prize(&mut c).await.status, Status::Ok as i32);
}

/// Claims that can't be made: an event not running (closed, unknown, none named) is
/// Activity_Close; a pool other than the daily one, or a prize the event lacks, is FAIL. None of
/// them gives anything or uses up the day's prize.
#[tokio::test]
async fn refusals() {
    let (srv, players) = server_with(&["me"], |_, _| {}).await;
    let (p, token) = &players[0];
    let (mut c, _, frames) = login_main(srv.gate, p, token).await;
    assert!(
        of(&notices(&frames)[0], CLOSED).is_none(),
        "a closed event is not shown"
    );

    for activity in [CLOSED, 0, 999_999, 4007] {
        let r = claim(&mut c, activity, PRIZE, DAILY_POOL).await;
        assert_eq!(r.status, Status::ActivityClose as i32, "event {activity}");
    }
    assert_eq!(
        claim(&mut c, CLOSED, closed_prize(), DAILY_POOL)
            .await
            .status,
        Status::ActivityClose as i32,
        "its own prize either"
    );
    for pool in [0, 2, 3] {
        let r = claim(&mut c, DAILY_DESSERT, PRIZE, pool).await;
        assert_eq!(r.status, Status::Fail as i32, "pool type {pool}");
    }
    for achieve in [0, closed_prize(), PRIZE + 1] {
        let r = claim(&mut c, DAILY_DESSERT, achieve, DAILY_POOL).await;
        assert_eq!(r.status, Status::Fail as i32, "prize {achieve}");
        assert!(r.rewards.is_empty());
    }

    let r = claim_prize(&mut c).await;
    assert_eq!(
        r.status,
        Status::Ok as i32,
        "still there after the refusals"
    );
    drop(c);
    let (_c, _, after) = login_main(srv.gate, p, token).await;
    for (item, n) in &prize().items {
        assert_eq!(held(&after, *item), held(&frames, *item) + n, "item {item}");
    }
}

/// A prize whose quest the player lacks while the day is already counted (no login day since):
/// Quest_Not_Finish, nothing given, no quest made.
#[tokio::test]
async fn a_prize_not_offered_is_refused() {
    let (srv, players) =
        server_with(&["me"], |db, ps| prize_stored(db, ps[0].player_id, None)).await;
    let (p, token) = &players[0];
    let (mut c, _, frames) = login_main(srv.gate, p, token).await;
    assert_eq!(shown(&notices(&frames)[0]), [(PRIZE, false)]);
    let r = claim_prize(&mut c).await;
    assert_eq!(r.status, Status::QuestNotFinish as i32);
    assert!(r.rewards.is_empty());
    drop(c);
    let (_c, main, after) = login_main(srv.gate, p, token).await;
    assert!(quests_of(main_quests(&main), PRIZE).is_empty());
    for (item, _) in &prize().items {
        assert_eq!(held(&after, *item), held(&frames, *item), "item {item}");
    }
}

/// An imported copy of the prize's quest (left Finished) is listed only while the server keeps
/// none of its own: then the main data has one quest per event condition, the server's.
/// Imported quests the server keeps no other way (another event's, a quest of no event) are
/// still listed.
#[tokio::test]
async fn an_imported_copy_gives_way_to_the_prize_quest() {
    const OTHER_EVENT: u32 = 3004;
    const OTHER_CONDITION: u32 = 30_040_001;
    const OLD_QUEST: u32 = 999_001;
    let other = pb::Quest {
        conditions: vec![pb::Condition {
            condition_id: OTHER_CONDITION,
            progress: 1,
            status: Completed as i32,
        }],
        status: Completed as i32,
        bonus_times: 1,
        activity_id: OTHER_EVENT,
        ..Default::default()
    };
    let old = pb::Quest {
        quest_id: OLD_QUEST,
        status: Finish as i32,
        ..Default::default()
    };
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        last_day(db, pid, 1);
        prize_stored(db, pid, None);
        let copy = prize_quest(DAILY_DESSERT, PRIZE, Finish);
        for (id, q) in [(PRIZE, &copy), (OTHER_CONDITION, &other), (OLD_QUEST, &old)] {
            db.put_record(pid, System::Quests, LOOSE, id.into(), &q.encode_to_vec())
                .unwrap();
        }
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(
        quests_of(main_quests(&main), PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Finish)],
        "the imported copy while the server has none"
    );
    let day = next_named(&mut c, "QuestNotice")
        .await
        .msg::<pb::QuestNotice>();
    assert_eq!(
        quests_of(&day.quests, PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Completed)]
    );
    assert_eq!(claim_prize(&mut c).await.status, Status::Ok as i32);

    drop(c);
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    let listed = main_quests(&main);
    assert_eq!(
        quests_of(listed, PRIZE),
        [prize_quest(DAILY_DESSERT, PRIZE, Finish)],
        "one: the server's"
    );
    assert_eq!(quests_of(listed, OTHER_CONDITION), [other]);
    let olds: Vec<&pb::Quest> = listed.iter().filter(|q| q.quest_id == OLD_QUEST).collect();
    assert_eq!(olds, [&old]);
}
