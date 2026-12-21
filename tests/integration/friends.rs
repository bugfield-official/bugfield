//! Friends are Bugfield players: the database refuses a friend who is no player; the list and
//! the profile card show the friend's current state, not a stored copy.

use bugfield::game::periods::Period;
use bugfield::log::{unix_ms, unix_now};
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::{PlayerRow, System};
use prost::Message;

use crate::common::{
    CHAR, Client, Frame, SECOND, TestServer, befriend, give, held, login, next_named, reply_named,
    server_with, try_named, wear_badge,
};

const FRIEND: i64 = pb::FriendListType::Friend as i64;
const BLACK: i64 = pb::FriendListType::Black as i64;

#[tokio::test]
async fn friends_are_players_shown_as_they_are_now() {
    let (srv, players) = server_with(&["a", "b"], |db, p| {
        let rel = pb::FriendBriefInfo {
            alias: "bee".into(),
            // A stale copy of the friend, as an import keeps: never shown.
            info: Some(pb::PlayerBriefInfo {
                nick_name: "old name".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        db.put_record(
            p[0].player_id,
            System::Friends,
            FRIEND,
            p[1].player_id.into(),
            &rel.encode_to_vec(),
        )
        .unwrap();
        assert!(
            db.put_record(
                p[0].player_id,
                System::Friends,
                FRIEND,
                9_999_999,
                &rel.encode_to_vec()
            )
            .is_err(),
            "a friend who is no Bugfield player is refused by the database"
        );
    })
    .await;
    let (a, b) = (&players[0], &players[1]);
    let (mut c, _) = login(srv.gate, &a.0, &a.1).await;
    let list = |online| {
        (
            pb::FriendReq {
                r#type: FRIEND as i32,
            },
            online,
        )
    };
    for (req, online) in [list(false)] {
        c.send(&req).await;
        let r = next_named(&mut c, "FriendRsp").await.msg::<pb::FriendRsp>();
        assert_eq!(r.info.len(), 1);
        let f = &r.info[0];
        let card = f.info.as_ref().unwrap();
        assert_eq!(
            (
                card.player_id,
                card.nick_name.as_str(),
                card.player_label,
                card.is_online,
                f.alias.as_str()
            ),
            (b.0.player_id, b.0.name.as_str(), b.0.label, online, "bee")
        );
    }
    // b comes online: shown online.
    let (_bc, _) = login(srv.gate, &b.0, &b.1).await;
    c.send(&pb::FriendReq {
        r#type: FRIEND as i32,
    })
    .await;
    let r = next_named(&mut c, "FriendRsp").await.msg::<pb::FriendRsp>();
    assert!(r.info[0].info.as_ref().unwrap().is_online);

    // Any Bugfield player's card; someone who is not one is not found.
    for (id, status) in [
        (b.0.player_id, Status::Ok),
        (9_999_999, Status::PlayerNotFound),
    ] {
        c.send(&pb::OtherPlayerInfoReq { player_id: id }).await;
        let r = next_named(&mut c, "OtherPlayerInfoRsp")
            .await
            .msg::<pb::OtherPlayerInfoRsp>();
        assert_eq!(r.status, status as i32, "player {id}");
        if status == Status::Ok {
            assert_eq!(r.other_info.unwrap().nick_name, b.0.name);
            assert_eq!(r.alias, "bee");
        }
    }
}

/// The search box finds a player by exact name, with how they stand to the searcher; an empty
/// search or a name nobody has is "player does not exist".
#[tokio::test]
async fn friend_search_finds_players_by_name() {
    let (srv, players) = server_with(&["a", "b", "c"], |db, p| {
        db.put_record(
            p[0].player_id,
            System::Friends,
            FRIEND,
            p[1].player_id.into(),
            &[],
        )
        .unwrap();
    })
    .await;
    let (a, b, c) = (&players[0].0, &players[1].0, &players[2].0);
    let (mut client, _) = login(srv.gate, a, &players[0].1).await;
    for (name, found, status) in [
        (&b.name, b, pb::FriendStatus::Friend),
        (&c.name, c, pb::FriendStatus::None),
    ] {
        client
            .send(&pb::FriendSearchReq {
                search_args: format!(" {name} "),
            })
            .await;
        let r = next_named(&mut client, "FriendSearchRsp")
            .await
            .msg::<pb::FriendSearchRsp>();
        let card = r.data.unwrap();
        assert_eq!(
            (r.status, r.friend_status, card.player_id, card.character_id),
            (
                Status::Ok as i32,
                status as i32,
                found.player_id,
                found.team[0]
            )
        );
    }
    for name in ["", "nobody"] {
        client
            .send(&pb::FriendSearchReq {
                search_args: name.into(),
            })
            .await;
        let r = next_named(&mut client, "FriendSearchRsp")
            .await
            .msg::<pb::FriendSearchRsp>();
        assert_eq!(r.status, Status::PlayerNotFound as i32, "{name:?}");
    }
}

const APPLY: i32 = pb::FriendListType::Apply as i32;

/// Send a request and wait for its reply.
async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn add(c: &mut Client, id: u32) -> i32 {
    let r: pb::FriendAddRsp = ask(c, &pb::FriendAddReq { player_id: id }).await;
    r.status
}

async fn agree(c: &mut Client, id: u32, is_agree: bool) -> i32 {
    let req = pb::FriendHandleReq {
        player_id: id,
        is_agree,
    };
    let r: pb::FriendHandleRsp = ask(c, &req).await;
    r.status
}

async fn unfriend(c: &mut Client, id: u32) -> i32 {
    let r: pb::FriendDelRsp = ask(c, &pb::FriendDelReq { player_id: id }).await;
    r.status
}

async fn block(c: &mut Client, id: u32, is_remove: bool) -> i32 {
    let req = pb::FriendBlackReq {
        player_id: id,
        is_remove,
    };
    let r: pb::FriendBlackRsp = ask(c, &req).await;
    r.status
}

/// The ids on one of the player's lists.
async fn ids(c: &mut Client, list: i32) -> Vec<u32> {
    let r: pb::FriendRsp = ask(c, &pb::FriendReq { r#type: list }).await;
    r.info
        .iter()
        .map(|f| f.info.as_ref().unwrap().player_id)
        .collect()
}

async fn notice(c: &mut Client) -> (i32, u32) {
    let n = next_named(c, "FriendHandleNotice")
        .await
        .msg::<pb::FriendHandleNotice>();
    (n.r#type, n.target_player_id)
}

const OK: i32 = Status::Ok as i32;
const N_APPLY: i32 = pb::FriendHandleType::Apply as i32;
const N_ADD: i32 = pb::FriendHandleType::Add as i32;
const N_DEL: i32 = pb::FriendHandleType::Del as i32;

/// Between two online players: adding sends the other an APPLY notice, agreeing sends the
/// applicant ADD and deleting sends the other DEL; and the FRIEND_* refusals.
#[tokio::test]
async fn friends_are_made_and_ended_on_both_sides() {
    let (srv, players) = server_with(&["a", "b"], |_, _| {}).await;
    let (a, b) = (players[0].0.player_id, players[1].0.player_id);
    let (mut ca, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut cb, _) = login(srv.gate, &players[1].0, &players[1].1).await;

    assert_eq!(add(&mut ca, b).await, OK);
    assert_eq!(notice(&mut cb).await, (N_APPLY, a));
    assert_eq!(add(&mut ca, b).await, Status::FriendApplyExist as i32);
    assert_eq!(ids(&mut cb, APPLY).await, vec![a]);

    assert_eq!(agree(&mut cb, a, true).await, OK);
    assert_eq!(notice(&mut ca).await, (N_ADD, b));
    assert_eq!(ids(&mut ca, FRIEND as i32).await, vec![b]);
    assert_eq!(ids(&mut cb, FRIEND as i32).await, vec![a]);
    assert!(
        ids(&mut cb, APPLY).await.is_empty(),
        "the application is answered"
    );
    assert_eq!(add(&mut ca, b).await, Status::FriendExist as i32);

    assert_eq!(unfriend(&mut cb, a).await, OK);
    assert_eq!(notice(&mut ca).await, (N_DEL, b));
    assert!(ids(&mut ca, FRIEND as i32).await.is_empty());
    assert_eq!(unfriend(&mut cb, a).await, Status::FriendNotExist as i32);
    assert_eq!(agree(&mut cb, a, true).await, Status::FriendNotApply as i32);

    // Blocked: the blocked one can't apply; unblocked: they can again.
    assert_eq!(block(&mut ca, b, false).await, OK);
    assert_eq!(add(&mut cb, a).await, Status::FriendBlack as i32);
    assert_eq!(block(&mut ca, b, true).await, OK);
    assert_eq!(add(&mut cb, a).await, OK);
    assert_eq!(notice(&mut ca).await, (N_APPLY, b));
    // A refused application just goes.
    assert_eq!(agree(&mut ca, b, false).await, OK);
    assert!(ids(&mut ca, APPLY).await.is_empty());

    assert_eq!(add(&mut ca, a).await, Status::BadReq as i32, "myself");
    assert_eq!(add(&mut ca, 9_999_999).await, Status::PlayerNotFound as i32);
}

/// Adding someone who had applied answers their application: friends on both sides, and the one
/// who added is told to ask for both lists again, which the application is then gone from. The
/// same with the applicant offline. Agreeing from the list brings the one who agrees no notice.
#[tokio::test]
async fn adding_someone_who_applied_refreshes_both_lists() {
    for online in [true, false] {
        let (srv, players) = server_with(&["a", "b"], |_, _| {}).await;
        let (a, b) = (players[0].0.player_id, players[1].0.player_id);
        let (mut ca, _) = login(srv.gate, &players[0].0, &players[0].1).await;
        let (mut cb, _) = login(srv.gate, &players[1].0, &players[1].1).await;
        assert_eq!(add(&mut ca, b).await, OK);
        assert_eq!(notice(&mut cb).await, (N_APPLY, a));
        assert_eq!(ids(&mut cb, APPLY).await, vec![a]);
        if !online {
            drop(ca);
            assert!(
                try_named(&mut cb, "FriendHandleNotice", 300)
                    .await
                    .is_none()
            );
            assert_eq!(add(&mut cb, a).await, OK);
            (ca, _) = login(srv.gate, &players[0].0, &players[0].1).await;
        } else {
            assert_eq!(add(&mut cb, a).await, OK);
            assert_eq!(notice(&mut ca).await, (N_ADD, b));
        }
        assert_eq!(notice(&mut cb).await, (N_ADD, a), "online: {online}");
        assert_eq!(notice(&mut cb).await, (N_APPLY, a), "online: {online}");
        assert!(ids(&mut cb, APPLY).await.is_empty(), "online: {online}");
        assert_eq!(ids(&mut cb, FRIEND as i32).await, vec![a]);
        assert_eq!(ids(&mut ca, FRIEND as i32).await, vec![b]);
        assert_eq!(add(&mut cb, a).await, Status::FriendExist as i32);

        assert_eq!(unfriend(&mut cb, a).await, OK);
        assert_eq!(add(&mut ca, b).await, OK);
        assert_eq!(notice(&mut cb).await, (N_APPLY, a));
        assert_eq!(agree(&mut cb, a, true).await, OK);
        assert!(
            try_named(&mut cb, "FriendHandleNotice", 300)
                .await
                .is_none()
        );
    }
}

/// The other player offline: their side is written to the database, and they find it at login.
#[tokio::test]
async fn an_offline_player_finds_the_change_at_login() {
    let (srv, players) = server_with(&["a", "b"], |_, _| {}).await;
    let (a, b) = (players[0].0.player_id, players[1].0.player_id);
    let (mut ca, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(add(&mut ca, b).await, OK);

    let (mut cb, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(ids(&mut cb, APPLY).await, vec![a]);
    assert_eq!(agree(&mut cb, a, true).await, OK);
    assert_eq!(notice(&mut ca).await, (N_ADD, b));

    // `a` leaves; `b` ends the friendship while `a` is away.
    drop(ca);
    assert!(cb.silent(300).await);
    assert_eq!(unfriend(&mut cb, a).await, OK);
    let (mut ca, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(ids(&mut ca, FRIEND as i32).await.is_empty());
}

/// Intimacy is one number both friends see: a gift shows on the friend's side too, online or
/// offline, and their next gift goes on from it.
#[tokio::test]
async fn intimacy_is_one_number_both_friends_see() {
    let (srv, players) = server_with(&["a", "b"], |db, p| {
        give(db, p[0].player_id, 1502, 2); // +10 intimacy each
        give(db, p[1].player_id, 1502, 1);
    })
    .await;
    let (a, b) = (players[0].0.player_id, players[1].0.player_id);
    let (mut ca, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut cb, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(add(&mut ca, b).await, OK);
    assert_eq!(agree(&mut cb, a, true).await, OK);
    assert_eq!(notice(&mut ca).await, (N_ADD, b));

    assert_eq!(gift(&mut ca, b).await, (OK, 10));
    assert_eq!(intimacy(&mut cb, a).await, 10, "b online");
    assert_eq!(gift(&mut cb, a).await, (OK, 20), "on from a's gift");
    assert_eq!(intimacy(&mut ca, b).await, 20);

    drop(cb);
    assert!(ca.silent(300).await);
    assert_eq!(gift(&mut ca, b).await, (OK, 30));
    let (mut cb, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(intimacy(&mut cb, a).await, 30, "b offline");
}

/// Gifts stop at the intimacy cap (FRIEND_INTIMACY_LIMIT) and after the day's last
/// (IntimacyGiftMaxUseNumber 999: FRIEND_INTIMACY_DAY_GIFT_LIMIT), nothing spent; the day's count
/// comes at login (IntimacyGiftDayCountNotice).
#[tokio::test]
async fn gifts_stop_at_the_cap_and_after_the_days_last() {
    let today = Period::CalendarDay.start_at(unix_now(), 28800);
    let (srv, players) = server_with(&["a", "capped", "b"], |db, p| {
        let a = p[0].player_id;
        give(db, a, 1502, 1);
        befriend(db, a, p[1].player_id, 99_999);
        befriend(db, a, p[2].player_id, 0);
        db.put_counter(a, "intimacy_gifts", 998).unwrap();
        db.put_counter(a, "intimacy_gifts_day", today).unwrap();
    })
    .await;
    let (capped, b) = (players[1].0.player_id, players[2].0.player_id);
    let (mut c, notices) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(day_count(&notices), 998);
    let refused = |s: Status| (s as i32, 0);
    assert_eq!(
        gift(&mut c, capped).await,
        refused(Status::FriendIntimacyLimit)
    );
    assert_eq!(
        gift(&mut c, b).await,
        (OK, 10),
        "the day's 999th, the one chocolate"
    );
    assert_eq!(
        gift(&mut c, b).await,
        refused(Status::FriendIntimacyDayGiftLimit)
    );
}

/// The day's gifts count from 00:00 server time (not the 04:00 game day). 999 counted from
/// yesterday's midnight: today's count is 0 at login, a gift goes through and makes it 1, kept
/// across a new login. 999 counted from today's midnight: the login shows 999 and a gift is
/// refused (FRIEND_INTIMACY_DAY_GIFT_LIMIT) with nothing spent.
#[tokio::test]
async fn the_days_gifts_start_again_at_midnight() {
    let today = Period::CalendarDay.start_at(unix_now(), 28800);
    for (since, shown, after, why) in [
        (today - 86_400, 0, 1, "yesterday's 999"),
        (today, 999, 999, "today's 999"),
    ] {
        let (srv, players) = server_with(&["a", "b"], |db, p| {
            let a = p[0].player_id;
            give(db, a, 1502, 1);
            befriend(db, a, p[1].player_id, 0);
            db.put_counter(a, "intimacy_gifts", 999).unwrap();
            db.put_counter(a, "intimacy_gifts_day", since).unwrap();
        })
        .await;
        let b = players[1].0.player_id;
        let (mut c, notices) = login(srv.gate, &players[0].0, &players[0].1).await;
        assert_eq!(day_count(&notices), shown, "{why}: at login");
        let want = if shown == 0 {
            (OK, 10)
        } else {
            (Status::FriendIntimacyDayGiftLimit as i32, 0)
        };
        assert_eq!(gift(&mut c, b).await, want, "{why}");
        drop(c);
        let (_, notices) = login(srv.gate, &players[0].0, &players[0].1).await;
        assert_eq!(day_count(&notices), after, "{why}: logged in again");
        let chocolates = if shown == 0 { 0 } else { 1 };
        assert_eq!(
            held(&notices, 1502),
            chocolates,
            "{why}: spent only if given"
        );
    }
}

/// The day's gift count the login sends (IntimacyGiftDayCountNotice).
fn day_count(notices: &[Frame]) -> i64 {
    notices
        .iter()
        .find(|f| f.name == pb::IntimacyGiftDayCountNotice::NAME)
        .expect("the day's count at login")
        .msg::<pb::IntimacyGiftDayCountNotice>()
        .count
        .into()
}

/// Give `friend` one chocolate (item 1502): the reply's status and intimacy.
async fn gift(c: &mut Client, friend: u32) -> (i32, u32) {
    let req = pb::UseItemFriendIntimacyReq {
        item_id: 1502,
        friend_id: friend,
    };
    let r: pb::UseItemFriendIntimacyRsp = ask(c, &req).await;
    (r.status, r.intimacy)
}

/// The intimacy with `friend` on the player's friend list.
async fn intimacy(c: &mut Client, friend: u32) -> u32 {
    let r: pb::FriendRsp = ask(
        c,
        &pb::FriendReq {
            r#type: FRIEND as i32,
        },
    )
    .await;
    r.info
        .iter()
        .find(|f| f.info.as_ref().unwrap().player_id == friend)
        .unwrap()
        .friend_intimacy
}

/// The shipped limits (GlobalConfig has no Player_Friend_Count / Player_Friend_Apply_Count):
/// 200 friends, 100 applications waiting. Full lists refuse; one below takes one more;
/// agreeing is refused when full, declining is not.
#[tokio::test]
async fn friend_lists_and_applications_stop_at_their_limits() {
    const FRIENDS: usize = 200;
    const APPLICATIONS: usize = 100;
    let mut names = vec![
        "full",
        "other_full",
        "swamped",
        "almost",
        "room",
        "new",
        "asker",
    ];
    let fillers: Vec<String> = (0..FRIENDS).map(|i| format!("f{i}")).collect();
    names.extend(fillers.iter().map(String::as_str));
    let (srv, players) = server_with(&names, |db, rows| {
        let id = |i: usize| rows[i].player_id;
        let filler = |i: usize| rows[7 + i].player_id;
        let applied = |db: &bugfield::store::Db, to: u32, from: u32| {
            db.put_record(to, System::Friends, APPLY.into(), from.into(), &[])
                .unwrap();
        };
        for i in 0..FRIENDS {
            befriend(db, id(0), filler(i), 0); // `full`
            befriend(db, id(1), filler(i), 0); // `other_full`
            if i < FRIENDS - 1 {
                befriend(db, id(4), filler(i), 0); // `room`: one below
            }
        }
        for i in 0..APPLICATIONS {
            applied(db, id(2), filler(i)); // `swamped`
            if i < APPLICATIONS - 1 {
                applied(db, id(3), filler(i)); // `almost`: one below
            }
        }
        applied(db, id(0), id(6)); // `asker` applied to `full`
    })
    .await;
    let pid = |i: usize| players[i].0.player_id;
    let (mut full, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut new, _) = login(srv.gate, &players[5].0, &players[5].1).await;
    let (mut room, _) = login(srv.gate, &players[4].0, &players[4].1).await;

    assert_eq!(add(&mut full, pid(5)).await, Status::FriendLimit as i32);
    assert_eq!(add(&mut new, pid(1)).await, Status::FriendOtherLimit as i32);
    assert_eq!(add(&mut new, pid(2)).await, Status::FriendApplyLimit as i32);
    assert_eq!(
        add(&mut new, pid(3)).await,
        OK,
        "one application below the limit"
    );
    assert_eq!(
        add(&mut room, pid(5)).await,
        OK,
        "one friend below the limit"
    );
    assert_eq!(notice(&mut new).await, (N_APPLY, pid(4)));
    assert_eq!(agree(&mut new, pid(4), true).await, OK);
    assert_eq!(
        ids(&mut room, FRIEND as i32).await.len(),
        FRIENDS,
        "now full"
    );
    assert_eq!(add(&mut room, pid(6)).await, Status::FriendLimit as i32);

    assert_eq!(
        agree(&mut full, pid(6), true).await,
        Status::FriendLimit as i32
    );
    assert_eq!(ids(&mut full, APPLY).await, [pid(6)], "still waiting");
    assert_eq!(
        agree(&mut full, pid(6), false).await,
        OK,
        "declining needs no room"
    );
    assert!(ids(&mut full, APPLY).await.is_empty());
}

/// How `c`'s player sees `b`, on the friend list and `b`'s profile card: (online,
/// lastLoginTime).
async fn seen(c: &mut Client, b: u32) -> ((bool, i64), (bool, i64)) {
    let list: pb::FriendRsp = ask(
        c,
        &pb::FriendReq {
            r#type: FRIEND as i32,
        },
    )
    .await;
    let entry = (list.info.iter())
        .filter_map(|f| f.info.as_ref())
        .find(|i| i.player_id == b)
        .unwrap();
    let card: pb::OtherPlayerInfoRsp = ask(c, &pb::OtherPlayerInfoReq { player_id: b }).await;
    let card = card.other_info.unwrap();
    (
        (entry.is_online, entry.last_login_time),
        (card.is_online, card.last_login_time),
    )
}

/// How `c`'s player sees `b` once `b`'s logout is through (the server takes it a moment after
/// the drop).
async fn seen_offline(c: &mut Client, b: u32) -> ((bool, i64), (bool, i64)) {
    for _ in 0..50 {
        let s = seen(c, b).await;
        if !s.0.0 && !s.1.0 {
            return s;
        }
        let _ = c.silent(20).await;
    }
    panic!("player {b} still online");
}

/// lastLoginTime is when an offline player left, in ms (the client shows "3h 12m" ago), and none
/// for someone online: on the friend list and the profile card alike. Never online: none. Each
/// logout moves it on.
#[tokio::test]
async fn an_offline_friends_card_says_when_they_left() {
    let (srv, players) = server_with(&["a", "b", "never"], |db, p| {
        befriend(db, p[0].player_id, p[1].player_id, 0);
        befriend(db, p[0].player_id, p[2].player_id, 0);
    })
    .await;
    let (b, never) = (players[1].0.player_id, players[2].0.player_id);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        seen(&mut c, never).await,
        ((false, 0), (false, 0)),
        "never online"
    );
    assert_eq!(
        seen(&mut c, b).await,
        ((false, 0), (false, 0)),
        "b not online yet"
    );

    let mut last = 0;
    for round in 0..2 {
        let (cb, _) = login(srv.gate, &players[1].0, &players[1].1).await;
        assert_eq!(
            seen(&mut c, b).await,
            ((true, 0), (true, 0)),
            "online: no time"
        );
        // A later millisecond than the last logout: a whole round can take under one, and the
        // server keeps milliseconds, so only then does a repeated time mean a stale one.
        while unix_ms() <= last {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        let before = unix_ms();
        drop(cb);
        let (list, card) = seen_offline(&mut c, b).await;
        let after = unix_ms();
        assert_eq!(list, card, "list and card agree");
        let t = list.1;
        assert!(
            (before..=after).contains(&t),
            "round {round}: {t} not in {before}..={after} (ms)"
        );
        assert!(
            t > last,
            "round {round}: each logout later: {t} after {last} (ms)"
        );
        last = t;
    }
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        seen(&mut c, b).await.0,
        (false, last),
        "kept across a's relogin"
    );
}

/// The badge `p`'s card shows on the friend list, the profile card and the friend search.
async fn badges(c: &mut Client, p: &PlayerRow) -> [u32; 3] {
    let list: pb::FriendRsp = ask(
        c,
        &pb::FriendReq {
            r#type: FRIEND as i32,
        },
    )
    .await;
    let entry = (list.info.iter())
        .filter_map(|f| f.info.as_ref())
        .find(|i| i.player_id == p.player_id)
        .unwrap();
    let card: pb::OtherPlayerInfoRsp = ask(
        c,
        &pb::OtherPlayerInfoReq {
            player_id: p.player_id,
        },
    )
    .await;
    let search: pb::FriendSearchRsp = ask(
        c,
        &pb::FriendSearchReq {
            search_args: p.name.clone(),
        },
    )
    .await;
    [
        entry.team_leader_badge,
        card.other_info.unwrap().team_leader_badge,
        search.data.unwrap().team_leader_badge,
    ]
}

/// A card shows the badge the player's team leader wears (none if the leader wears none), and
/// no other character's: offline and online, at once after the leader's badge or the leader
/// changes, unchanged by a refused change, and the player's own card too.
#[tokio::test]
async fn a_card_shows_the_team_leaders_badge() {
    let (srv, players) = server_with(&["a", "b", "plain"], |db, p| {
        befriend(db, p[0].player_id, p[1].player_id, 0);
        befriend(db, p[0].player_id, p[2].player_id, 0);
        wear_badge(db, p[0].player_id, CHAR, 5_083);
        wear_badge(db, p[1].player_id, CHAR, 5_005);
        wear_badge(db, p[1].player_id, SECOND, 5_001);
        wear_badge(db, p[2].player_id, SECOND, 5_001);
        give(db, p[1].player_id, 5_016, 1);
    })
    .await;
    let (a, b, plain) = (&players[0].0, &players[1].0, &players[2].0);
    let (mut c, _) = login(srv.gate, a, &players[0].1).await;
    assert_eq!(badges(&mut c, b).await, [5_005; 3], "offline: the leader's");
    assert_eq!(
        badges(&mut c, plain).await,
        [0; 3],
        "a leader wearing none: none, though another character wears one"
    );
    let own: pb::OtherPlayerInfoRsp = ask(
        &mut c,
        &pb::OtherPlayerInfoReq {
            player_id: a.player_id,
        },
    )
    .await;
    let own = own.other_info.unwrap();
    assert_eq!(
        (own.team_leader_badge, own.is_online, own.last_login_time),
        (5_083, true, 0),
        "the player's own card, as they are now"
    );

    let (mut cb, _) = login(srv.gate, b, &players[1].1).await;
    assert_eq!(badges(&mut c, b).await, [5_005; 3], "online: the leader's");
    let wear = |char_id, badge| pb::UpdateCharacterAppearanceReq {
        char_id,
        appearance: Some(pb::CharacterAppearance {
            badge,
            ..Default::default()
        }),
    };
    let r: pb::UpdateCharacterAppearanceRsp = ask(&mut cb, &wear(CHAR, 5_016)).await;
    assert_eq!(r.status, OK);
    assert_eq!(
        badges(&mut c, b).await,
        [5_016; 3],
        "the leader's new badge"
    );
    let r: pb::UpdateCharacterAppearanceRsp = ask(&mut cb, &wear(CHAR, 5_002)).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32, "a badge not held");
    assert_eq!(
        badges(&mut c, b).await,
        [5_016; 3],
        "a refused change: none"
    );
    let r: pb::UpdateTeamRsp = ask(
        &mut cb,
        &pb::UpdateTeamReq {
            char1: SECOND,
            char2: CHAR,
            char3: 0,
        },
    )
    .await;
    assert_eq!(r.status, OK);
    assert_eq!(badges(&mut c, b).await, [5_001; 3], "the new leader's");

    drop(cb);
    seen_offline(&mut c, b.player_id).await;
    assert_eq!(
        badges(&mut c, b).await,
        [5_001; 3],
        "offline again: the saved leader and badges"
    );
}

/// How `id` stands to the player, as their profile card and the friend search both say it.
async fn status_of(c: &mut Client, id: u32, name: &str) -> (i32, i32) {
    let card: pb::OtherPlayerInfoRsp = ask(c, &pb::OtherPlayerInfoReq { player_id: id }).await;
    let search: pb::FriendSearchRsp = ask(
        c,
        &pb::FriendSearchReq {
            search_args: name.into(),
        },
    )
    .await;
    assert_eq!((card.status, search.status), (OK, OK));
    (card.friend_status, search.friend_status)
}

const S_NONE: i32 = pb::FriendStatus::None as i32;
const S_APPLY: i32 = pb::FriendStatus::Apply as i32;
const S_FRIEND: i32 = pb::FriendStatus::Friend as i32;
const S_BLACK: i32 = pb::FriendStatus::Black as i32;

/// APPLY is the applicant's view: the client shows it as "Request Sent" (UI_Root_PlayerMenu_5)
/// and keeps Add Friend, which then gets FRIEND_APPLY_EXIST. The one applied to sees nothing
/// on the card (the application is on their Apply list). It lasts until answered, across
/// logins, and goes with a refusal or a block; one's own card is NONE.
#[tokio::test]
async fn a_sent_application_shows_until_answered() {
    let (srv, players) = server_with(&["a", "b"], |_, _| {}).await;
    let ((pa, ta), (pb_, tb)) = (&players[0], &players[1]);
    let (a, b) = (pa.player_id, pb_.player_id);
    let (mut ca, _) = login(srv.gate, pa, ta).await;
    let (mut cb, _) = login(srv.gate, pb_, tb).await;

    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_NONE, S_NONE));
    assert_eq!(add(&mut ca, b).await, OK);
    assert_eq!(notice(&mut cb).await, (N_APPLY, a));
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_APPLY, S_APPLY));
    assert_eq!(status_of(&mut cb, a, &pa.name).await, (S_NONE, S_NONE));
    assert_eq!(add(&mut ca, b).await, Status::FriendApplyExist as i32);
    assert_eq!(
        status_of(&mut ca, a, &pa.name).await,
        (S_NONE, S_NONE),
        "myself"
    );

    // Refused: gone; applied again and agreed: friends.
    assert_eq!(agree(&mut cb, a, false).await, OK);
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_NONE, S_NONE));
    assert_eq!(add(&mut ca, b).await, OK);
    assert_eq!(notice(&mut cb).await, (N_APPLY, a));
    assert_eq!(agree(&mut cb, a, true).await, OK);
    assert_eq!(notice(&mut ca).await, (N_ADD, b));
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_FRIEND, S_FRIEND));
    assert_eq!(status_of(&mut cb, a, &pa.name).await, (S_FRIEND, S_FRIEND));

    // Ended, applied again, then blocked: the block wins and the application goes.
    assert_eq!(unfriend(&mut ca, b).await, OK);
    assert_eq!(notice(&mut cb).await, (N_DEL, a));
    assert_eq!(add(&mut ca, b).await, OK);
    assert_eq!(notice(&mut cb).await, (N_APPLY, a));
    assert_eq!(block(&mut ca, b, false).await, OK);
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_BLACK, S_BLACK));
    assert_eq!(block(&mut ca, b, true).await, OK);
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_NONE, S_NONE));
}

