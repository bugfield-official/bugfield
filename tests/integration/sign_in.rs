//! Sign-ins (game::sign_in), on the tables' own sign-ins: 2001 (the new player's 7 days, always
//! on; day 7 a character), 2003 (the welcome gift, always on, day 1 only) and a dated one running
//! now: claims, refusals, the claimed days as bits.

use std::sync::Arc;

use bugfield::gamedata::GameData;
use bugfield::gamedata::sign_in::SignIn;
use bugfield::log::unix_now;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, Frame, data_dir, game_data, game_day, game_day_start, login_main, next_named,
    server_on_data, server_with, settings,
};

const BEGINNER: u32 = 2001;
const WELCOME: u32 = 2003;
/// Day 7 of BEGINNER.
const CHARACTER: u32 = 401_001;
const STARDUST: u32 = 111;
const SKIN_COUPON: u32 = 107;
/// Bugfield's own seven days.
const NOT_OVER_YET: u32 = 2101;
/// The Activities records kind for sign-ins.
const SIGN_IN: i64 = 1;

/// A dated sign-in running now (the tables date them until 2027).
fn dated() -> &'static SignIn {
    (game_data().sign_ins.open_at(unix_now()))
        .find(|s| s.opens.is_some())
        .expect("a dated sign-in running now")
}

/// The player's stored state in a sign-in.
fn stored(db: &Db, pid: u32, activity: u32, login_day: u32, claimed: &[u32], init_time: i64) {
    let st = pb::PlayerActivitySignIn {
        activity_id: activity,
        login_day,
        reward_id: claimed.iter().map(|d| 1 << d).sum(),
        init_time,
        ..Default::default()
    };
    db.put_record(
        pid,
        System::Activities,
        SIGN_IN,
        activity.into(),
        &st.encode_to_vec(),
    )
    .unwrap();
}

/// The last game day whose login the sign-ins counted.
fn counted(db: &Db, pid: u32, day: i64) {
    db.put_counter(pid, "sign_in_day", day).unwrap();
}

fn of(n: &pb::ActivitySignInDataNotice, activity: u32) -> Option<pb::PlayerActivitySignIn> {
    n.info.iter().find(|i| i.activity_id == activity).cloned()
}

fn sign_in_notices(frames: &[Frame]) -> Vec<pb::ActivitySignInDataNotice> {
    (frames.iter())
        .filter(|f| f.name == "ActivitySignInDataNotice")
        .map(|f| f.msg())
        .collect()
}

async fn claim(c: &mut Client, activity_id: u32, day: u32) -> pb::ActivitySignInRsp {
    c.send(&pb::ActivitySignInReq { activity_id, day }).await;
    next_named(c, "ActivitySignInRsp").await.msg()
}

fn items(r: &pb::ActivitySignInRsp) -> Vec<(u32, i64)> {
    (r.rewards.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => (i.item_id, b.num),
            _ => (i.item_id, 1),
        })
        .collect()
}

#[test]
fn the_tables_sign_ins() {
    let s = &game_data().sign_ins;
    let beginner = s.get(BEGINNER).unwrap();
    assert_eq!((beginner.opens, beginner.closes), (None, None), "always on");
    assert_eq!(
        beginner.days.keys().copied().collect::<Vec<_>>(),
        (1..=7).collect::<Vec<_>>()
    );
    assert_eq!(beginner.days[&7], [(CHARACTER, 1)]);
    let welcome = s.get(WELCOME).unwrap();
    assert_eq!(welcome.days.keys().copied().collect::<Vec<_>>(), [1]);
    assert!(welcome.days[&1].contains(&(9_004, 1)), "head item 9004");
    assert!(dated().closes.is_some());
}

/// Not Over Yet runs with Christmas: an emote on days 1, 5 and 7, a wallpaper on day 3 and
/// Rhombites, more each time, between them.
#[test]
fn not_over_yet_gives_these_seven_days() {
    let data = game_data();
    let event = data.sign_ins.get(NOT_OVER_YET).unwrap();
    let (from, to) = (event.opens.unwrap(), event.closes.unwrap());
    assert_eq!(from, 1_797_955_200, "December 23, 2026, midnight");
    assert_eq!(to, 1_800_287_999, "January 18, 2027, its last second");
    let days: Vec<_> = event.days.values().flatten().copied().collect();
    assert_eq!(event.days.len(), 7);
    assert_eq!(
        days,
        [
            (713_305, 1),
            (108, 700),
            (8_306, 1),
            (108, 900),
            (713_901, 1),
            (108, 1_100),
            (713_904, 1),
        ]
    );
}

