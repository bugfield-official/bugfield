//! The game's event carousel (game::carousel): which events a player's game shows in its
//! main-screen banner, and which anyone sees, at chosen moments of the real tables.

use bugfield::game::PlayerState;
use bugfield::game::carousel::{EXCLUDED, KINDS, banners};
use bugfield::proto::pb;
use bugfield::store::{Db, System};
use prost::Message;

use crate::common::{claimed_quest, game_data, give, insert_named_player};

/// 2026-12-10 12:00 server time (UTC+8): the beginner sign-in (2001), the welcome gift
/// (2003), Daily Dessert (4008), the beginner event quests (1001), two turntables
/// (260815010-11) and a dated sign-in (260830106) run; the month's battle pass runs too, but
/// is no banner type. Of the operating events, the pass's page and a Recruitment banner's run.
const NOW: i64 = 1_796_875_200;
/// Turntable 260815010 runs from 2026-12-03 00:00:00 to 2026-12-30 23:59:59 server time.
const TURNTABLE: u32 = 260_815_010;
const TURNTABLE_OPENS: i64 = 1_796_227_200;
const TURNTABLE_CLOSES: i64 = 1_798_646_399;
/// The page of Xi's Recruitment banner runs from 2026-12-03 00:00:00 to 2026-12-23 23:59:59
/// server time; Gazetter's follows.
const XI_PAGE: u32 = 260_730_030;
const XI_PAGE_OPENS: i64 = 1_796_227_200;
const XI_PAGE_CLOSES: i64 = 1_798_041_599;
const GAZETTER_PAGE: u32 = 260_730_031;
const BEGINNER_SIGN_IN: u32 = 2001;
const DAILY_DESSERT: u32 = 4008;
const BEGINNER_QUESTS: u32 = 1001;

/// What the banner shows at NOW for anyone, in the order of the game's Event page (Activity
/// Index: 1, 3, 4, 4, 5, 305, 400, 401, 1400).
const RUNNING: [u32; 9] = [
    260730030, 260830106, 260815010, 260815011, 260628095, 4008, 1001, 2001, 2003,
];

fn ids(list: &[bugfield::game::carousel::Banner]) -> Vec<u32> {
    list.iter().map(|b| b.activity).collect()
}

/// A player in a fresh database, `prepare`d, as the server loads them.
fn player(prepare: impl FnOnce(&Db, u32)) -> PlayerState {
    let db = Db::open_in_memory().unwrap();
    let row = insert_named_player(&db, "captain");
    prepare(&db, row.player_id);
    let data = db.load_player_data(row.player_id).unwrap();
    PlayerState::load(row, data).unwrap()
}

/// A player who has opened the Events feature (the banner's own unlock).
fn opened(db: &Db, pid: u32) {
    let item = (game_data().items)
        .unlock_item(pb::EUnlockFunctionType::Activity)
        .expect("the Events feature has an unlock item");
    give(db, pid, item, 1);
}

fn sign_in_claimed(db: &Db, pid: u32, activity: u32, days: &[u32]) {
    let st = pb::PlayerActivitySignIn {
        activity_id: activity,
        login_day: 30,
        reward_id: days.iter().fold(0, |mask, d| mask | 1 << d),
        ..Default::default()
    };
    db.put_record(
        pid,
        System::Activities,
        1,
        activity.into(),
        &st.encode_to_vec(),
    )
    .unwrap();
}

fn event_quests_claimed(db: &Db, pid: u32, achieves: &[u32], steps: &[u32]) {
    let st = pb::PlayerActivityQuest {
        activity_id: BEGINNER_QUESTS,
        reward_achieve: achieves.to_vec(),
        progress_reward: steps.iter().fold(0, |mask, i| mask | 1 << i),
        ..Default::default()
    };
    db.put_record(
        pid,
        System::Activities,
        0,
        BEGINNER_QUESTS.into(),
        &st.encode_to_vec(),
    )
    .unwrap();
}

fn all_days(activity: u32) -> Vec<u32> {
    let s = (game_data().sign_ins.list.iter()).find(|s| s.activity == activity);
    s.unwrap().days.keys().copied().collect()
}