/// The one applied to is offline: their Apply list is read from the database, before and after
/// the applicant logs in again; once they answer it, it is gone.
#[tokio::test]
async fn an_application_to_an_offline_player_shows_too() {
    let (srv, players) = server_with(&["a", "b"], |_, _| {}).await;
    let ((pa, ta), (pb_, tb)) = (&players[0], &players[1]);
    let (a, b) = (pa.player_id, pb_.player_id);
    let (mut ca, _) = login(srv.gate, pa, ta).await;
    assert_eq!(add(&mut ca, b).await, OK);
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_APPLY, S_APPLY));
    drop(ca);
    let (mut ca, _) = login(srv.gate, pa, ta).await;
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_APPLY, S_APPLY));

    // b comes online: read from memory now; b refuses it.
    let (mut cb, _) = login(srv.gate, pb_, tb).await;
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_APPLY, S_APPLY));
    assert_eq!(agree(&mut cb, a, false).await, OK);
    drop(cb);
    assert!(ca.silent(300).await);
    assert_eq!(status_of(&mut ca, b, &pb_.name).await, (S_NONE, S_NONE));
}

/// The block list holds as many as the friend list (200): a block past it FRIEND_LIMIT; blocking
/// someone already blocked, and unblocking, need no room.
#[tokio::test]
async fn the_block_list_stops_at_the_friend_limit() {
    const BLOCKS: usize = 200;
    let mut names = vec!["full", "almost", "next"];
    let fillers: Vec<String> = (0..BLOCKS).map(|i| format!("b{i}")).collect();
    names.extend(fillers.iter().map(String::as_str));
    let (srv, players) = server_with(&names, |db, rows| {
        for i in 0..BLOCKS {
            let blocked = rows[3 + i].player_id.into();
            db.put_record(rows[0].player_id, System::Friends, BLACK, blocked, &[])
                .unwrap();
            if i < BLOCKS - 1 {
                db.put_record(rows[1].player_id, System::Friends, BLACK, blocked, &[])
                    .unwrap();
            }
        }
    })
    .await;
    let pid = |i: usize| players[i].0.player_id;
    let (mut full, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut almost, _) = login(srv.gate, &players[1].0, &players[1].1).await;

    assert_eq!(
        block(&mut full, pid(2), false).await,
        Status::FriendLimit as i32
    );
    assert_eq!(
        ids(&mut full, BLACK as i32).await.len(),
        BLOCKS,
        "unchanged"
    );
    assert_eq!(block(&mut full, pid(3), false).await, OK, "blocked already");
    assert_eq!(block(&mut full, pid(3), true).await, OK, "unblocking");
    assert_eq!(block(&mut full, pid(2), false).await, OK, "room again");

    assert_eq!(block(&mut almost, pid(2), false).await, OK, "one below");
    assert_eq!(ids(&mut almost, BLACK as i32).await.len(), BLOCKS);
    assert_eq!(
        block(&mut almost, pid(0), false).await,
        Status::FriendLimit as i32
    );
}