/// Its emotes are locked until their day is claimed, and usable from then on.
#[tokio::test]
async fn a_sign_ins_emotes_are_usable_once_claimed() {
    /// The day and the action its item unlocks: No No No!, Toast Rush, Sorry, Sorry!
    const EMOTES: [(u32, u32); 3] = [(1, 3_305), (5, 3_901), (7, 30_610)];
    let mut data = GameData::load(&data_dir().join("cfg"), 28_800).unwrap();
    for s in (data.sign_ins.list.iter_mut()).filter(|s| s.activity == NOT_OVER_YET) {
        (s.opens, s.closes) = (Some(unix_now() - 86_400), Some(unix_now() + 86_400));
    }
    let db = Db::open_in_memory().unwrap();
    let (srv, players) = server_on_data(db, &["me"], settings(), Arc::new(data), |db, ps| {
        stored(db, ps[0].player_id, NOT_OVER_YET, 7, &[], unix_now());
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    let used = async |c: &mut Client, action_id: u32| {
        c.send(&pb::SendActionReq { action_id }).await;
        let r: pb::SendActionRsp = next_named(c, "SendActionRsp").await.msg();
        r.status
    };
    for (day, action) in EMOTES {
        let locked = Status::ActionNotUnlock as i32;
        assert_eq!(used(&mut c, action).await, locked, "before day {day}");
        let r = claim(&mut c, NOT_OVER_YET, day).await;
        assert_eq!(r.status, Status::Ok as i32, "day {day}");
        assert_eq!(used(&mut c, action).await, Status::Ok as i32, "day {day}");
    }
}

/// The first login of a game day counts a login day for every running sign-in: the login's
/// notice shows the state before, a second one the state after (day 4, then day 5).
/// Days away don't count; another login the same day counts nothing and sends one notice.
#[tokio::test]
async fn a_login_day_counts_once_a_game_day() {
    let dated = dated();
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        counted(db, pid, game_day() - 9); // Last in nine days ago
        stored(db, pid, BEGINNER, 3, &[1], 1_700_000_000);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, notices) = login_main(srv.gate, p, token).await;
    let before = sign_in_notices(&notices);
    assert_eq!(before.len(), 1, "one in the login's notices");
    let was = of(&before[0], BEGINNER).unwrap();
    assert_eq!(
        (was.login_day, was.reward_id, was.init_time),
        (3, 2, 1_700_000_000)
    );
    assert_eq!(
        (was.open_time, was.close_time),
        (0, 0),
        "always on: no dates"
    );
    assert_eq!(
        of(&before[0], WELCOME).unwrap().login_day,
        0,
        "never counted yet"
    );

    let after: pb::ActivitySignInDataNotice =
        next_named(&mut c, "ActivitySignInDataNotice").await.msg();
    let now = unix_now();
    let beginner = of(&after, BEGINNER).unwrap();
    assert_eq!(
        (beginner.login_day, beginner.reward_id, beginner.init_time),
        (4, 2, 1_700_000_000)
    );
    for id in [WELCOME, dated.activity] {
        let s = of(&after, id).unwrap();
        assert_eq!(s.login_day, 1, "{id}: its first day");
        assert!(
            (now - 5..=now).contains(&s.init_time),
            "{id}: first seen now"
        );
    }
    let d = of(&after, dated.activity).unwrap();
    assert_eq!(
        (d.open_time, d.close_time),
        (dated.opens.unwrap() * 1000, dated.closes.unwrap() * 1000)
    );
    let running = game_data().sign_ins.open_at(now).count();
    assert_eq!(
        after.info.len(),
        running,
        "every running sign-in, no others"
    );

    // Again the same day: one notice, nothing counted.
    drop(c);
    let (mut c, _, notices) = login_main(srv.gate, p, token).await;
    let again = sign_in_notices(&notices);
    assert_eq!(of(&again[0], BEGINNER).unwrap().login_day, 4);
    assert!(c.silent(300).await, "no second notice");
}

/// Claims (a dated sign-in at login day 5: days 1-5 give rewardId 2, 6, 14, 30, 62; days 6 and 7
/// REPEAT_GET_REWARD; welcome gift day 2..7 FAIL; {} FAIL).
#[tokio::test]
async fn claims_by_day_and_their_refusals() {
    let dated = dated();
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        stored(db, pid, dated.activity, 5, &[], 1_700_000_000);
        stored(db, pid, WELCOME, 1, &[1], 1_700_000_000);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;

    for (day, mask) in [(1, 2), (2, 6), (3, 14), (4, 30), (5, 62)] {
        let r = claim(&mut c, dated.activity, day).await;
        assert_eq!(
            (r.status, r.day, r.reward_id),
            (Status::Ok as i32, day, mask),
            "day {day}"
        );
        assert_eq!(items(&r), dated.days[&day], "day {day}'s items");
    }
    for day in [1, 5] {
        let r = claim(&mut c, dated.activity, day).await;
        assert_eq!(
            r.status,
            Status::RepeatGetReward as i32,
            "day {day} claimed"
        );
    }
    for day in [6, 7] {
        let r = claim(&mut c, dated.activity, day).await;
        assert_eq!(
            r.status,
            Status::RepeatGetReward as i32,
            "day {day} not reached"
        );
    }
    assert_eq!(
        claim(&mut c, WELCOME, 1).await.status,
        Status::RepeatGetReward as i32
    );
    for day in 2..=7 {
        assert_eq!(
            claim(&mut c, WELCOME, day).await.status,
            Status::Fail as i32,
            "no day {day}"
        );
    }
    for (activity, day) in [
        (0, 0),
        (dated.activity, 0),
        (dated.activity, 8),
        (999_999, 1),
    ] {
        let r = claim(&mut c, activity, day).await;
        assert_eq!(r.status, Status::Fail as i32, "{activity} day {day}");
    }

    // Kept: a new login shows days 1-5 claimed.
    drop(c);
    let (_c, _, notices) = login_main(srv.gate, p, token).await;
    let n = &sign_in_notices(&notices)[0];
    assert_eq!(of(n, dated.activity).unwrap().reward_id, 62);
}

/// A sign-in that closed is no longer shown and can't be claimed from.
#[tokio::test]
async fn a_closed_sign_in_is_gone() {
    let now = unix_now();
    let closed = (game_data().sign_ins.list.iter())
        .find(|s| s.closes.is_some_and(|t| t < now))
        .expect("a sign-in that closed");
    let (srv, players) = server_with(&["me"], |db, ps| {
        stored(db, ps[0].player_id, closed.activity, 7, &[], 1_700_000_000);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, notices) = login_main(srv.gate, p, token).await;
    assert!(of(&sign_in_notices(&notices)[0], closed.activity).is_none());
    assert_eq!(
        claim(&mut c, closed.activity, 1).await.status,
        Status::Fail as i32
    );
}

/// Day 7 of the new player's sign-in is a character: it joins the player.
#[tokio::test]
async fn the_seventh_day_gives_a_character() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        stored(
            db,
            ps[0].player_id,
            BEGINNER,
            7,
            &[1, 2, 3, 4, 5, 6],
            1_700_000_000,
        );
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    let r = claim(&mut c, BEGINNER, 7).await;
    assert_eq!(
        (r.status, r.reward_id),
        (Status::Ok as i32, 254),
        "all seven: 254"
    );
    let got = r.rewards[0].clone();
    assert_eq!(got.main_item.unwrap().item_id, CHARACTER);
    assert!(
        got.transformed_item.is_empty() && got.extras.is_empty(),
        "new: nothing else"
    );
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(pack.items[0], r.rewards[0], "shown whole to the client");
    drop(c);
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    assert!(
        main.characters
            .iter()
            .any(|ch| ch.character_id == CHARACTER)
    );
}

/// A character the player has already pays as a duplicate pull, without the pull's skin
/// coupons: under 5 stars, 3 Promotion Certificates and 16 stardust (an SSR); at 5 stars, 40
/// stardust.
#[tokio::test]
async fn a_character_already_owned_pays_as_a_duplicate() {
    let cert = game_data().characters[&CHARACTER].repeat_item;
    assert!(game_data().items.quality(CHARACTER) >= 4, "an SSR");
    for (star, transformed, stardust) in [(0, vec![(cert, 3)], 16), (5, vec![], 40)] {
        let (srv, players) = server_with(&["me"], |db, ps| {
            let pid = ps[0].player_id;
            stored(db, pid, BEGINNER, 7, &[1, 2, 3, 4, 5, 6], 1_700_000_000);
            let ch = pb::Character {
                character_id: CHARACTER,
                level: 1,
                star,
                ..Default::default()
            };
            db.put_character(pid, CHARACTER, &ch.encode_to_vec())
                .unwrap();
        })
        .await;
        let (p, token) = &players[0];
        let (mut c, _, _) = login_main(srv.gate, p, token).await;
        let r = claim(&mut c, BEGINNER, 7).await;
        assert_eq!(r.status, Status::Ok as i32, "star {star}");
        let d = &r.rewards[0];
        let count = |items: &[pb::ItemInfo]| -> Vec<(u32, i64)> {
            (items.iter())
                .map(|i| match &i.item {
                    Some(pb::item_info::Item::BaseItem(b)) => (i.item_id, b.num),
                    _ => (i.item_id, 1),
                })
                .collect()
        };
        assert_eq!(d.main_item.as_ref().unwrap().item_id, CHARACTER);
        assert_eq!(count(&d.transformed_item), transformed, "star {star}");
        assert_eq!(
            count(&d.extras),
            [(STARDUST, stardust)],
            "star {star}: no skin coupons"
        );
        assert!(!count(&d.extras).iter().any(|(i, _)| *i == SKIN_COUPON));
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        assert_eq!(pack.items[0], *d, "star {star}");
    }
}

/// A new account: its first login is day 1 of the always-on sign-ins, so the welcome gift can be
/// taken at once (its head item, 9004).
#[tokio::test]
async fn the_first_login_is_day_one() {
    let (srv, players) = server_with(&["me"], |db, ps| counted(db, ps[0].player_id, 0)).await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    let after: pb::ActivitySignInDataNotice =
        next_named(&mut c, "ActivitySignInDataNotice").await.msg();
    assert_eq!(of(&after, BEGINNER).unwrap().login_day, 1);
    let r = claim(&mut c, WELCOME, 1).await;
    assert_eq!((r.status, r.reward_id), (Status::Ok as i32, 2));
    assert_eq!(
        items(&r),
        game_data().sign_ins.get(WELCOME).unwrap().days[&1]
    );
    assert_eq!(
        claim(&mut c, BEGINNER, 2).await.status,
        Status::RepeatGetReward as i32
    );
    assert_eq!(claim(&mut c, BEGINNER, 1).await.status, Status::Ok as i32);
}

/// A dated sign-in an update brought after the day's login was counted: today is its day 1 from
/// the next login on, once. One the player has begun is left alone.
#[tokio::test]
async fn a_sign_in_an_update_brought_today_begins_today() {
    let new = dated().activity;
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        counted(db, pid, game_day());
        stored(db, pid, BEGINNER, 3, &[1], 1_700_000_000);
    })
    .await;
    let (p, token) = &players[0];
    for login in 1..=2 {
        let (mut c, _, notices) = login_main(srv.gate, p, token).await;
        let told = sign_in_notices(&notices);
        assert_eq!(told.len(), 1, "login {login}");
        assert_eq!(of(&told[0], new).unwrap().login_day, 1, "login {login}");
        let begun = of(&told[0], BEGINNER).unwrap();
        assert_eq!((begun.login_day, begun.init_time), (3, 1_700_000_000));
        let first = claim(&mut c, new, 1).await;
        let want = [Status::Ok, Status::RepeatGetReward][login - 1];
        assert_eq!(first.status, want as i32, "login {login}");
        let second = claim(&mut c, new, 2).await.status;
        assert_eq!(second, Status::RepeatGetReward as i32, "tomorrow's");
    }
}

