//! Moderation (game::moderation): what an operator writes into the database reaches the players
//! within seconds, and what players report reaches the operator.

use std::time::Duration;

use bugfield::game::mail::OUTBOX_EVERY_S;
use bugfield::game::moderation::NEVER;
use bugfield::log::unix_now;
use bugfield::proto::pb::{ChatChannelType, ForbiddenType, PlayerOfflineReason, ReportStatus};
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::{Db, Penalty, PenaltyKind, PlayerReport, PlayerRow, Result};

use crate::common::{
    Client, Frame, TestServer, login, next_named, reply_named, server, server_with, try_named,
};

const HOUR: i64 = 3600;

fn penalty(player: &PlayerRow, kind: PenaltyKind, until: Option<i64>) -> Penalty {
    Penalty {
        player_id: player.player_id,
        kind,
        until,
        reason: "Chat".into(),
    }
}

/// What an operator tool does while the server runs.
async fn operator<T: Send + 'static>(
    srv: &TestServer,
    does: impl FnOnce(&Db) -> Result<T> + Send + 'static,
) -> T {
    srv.store.call(|db| does(db)).await.unwrap()
}

async fn punish(srv: &TestServer, p: Penalty) {
    operator(srv, move |db| db.punish(&p, unix_now())).await;
}

/// Until the server has looked again.
async fn looked_again() {
    tokio::time::sleep(Duration::from_millis(OUTBOX_EVERY_S * 1000 + 700)).await;
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

/// The answer to a login's token.
async fn knock(srv: &TestServer, player: &PlayerRow, token: &str) -> pb::VerifyLoginTokenRsp {
    let mut c = Client::connect(srv.gate).await;
    let req = pb::VerifyLoginTokenReq {
        sdk_uid: player.account_uid.to_string(),
        login_token: token.into(),
        ..Default::default()
    };
    c.send(&req).await;
    c.recv_one().await.msg()
}

async fn say(c: &mut Client, kind: ChatChannelType, to: u32) -> i32 {
    let req = pb::SendChatMsgReq {
        r#type: kind as i32,
        player_id: to,
        text: "hello".into(),
        expression: 0,
    };
    ask::<_, pb::SendChatMsgRsp>(c, &req).await.status
}

async fn search(c: &mut Client, name: &str) -> i32 {
    let req = pb::FriendSearchReq {
        search_args: name.into(),
    };
    ask::<_, pb::FriendSearchRsp>(c, &req).await.status
}

async fn befriend(c: &mut Client, player_id: u32) -> i32 {
    ask::<_, pb::FriendAddRsp>(c, &pb::FriendAddReq { player_id })
        .await
        .status
}

/// What a player is told they may not do, until when, and why.
fn told(f: &Frame) -> (i32, i64, String) {
    let notice: pb::ForbiddenInfoNotice = f.msg();
    assert_eq!(notice.status, Status::Ok as i32);
    let info = notice.forbidden_info.unwrap();
    (info.forbidden_type, info.end_time, info.reason)
}

/// Why the server sent the player away; the connection is closed after it.
async fn sent_away(c: &mut Client) -> i32 {
    let rsp: pb::PlayerOfflineRsp = next_named(c, "PlayerOfflineRsp").await.msg();
    assert!(c.closed().await);
    rsp.reason
}

#[tokio::test]
async fn a_banned_player_is_told_until_when_and_why_and_others_play() {
    let end = unix_now() + HOUR;
    let (srv, players) = server_with(&["hour", "good", "past", "fine"], |db, rows| {
        for (row, until) in [(0, Some(end)), (1, None), (2, Some(unix_now() - 1))] {
            db.punish(&penalty(&rows[row], PenaltyKind::Ban, until), 1)
                .unwrap();
        }
    })
    .await;
    for (n, until) in [(0, end), (1, NEVER)] {
        let rsp = knock(&srv, &players[n].0, &players[n].1).await;
        assert_eq!(rsp.status, Status::AccountBanned as i32);
        assert_eq!(rsp.ban_end_time, until);
        assert_eq!(rsp.ban_reason, "Text_Forbidden_Reason_Chat");
        assert_eq!(rsp.user_id, 0, "nobody is logged in");
    }
    for (player, token) in &players[2..] {
        login(srv.gate, player, token).await;
    }
}

#[tokio::test]
async fn a_ban_sends_away_who_is_online_until_it_is_lifted() {
    let (srv, players) = server(&["a", "b"]).await;
    let (a, token) = &players[0];
    let (mut c, _) = login(srv.gate, a, token).await;
    let (mut other, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    punish(&srv, penalty(a, PenaltyKind::Ban, None)).await;
    assert_eq!(sent_away(&mut c).await, PlayerOfflineReason::Kick as i32);
    let status = knock(&srv, a, token).await.status;
    assert_eq!(status, Status::AccountBanned as i32);
    assert_eq!(search(&mut other, "a").await, Status::Ok as i32);

    let id = a.player_id;
    operator(&srv, move |db| db.lift_penalty(id, PenaltyKind::Ban)).await;
    login(srv.gate, a, token).await;
}

#[tokio::test]
async fn a_kicked_player_goes_once_and_may_come_back() {
    let (srv, players) = server(&["a", "b", "away"]).await;
    let (a, token) = &players[0];
    let (mut c, _) = login(srv.gate, a, token).await;
    let (mut other, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let ids = [a.player_id, players[2].0.player_id];
    operator(&srv, move |db| ids.iter().try_for_each(|id| db.kick(*id))).await;
    assert_eq!(sent_away(&mut c).await, PlayerOfflineReason::Kick as i32);

    let (mut c, _) = login(srv.gate, a, token).await;
    let (mut away, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    looked_again().await;
    for c in [&mut c, &mut away, &mut other] {
        assert_eq!(search(c, "b").await, Status::Ok as i32, "still here");
    }
}

#[tokio::test]
async fn a_muted_player_cannot_chat_anywhere_until_it_is_lifted() {
    let (srv, players) = server(&["a", "b"]).await;
    let (a, token) = &players[0];
    let b = players[1].0.player_id;
    let (mut c, _) = login(srv.gate, a, token).await;
    let end = unix_now() + HOUR;
    punish(&srv, penalty(a, PenaltyKind::Mute, Some(end))).await;
    let muted = |end| {
        let kind = ForbiddenType::Muted as i32;
        (kind, end, "Text_Forbidden_Reason_Chat".to_string())
    };
    let notice = next_named(&mut c, "ForbiddenInfoNotice").await;
    assert_eq!(told(&notice), muted(end));
    let everywhere = [
        ChatChannelType::ChatChannelDefault,
        ChatChannelType::ChatChannelChatRoom,
        ChatChannelType::ChatChannelPrivate,
    ];
    for kind in everywhere {
        let status = say(&mut c, kind, b).await;
        assert_eq!(status, Status::MutedPlayerChatFail as i32, "{kind:?}");
    }
    assert_eq!(search(&mut c, "b").await, Status::Ok as i32, "only chat");
    assert_eq!(befriend(&mut c, b).await, Status::Ok as i32, "only chat");

    drop(c);
    let (mut c, notices) = login(srv.gate, a, token).await;
    let again = notices.iter().find(|f| f.name == "ForbiddenInfoNotice");
    assert_eq!(told(again.expect("told at the login")), muted(end));

    let id = a.player_id;
    operator(&srv, move |db| db.lift_penalty(id, PenaltyKind::Mute)).await;
    let (_, ended, _) = told(&next_named(&mut c, "ForbiddenInfoNotice").await);
    assert!((unix_now() - 10..=unix_now()).contains(&ended), "over now");
    let status = say(&mut c, ChatChannelType::ChatChannelChatRoom, 0).await;
    assert_eq!(status, Status::Ok as i32);
}

#[tokio::test]
async fn searching_and_adding_friends_are_kept_apart() {
    let (srv, players) = server_with(&["searches", "adds", "b"], |db, rows| {
        for (row, kind) in [(0, PenaltyKind::FriendAdd), (1, PenaltyKind::FriendSearch)] {
            db.punish(&penalty(&rows[row], kind, None), 1).unwrap();
        }
    })
    .await;
    let b = players[2].0.player_id;
    let ok = Status::Ok as i32;
    let cases = [
        (ForbiddenType::AddFriend, ok, Status::FriendAddFail as i32),
        (
            ForbiddenType::SearchFriend,
            Status::FriendSearchFail as i32,
            ok,
        ),
    ];
    looked_again().await;
    for ((player, token), (kind, searched, added)) in players.iter().zip(cases) {
        let (mut c, notices) = login(srv.gate, player, token).await;
        let notice = notices.iter().find(|f| f.name == "ForbiddenInfoNotice");
        let (told_kind, end, _) = told(notice.expect("told at the login"));
        assert_eq!((told_kind, end), (kind as i32, NEVER));
        assert_eq!(search(&mut c, "b").await, searched, "{}", player.name);
        assert_eq!(befriend(&mut c, b).await, added, "{}", player.name);
        let room = ChatChannelType::ChatChannelChatRoom;
        assert_eq!(say(&mut c, room, 0).await, ok, "{}", player.name);
    }
}

#[tokio::test]
async fn a_penalty_ends_by_itself_to_the_second() {
    let (srv, players) = server(&["a"]).await;
    let (a, token) = &players[0];
    let (mut c, _) = login(srv.gate, a, token).await;
    let end = unix_now() + 5;
    punish(&srv, penalty(a, PenaltyKind::FriendSearch, Some(end))).await;
    next_named(&mut c, "ForbiddenInfoNotice").await;
    let refused = search(&mut c, "a").await;
    assert_eq!(refused, Status::FriendSearchFail as i32);
    while unix_now() < end {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(search(&mut c, "a").await, Status::Ok as i32);
}

/// An operator changes the end: the player is told once, and not again while it stays.
#[tokio::test]
async fn a_player_is_told_of_a_change_once() {
    let (srv, players) = server(&["a", "b"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut other, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for hours in [1, 2] {
        let end = unix_now() + hours * HOUR;
        punish(&srv, penalty(&players[0].0, PenaltyKind::Mute, Some(end))).await;
        let notice = next_named(&mut c, "ForbiddenInfoNotice").await;
        assert_eq!(told(&notice).1, end);
        let wait = OUTBOX_EVERY_S * 1000 + 700;
        let more = try_named(&mut c, "ForbiddenInfoNotice", wait).await;
        assert!(more.is_none(), "told again");
    }
    let nothing = try_named(&mut other, "ForbiddenInfoNotice", 200).await;
    assert!(nothing.is_none(), "somebody else's");
}

fn about(player_id: u32, kind: ReportStatus) -> pb::ReportReq {
    pb::ReportReq {
        report_status: kind as i32,
        reported_player_id: player_id,
        chat_channel: ChatChannelType::ChatChannelChatRoom as i32,
        reason: "r".repeat(300),
        chat_content: "それ".repeat(150),
        ..Default::default()
    }
}

async fn report(c: &mut Client, req: &pb::ReportReq) -> i32 {
    ask::<_, pb::ReportRsp>(c, req).await.status
}

#[tokio::test]
async fn a_report_waits_for_the_operator_with_what_was_said() {
    let (srv, players) = server(&["a", "b"]).await;
    let ids = [players[0].0.player_id, players[1].0.player_id];
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let chat = about(ids[1], ReportStatus::ChatViolation);
    let before = unix_now();
    assert_eq!(report(&mut a, &chat).await, Status::Ok as i32);
    assert_eq!(
        report(&mut a, &chat).await,
        Status::ReportTimeLimit as i32,
        "not settled yet"
    );
    let sign = about(ids[1], ReportStatus::Sign);
    assert_eq!(
        report(&mut a, &sign).await,
        Status::Ok as i32,
        "another reason"
    );

    let mut noted = operator(&srv, |db| db.player_reports()).await;
    noted.sort_by_key(|r| r.kind);
    let kinds: Vec<i32> = noted.iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        [
            ReportStatus::ChatViolation as i32,
            ReportStatus::Sign as i32
        ]
    );
    let first = noted.remove(0);
    assert!((before..=unix_now()).contains(&first.reported));
    let wanted = PlayerReport {
        player_id: ids[1],
        reporter_id: ids[0],
        kind: ReportStatus::ChatViolation as i32,
        reported: first.reported,
        reason: "r".repeat(200),
        channel: ChatChannelType::ChatChannelChatRoom as i32,
        said: "それ".repeat(100),
    };
    assert_eq!(first, wanted);
}

#[tokio::test]
async fn reports_about_nobody_oneself_or_nothing_are_refused() {
    let (srv, players) = server(&["a", "b"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (me, b) = (players[0].0.player_id, players[1].0.player_id);
    let unlisted = pb::ReportReq {
        report_status: 99,
        ..about(b, ReportStatus::Other)
    };
    for (req, status) in [
        (
            about(9_999_999, ReportStatus::Fraud),
            Status::PlayerNotFound,
        ),
        (about(0, ReportStatus::Fraud), Status::PlayerNotFound),
        (about(me, ReportStatus::Fraud), Status::BadReq),
        (unlisted, Status::BadReq),
    ] {
        assert_eq!(report(&mut a, &req).await, status as i32, "{req:?}");
    }
    assert_eq!(operator(&srv, |db| db.player_reports()).await, []);
}