/// Asks for these (type, nickname, number) of a friend.
async fn set_info(
    c: &mut Client,
    friend: u32,
    data: &[(u32, &str, u32)],
) -> pb::SetFriendExtInfoRsp {
    let data = (data.iter())
        .map(|&(kind, value, int_value)| pb::SetFriendExtInfoData {
            r#type: kind,
            value: value.into(),
            int_value,
        })
        .collect();
    let req = pb::SetFriendExtInfoReq {
        player_id: friend,
        data,
    };
    ask(c, &req).await
}

/// The nickname, tag, background and intimacy on the player's own entry of a friend.
async fn info_of(c: &mut Client, friend: u32) -> (String, u32, u32, u32) {
    let req = pb::FriendReq {
        r#type: FRIEND as i32,
    };
    let r: pb::FriendRsp = ask(c, &req).await;
    let f = (r.info.into_iter())
        .find(|f| f.info.as_ref().unwrap().player_id == friend)
        .unwrap();
    (
        f.alias,
        f.friend_tag,
        f.friend_background,
        f.friend_intimacy,
    )
}

/// A server whose first player has each other one as a friend, with these intimacies.
async fn with_friends(intimacies: &'static [u32]) -> (TestServer, Vec<(PlayerRow, String)>) {
    let names = ["a", "b", "c", "d", "e", "f"];
    server_with(&names[..=intimacies.len()], move |db, p| {
        for (i, &friend_intimacy) in intimacies.iter().enumerate() {
            let entry = pb::FriendBriefInfo {
                friend_intimacy,
                ..Default::default()
            };
            for (me, other) in [(&p[0], &p[i + 1]), (&p[i + 1], &p[0])] {
                let (me, other) = (me.player_id, other.player_id.into());
                db.put_record(me, System::Friends, FRIEND, other, &entry.encode_to_vec())
                    .unwrap();
            }
        }
    })
    .await
}