/// The first login of a day counts one day, not two.
#[tokio::test]
async fn the_days_first_login_counts_a_new_sign_in_once() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        counted(db, ps[0].player_id, game_day() - 1);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    let after: pb::ActivitySignInDataNotice =
        next_named(&mut c, "ActivitySignInDataNotice").await.msg();
    assert_eq!(of(&after, dated().activity).unwrap().login_day, 1);
}

/// One that opened after the day began (04:00) waits for the next day, as it does for a player
/// who logged in before it opened.
#[tokio::test]
async fn a_sign_in_that_opens_during_the_day_begins_the_next() {
    let mut data = GameData::load(&data_dir().join("cfg"), 28_800).unwrap();
    let new = dated().activity;
    for s in data.sign_ins.list.iter_mut().filter(|s| s.activity == new) {
        s.opens = Some(game_day_start() + 1);
    }
    let db = Db::open_in_memory().unwrap();
    let (srv, players) = server_on_data(db, &["me"], settings(), Arc::new(data), |db, ps| {
        counted(db, ps[0].player_id, game_day());
    })
    .await;
    let (p, token) = &players[0];
    let (_c, _, notices) = login_main(srv.gate, p, token).await;
    let told = sign_in_notices(&notices);
    assert_eq!(of(&told[0], new).unwrap().login_day, 0);
}
