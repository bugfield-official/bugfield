//! Emote actions: only unlocked ones can be used, a learnable one can be learned by those
//! watching, and the unlocks come back at login.

use bugfield::gamedata::actions::Paired;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, PlayerRow, System};

use crate::common::{
    Client, Frame, TestServer, befriend, enter_field, game_data, login, next_named, server_with,
    update,
};

/// Learnable, unlocked by an achievement (Expression table).
const LEARNABLE: u32 = 3010;
/// Unlock kinds (game::actions::Unlock): got by its item, learned from someone.
const UNLOCKED: i64 = 0;
const LEARNED: i64 = 1;

/// Player `a` has unlocked LEARNABLE (got its item), `b` has not; both are in the same field
/// channel, seeing each other.
async fn two_in_a_field() -> (TestServer, Vec<(PlayerRow, String)>, Client, Client) {
    two_in_a_field_with(|_, _| {}).await
}

/// `two_in_a_field`, with more set up first.
async fn two_in_a_field_with(
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> (TestServer, Vec<(PlayerRow, String)>, Client, Client) {
    let (srv, players) = server_with(&["a", "b"], |db, rows| {
        prepare(db, rows);
        db.put_record(
            rows[0].player_id,
            System::Unlocks,
            UNLOCKED,
            LEARNABLE.into(),
            &[],
        )
        .unwrap();
    })
    .await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let (ch_a, _) = enter_field(&mut a).await;
    let (ch_b, _) = enter_field(&mut b).await;
    assert_eq!(ch_a, ch_b, "same public channel");
    update(&mut a).await; // b's ENTER
    (srv, players, a, b)
}

async fn status_of(c: &mut Client, rsp: &str) -> i32 {
    let f: Frame = next_named(c, rsp).await;
    match rsp {
        "SendActionRsp" => f.msg::<pb::SendActionRsp>().status,
        "ActionStudyRsp" => f.msg::<pb::ActionStudyRsp>().status,
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn a_learnable_action_is_offered_to_watchers_and_learned() {
    let (srv, players, mut a, mut b) = two_in_a_field().await;
    let (a_id, b_id) = (players[0].0.player_id, players[1].0.player_id);

    a.send(&pb::SendActionReq {
        action_id: LEARNABLE,
    })
    .await;
    let mine = next_named(&mut a, "SendActionNotice")
        .await
        .msg::<pb::SendActionNotice>();
    assert!(mine.is_study && mine.end_time > 0, "{mine:?}");
    assert_eq!(status_of(&mut a, "SendActionRsp").await, Status::Ok as i32);
    let seen = next_named(&mut b, "SendActionNotice")
        .await
        .msg::<pb::SendActionNotice>();
    assert_eq!((seen.from_player_id, seen.is_study), (a_id, true));
    let offer = next_named(&mut b, "SendActionStudyNotice")
        .await
        .msg::<pb::SendActionStudyNotice>();
    assert_eq!(
        (offer.action_id, offer.from_player_id, offer.end_time),
        (LEARNABLE, a_id, mine.end_time)
    );

    b.send(&pb::ActionStudyReq {
        player_id: a_id,
        action_id: LEARNABLE,
    })
    .await;
    assert_eq!(status_of(&mut b, "ActionStudyRsp").await, Status::Ok as i32);
    let told = next_named(&mut a, "ActionStudyNotice")
        .await
        .msg::<pb::ActionStudyNotice>();
    assert_eq!((told.player_id, told.action_id), (b_id, LEARNABLE));
    assert_eq!(told.name, players[1].0.name);

    // b can use it now, without a lesson (only a player who got it themselves teaches it), and
    // it is b's at the next login.
    b.send(&pb::SendActionReq {
        action_id: LEARNABLE,
    })
    .await;
    assert_eq!(status_of(&mut b, "SendActionRsp").await, Status::Ok as i32);
    let from_b = next_named(&mut a, "SendActionNotice")
        .await
        .msg::<pb::SendActionNotice>();
    assert_eq!((from_b.from_player_id, from_b.is_study), (b_id, false));
    drop(b);
    let (_, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    let unlocks = frames
        .iter()
        .find(|f| f.name == "AchieveActionUnLockNotice")
        .expect("sent at login")
        .msg::<pb::AchieveActionUnLockNotice>();
    assert_eq!(unlocks.study_action.get(&LEARNABLE), Some(&0));
}

#[tokio::test]
async fn locked_actions_and_unoffered_lessons_are_refused() {
    let (_srv, players, mut a, mut b) = two_in_a_field().await;
    b.send(&pb::SendActionReq {
        action_id: LEARNABLE,
    })
    .await;
    assert_eq!(
        status_of(&mut b, "SendActionRsp").await,
        Status::ActionNotUnlock as i32
    );
    b.send(&pb::ActionStudyReq {
        player_id: players[0].0.player_id,
        action_id: LEARNABLE,
    })
    .await;
    assert_eq!(
        status_of(&mut b, "ActionStudyRsp").await,
        Status::ActionNotUnlock as i32,
        "a never used it"
    );
    // The phone is no emote: anyone may use it.
    a.send(&pb::SendActionReq { action_id: 1010 }).await;
    assert_eq!(status_of(&mut a, "SendActionRsp").await, Status::Ok as i32);
}

#[tokio::test]
async fn unlocks_are_sent_after_the_shop_notice_at_login() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        db.put_record(pid, System::Unlocks, 0, 3175, &[]).unwrap();
        db.put_record(pid, System::Unlocks, LEARNED, LEARNABLE.into(), &[])
            .unwrap();
        db.put_record(pid, System::Unlocks, 2, 117, &[]).unwrap();
    })
    .await;
    let (_c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let names: Vec<&str> = frames.iter().map(|f| f.name).collect();
    let shop = names.iter().position(|n| *n == "ShopInitNotice").unwrap();
    // In this order, with the private-chat notice between them.
    assert_eq!(
        &names[shop + 1..shop + 4],
        [
            "ChatUnLockExpressionNotice",
            "PrivateChatOfflineNotice",
            "AchieveActionUnLockNotice"
        ]
    );
    let stickers = frames[shop + 1].msg::<pb::ChatUnLockExpressionNotice>();
    assert_eq!(stickers.expression_id, [117]);
    let actions = frames[shop + 3].msg::<pb::AchieveActionUnLockNotice>();
    assert_eq!(actions.action_id_lst, [3175]);
    assert_eq!(actions.study_action.len(), 1);
}

/// A paired action anyone may join (MultiplayerExpression 110007: no intimacy needed).
const PAIRED: u32 = 1060;

#[tokio::test]
async fn a_paired_action_is_joined_once() {
    let (_srv, players, mut a, mut b) = two_in_a_field().await;
    let (a_id, b_id) = (players[0].0.player_id, players[1].0.player_id);
    a.send(&pb::SendActionReq { action_id: PAIRED }).await;
    let own = next_named(&mut a, "SendActionNotice")
        .await
        .msg::<pb::SendActionNotice>();
    assert_eq!(own.multiple_need_count, 2, "the starter sees the offer too");
    assert!(own.end_time > 0);
    let ask = next_named(&mut b, "SendMultipleActionNotice")
        .await
        .msg::<pb::SendMultipleActionNotice>();
    assert_eq!((ask.action_id, ask.from_player_id), (PAIRED, a_id));

    let accept = pb::MultipleActionAcceptReq {
        action_id: PAIRED,
        from_player_id: a_id,
        ..Default::default()
    };
    b.send(&accept).await;
    let ok = next_named(&mut b, "MultipleActionAcceptRsp")
        .await
        .msg::<pb::MultipleActionAcceptRsp>();
    assert_eq!(ok.status, Status::Ok as i32);
    for c in [&mut a, &mut b] {
        let done = next_named(c, "SendMultipleActionCompleteNotice")
            .await
            .msg::<pb::SendMultipleActionCompleteNotice>();
        assert_eq!(done.action_player_ids, [a_id, b_id]);
    }

    b.send(&accept).await;
    let again = next_named(&mut b, "MultipleActionAcceptRsp")
        .await
        .msg::<pb::MultipleActionAcceptRsp>();
    assert_eq!(again.status, Status::MultipleActionInvalid as i32, "taken");
}

/// A paired action that needs intimacy (MultiplayerExpression 110000: 100) refuses a friend
/// below it with FRIEND_INTIMACY_NOT_ENOUGH ("Intimacy too low!").
#[tokio::test]
async fn a_paired_action_needs_its_intimacy() {
    const CLOSE: u32 = 10_000;
    let (_srv, players, mut a, mut b) = two_in_a_field_with(|db, rows| {
        befriend(db, rows[0].player_id, rows[1].player_id, 99);
    })
    .await;
    let a_id = players[0].0.player_id;
    a.send(&pb::SendActionReq { action_id: CLOSE }).await;
    next_named(&mut b, "SendMultipleActionNotice").await;
    b.send(&pb::MultipleActionAcceptReq {
        action_id: CLOSE,
        from_player_id: a_id,
        ..Default::default()
    })
    .await;
    let r = next_named(&mut b, "MultipleActionAcceptRsp")
        .await
        .msg::<pb::MultipleActionAcceptRsp>();
    assert_eq!(r.status, Status::FriendIntimacyNotEnough as i32);
}

/// Bugfield's own emotes, each unlocked by an item an event gives: Toast Rush is for one, Hug Slam
/// for any two and Sorry, Sorry! for two with intimacy 100.
#[test]
fn an_events_emote_is_unlocked_by_its_item() {
    let actions = &game_data().actions;
    let two = |intimacy| {
        Some(Paired {
            players: 2,
            intimacy,
        })
    };
    for (item, emote, action, pairing) in [
        (713_901, 3_901, 3_901, None),
        (713_904, 3_904, 30_610, two(Some(100))),
        (720_000, 10_700, 10_043, two(None)),
    ] {
        assert_eq!(actions.by_item.get(&item), Some(&action), "item {item}");
        assert!(game_data().items.item(item).is_some(), "item {item}");
        assert_eq!(actions.paired.get(&action).copied(), pairing, "{action}");
        let rule = actions.rule(action).unwrap();
        assert_eq!(rule.unlock_item, Some(item));
        assert!(!rule.free() && rule.learnable, "{action}");
        // Toast Rush stands in the list of moving emotes too, as 100000 more.
        let same = [emote, 100_000 + emote].contains(&rule.expression);
        assert!(same, "{action} is of emote {}", rule.expression);
    }
}