fn beginner_quests() -> (Vec<u32>, Vec<u32>) {
    let e = (game_data().activity_quests.list.iter()).find(|e| e.activity == BEGINNER_QUESTS);
    let e = e.unwrap();
    (
        e.quests.keys().copied().collect(),
        e.steps.keys().copied().collect(),
    )
}

fn dessert_prizes() -> Vec<u32> {
    let e = (game_data().regular_events.list.iter()).find(|e| e.activity == DAILY_DESSERT);
    e.unwrap().daily.iter().map(|p| p.achieve).collect()
}

/// Logged out: every running event of a banner type, in the Event page's order.
#[test]
fn anyone_sees_the_running_events_in_the_event_pages_order() {
    let shown = banners(game_data(), None, NOW);
    assert_eq!(ids(&shown), RUNNING);
    let order: Vec<usize> = (shown.iter())
        .map(|b| (game_data().carousel.events.iter()).position(|e| e.activity == b.activity))
        .map(Option::unwrap)
        .collect();
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "the list's order: {order:?}"
    );
    for b in &shown {
        let e = (game_data().carousel.events.iter()).find(|e| e.activity == b.activity);
        let kind = e.unwrap().kind;
        assert!(KINDS.contains(&kind), "{} is type {kind}", b.activity);
        assert!(!EXCLUDED.contains(&b.activity));
    }
}

/// Each banner carries the event's English name and its times as the tables give them.
#[test]
fn a_banner_names_its_event_and_its_times() {
    let shown = banners(game_data(), None, NOW);
    let by = |id: u32| shown.iter().find(|b| b.activity == id).unwrap().clone();
    let dessert = by(DAILY_DESSERT);
    assert_eq!(dessert.name, "Daily Dessert");
    assert_eq!((dessert.opens, dessert.closes), (None, None), "always on");
    let turntable = by(TURNTABLE);
    assert_eq!(turntable.name, "Meteor Gacha");
    assert_eq!(
        (turntable.opens, turntable.closes),
        (Some(TURNTABLE_OPENS), Some(TURNTABLE_CLOSES))
    );
    let page = by(XI_PAGE);
    assert_eq!(page.name, "「Divine Calculator」Xi");
    assert_eq!(
        (page.opens, page.closes),
        (Some(XI_PAGE_OPENS), Some(XI_PAGE_CLOSES))
    );
    assert_eq!(by(BEGINNER_SIGN_IN).name, "Newcomer Check-in");
}

/// An event shows from its first second to its last, not a second outside.
#[test]
fn an_event_shows_from_its_start_to_its_end() {
    for (at, shown) in [
        (TURNTABLE_OPENS - 1, false),
        (TURNTABLE_OPENS, true),
        (TURNTABLE_CLOSES, true),
        (TURNTABLE_CLOSES + 1, false),
    ] {
        let list = ids(&banners(game_data(), None, at));
        assert_eq!(list.contains(&TURNTABLE), shown, "at {at}");
    }
}

/// The month's battle pass runs, but a battle pass is no banner type.
#[test]
fn a_battle_pass_is_no_banner() {
    let data = game_data();
    let pass = data.battle_passes.running(NOW).expect("a pass runs at NOW");
    let list = ids(&banners(data, None, NOW));
    assert!(!list.contains(&pass.activity));
}

/// The game opens an operating event by itself, from its first second in the table to its last,
/// for anyone and for a player alike.
#[test]
fn an_operating_event_shows_by_its_own_times() {
    let data = game_data();
    let someone = player(opened);
    let operating: Vec<_> = (data.carousel.events.iter())
        .filter(|e| e.kind == 5 && !EXCLUDED.contains(&e.activity))
        .map(|e| (e.activity, e.opens.unwrap(), e.closes.unwrap()))
        .collect();
    assert!(!operating.is_empty());
    for (activity, opens, closes) in operating {
        for (at, shown) in [
            (opens - 1, false),
            (opens, true),
            (closes, true),
            (closes + 1, false),
        ] {
            for p in [None, Some(&someone)] {
                let list = ids(&banners(data, p, at));
                assert_eq!(list.contains(&activity), shown, "{activity} at {at}");
            }
        }
    }
}