/// A tag and a background go in one request, a nickname in another; each answer repeats what was
/// asked. They stand on the player's own entry, beside each other and the intimacy, show on the
/// card too, and are there after a new login.
#[tokio::test]
async fn a_friend_gets_a_nickname_a_tag_and_a_background() {
    let (srv, players) = with_friends(&[100]).await;
    let (a, b) = (players[0].0.player_id, players[1].0.player_id);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = set_info(&mut c, b, &[(2, "", 3), (3, "", 2002)]).await;
    assert_eq!((r.status, r.player_id), (OK, b));
    let echoed: Vec<_> = (r.data.iter()).map(|d| (d.r#type, d.int_value)).collect();
    assert_eq!(echoed, [(2, 3), (3, 2002)]);
    let r = set_info(&mut c, b, &[(1, "Tao", 0)]).await;
    assert_eq!((r.status, r.data[0].value.as_str()), (OK, "Tao"));
    let all = ("Tao".to_string(), 3, 2002, 100);
    assert_eq!(info_of(&mut c, b).await, all);
    let card: pb::OtherPlayerInfoRsp = ask(&mut c, &pb::OtherPlayerInfoReq { player_id: b }).await;
    assert_eq!(
        (card.alias.as_str(), card.friend_tag, card.friend_background),
        ("Tao", 3, 2002)
    );

    let (mut cb, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        info_of(&mut cb, a).await,
        (String::new(), 0, 0, 100),
        "b's own"
    );
    drop(c);
    assert!(cb.silent(300).await);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(info_of(&mut c, b).await, all, "after a new login");
    assert_eq!(set_info(&mut c, b, &[(2, "", 1)]).await.status, OK);
    assert_eq!(
        info_of(&mut c, b).await,
        ("Tao".into(), 1, 2002, 100),
        "changed again"
    );
}

/// Every tag and background of the table opens at its level's intimacy (100, 600), those of the
/// first level with tags themselves (100); a tag without a picture is no background.
#[tokio::test]
async fn friend_tags_open_with_intimacy() {
    let steps = [0, 99, 100, 599, 600];
    let (srv, players) = with_friends(&[0, 99, 100, 599, 600]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (few, missing) = (
        Status::FriendIntimacyNotEnough as i32,
        Status::CfgNotFound as i32,
    );
    let pictured = [1, 2, 2001, 2002, 3001, 3002, 3003];
    for id in (1..=10).chain(2001..=2010).chain(3001..=3011) {
        let needs = if id > 3000 { 600 } else { 100 };
        for (i, has) in steps.into_iter().enumerate() {
            let friend = players[i + 1].0.player_id;
            let expected = if has >= needs { OK } else { few };
            let tag = set_info(&mut c, friend, &[(2, "", id)]).await.status;
            assert_eq!(tag, expected, "tag {id} at {has}");
            let shown = if pictured.contains(&id) {
                expected
            } else {
                missing
            };
            let background = set_info(&mut c, friend, &[(3, "", id)]).await.status;
            assert_eq!(background, shown, "background {id} at {has}");
        }
    }
    for id in [0, 11, 2011, 3012] {
        let friend = players[5].0.player_id;
        for kind in [2, 3] {
            let r = set_info(&mut c, friend, &[(kind, "", id)]).await;
            assert_eq!(r.status, missing, "type {kind}, {id}");
        }
    }
}

/// A nickname has 1 to 18 characters of any script and no control characters, at any intimacy.
/// A refused request changes nothing, also when part of it was fine.
#[tokio::test]
async fn refused_friend_info_changes_nothing() {
    let (srv, players) = with_friends(&[0, 100]).await;
    let (new, close) = (players[1].0.player_id, players[2].0.player_id);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for name in ["x", "リーダー", &"친".repeat(18)] {
        assert_eq!(set_info(&mut c, new, &[(1, name, 0)]).await.status, OK);
        assert_eq!(info_of(&mut c, new).await.0, name);
    }
    let before = info_of(&mut c, new).await;
    for (name, status) in [
        ("", Status::IllegalLen),
        ("  ", Status::IllegalLen),
        (&"친".repeat(19), Status::IllegalLen),
        ("a\nb", Status::IllegalChar),
    ] {
        let r = set_info(&mut c, new, &[(1, name, 0)]).await;
        assert_eq!(r.status, status as i32, "{name:?}");
    }
    assert_eq!(info_of(&mut c, new).await, before);

    let before = info_of(&mut c, close).await;
    for (data, status) in [
        (&[][..], Status::BadReq),
        (&[(0, "x", 1)], Status::BadReq),
        (&[(4, "x", 1)], Status::BadReq),
        (
            &[(1, "x", 0), (2, "", 3001)],
            Status::FriendIntimacyNotEnough,
        ),
        (&[(2, "", 2), (3, "", 3)], Status::CfgNotFound),
    ] {
        let r = set_info(&mut c, close, data).await;
        assert_eq!(r.status, status as i32, "{data:?}");
    }
    assert_eq!(info_of(&mut c, close).await, before);

    let me = players[0].0.player_id;
    for stranger in [0, me, 9_999_999] {
        let r = set_info(&mut c, stranger, &[(1, "x", 0)]).await;
        assert_eq!(r.status, Status::FriendNotExist as i32, "{stranger}");
    }
    assert_eq!(unfriend(&mut c, close).await, OK);
    let r = set_info(&mut c, close, &[(1, "x", 0)]).await;
    assert_eq!(r.status, Status::FriendNotExist as i32, "a friend no more");
}