/// A Recruitment banner's page gives way to the next one's within a second.
#[test]
fn one_recruitment_page_follows_the_other() {
    for (at, shown, hidden) in [
        (XI_PAGE_CLOSES, XI_PAGE, GAZETTER_PAGE),
        (XI_PAGE_CLOSES + 1, GAZETTER_PAGE, XI_PAGE),
    ] {
        let list = ids(&banners(game_data(), None, at));
        assert!(list.contains(&shown), "{shown} at {at}");
        assert!(!list.contains(&hidden), "{hidden} at {at}");
    }
}

/// A player sees nothing until they open the Events feature, then the running events.
#[test]
fn a_player_sees_the_banner_once_events_are_opened() {
    let before = player(|_, _| {});
    assert!(banners(game_data(), Some(&before), NOW).is_empty());
    let after = player(opened);
    assert_eq!(ids(&banners(game_data(), Some(&after), NOW)), RUNNING);
}

/// A sign-in leaves the player's banner once every day is claimed, not before; anyone still
/// sees it.
#[test]
fn a_sign_in_leaves_once_every_day_is_claimed() {
    let days = all_days(BEGINNER_SIGN_IN);
    let all_but_last = player(|db, pid| {
        opened(db, pid);
        sign_in_claimed(db, pid, BEGINNER_SIGN_IN, &days[..days.len() - 1]);
    });
    assert!(ids(&banners(game_data(), Some(&all_but_last), NOW)).contains(&BEGINNER_SIGN_IN));
    let every_day = player(|db, pid| {
        opened(db, pid);
        sign_in_claimed(db, pid, BEGINNER_SIGN_IN, &days);
    });
    let list = ids(&banners(game_data(), Some(&every_day), NOW));
    assert!(!list.contains(&BEGINNER_SIGN_IN));
    assert_eq!(list.len(), RUNNING.len() - 1, "only that one: {list:?}");
    assert!(ids(&banners(game_data(), None, NOW)).contains(&BEGINNER_SIGN_IN));
}

/// Event quests leave once every quest and every progress step is claimed; all quests with a
/// step left, or all steps with a quest left, keep them.
#[test]
fn event_quests_leave_once_every_quest_and_step_is_claimed() {
    let (quests, steps) = beginner_quests();
    for (achieves, claimed_steps, shown) in [
        (&quests[..], &steps[..], false),
        (&quests[..], &steps[..steps.len() - 1], true),
        (&quests[..quests.len() - 1], &steps[..], true),
        (&[][..], &[][..], true),
    ] {
        let p = player(|db, pid| {
            opened(db, pid);
            event_quests_claimed(db, pid, achieves, claimed_steps);
        });
        let list = ids(&banners(game_data(), Some(&p), NOW));
        assert_eq!(
            list.contains(&BEGINNER_QUESTS),
            shown,
            "{} quests, {} steps claimed",
            achieves.len(),
            claimed_steps.len()
        );
    }
}

/// A regular event leaves once its prizes are claimed (the next day offers them again), not
/// while one waits.
#[test]
fn a_regular_event_leaves_once_its_prizes_are_claimed() {
    let prizes = dessert_prizes();
    assert!(!prizes.is_empty());
    let waiting = player(opened);
    assert!(ids(&banners(game_data(), Some(&waiting), NOW)).contains(&DAILY_DESSERT));
    let claimed = player(|db, pid| {
        opened(db, pid);
        for &achieve in &prizes {
            claimed_quest(db, pid, DAILY_DESSERT, achieve);
        }
    });
    assert!(!ids(&banners(game_data(), Some(&claimed), NOW)).contains(&DAILY_DESSERT));
}

/// Turntables stay until their end whatever the player drew.
#[test]
fn a_turntable_stays_until_its_end() {
    let p = player(opened);
    assert!(ids(&banners(game_data(), Some(&p), NOW)).contains(&TURNTABLE));
    assert!(!ids(&banners(game_data(), Some(&p), TURNTABLE_CLOSES + 1)).contains(&TURNTABLE));
}
