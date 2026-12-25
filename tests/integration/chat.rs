//! Chat: the scene channel, chat rooms and private messages (the sender gets only the reply;
//! the others get the notice).

use std::time::Duration;

use bugfield::proto::{Status, pb};

use crate::common::{
    CHAR, Client, SECOND, auto_join, enter_field, give, login, next_named, server, server_with,
    wear_badge,
};

const DEFAULT: i32 = pb::ChatChannelType::ChatChannelDefault as i32;
const ROOM: i32 = pb::ChatChannelType::ChatChannelChatRoom as i32;
const PRIVATE: i32 = pb::ChatChannelType::ChatChannelPrivate as i32;

async fn say(c: &mut Client, r#type: i32, player_id: u32, text: &str) -> pb::SendChatMsgRsp {
    c.send(&pb::SendChatMsgReq {
        r#type,
        player_id,
        text: text.into(),
        expression: 0,
    })
    .await;
    next_named(c, "SendChatMsgRsp").await.msg()
}

/// Wait out the client's pace in the scene channel and private chat (Chat.json IntervalSeconds
/// 1): a test sends no faster than the client would.
async fn pace() {
    tokio::time::sleep(Duration::from_millis(1050)).await;
}

/// The next chat notice within a second, if any.
async fn heard(c: &mut Client) -> Option<pb::ChatMsgNotice> {
    let until = tokio::time::Instant::now() + Duration::from_secs(1);
    while let Some(f) = c.try_recv(until - tokio::time::Instant::now()).await {
        if f.name == "ChatMsgNotice" {
            return Some(f.msg());
        }
    }
    None
}

#[tokio::test]
async fn the_scene_channel_hears_a_message_and_newcomers_get_the_record() {
    let (srv, players) = server(&["a", "b", "c"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut a).await;
    enter_field(&mut b).await;

    let rsp = say(&mut a, DEFAULT, 0, "hello").await;
    assert_eq!(
        (rsp.status, rsp.text.as_str()),
        (Status::Ok as i32, "hello")
    );
    let n = heard(&mut b).await.expect("b hears it");
    let m = n.msg.unwrap();
    assert_eq!(
        (n.r#type, m.player_id, m.name.as_str(), m.text.as_str()),
        (
            DEFAULT,
            players[0].0.player_id,
            players[0].0.name.as_str(),
            "hello"
        )
    );
    assert!(
        heard(&mut a).await.is_none(),
        "the sender gets no notice of their own message"
    );

    let (mut c, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    auto_join(&mut c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let rec = next_named(&mut c, "ChatMsgRecordInitNotice")
        .await
        .msg::<pb::ChatMsgRecordInitNotice>();
    assert_eq!(
        rec.msg.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["hello"]
    );

    // Nothing to say is refused.
    assert_eq!(
        say(&mut a, DEFAULT, 0, "  ").await.status,
        Status::BadReq as i32
    );
}

#[tokio::test]
async fn a_chat_room_is_shared_by_number() {
    let (srv, players) = server(&["a", "b"]).await;
    let (mut a, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(
        frames.iter().any(|f| f.name == "ChangeChatChannelRsp"),
        "a room at login"
    );
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for c in [&mut a, &mut b] {
        c.send(&pb::ChangeChatChannelReq { channel_id: 77 }).await;
        let r = next_named(c, "ChangeChatChannelRsp")
            .await
            .msg::<pb::ChangeChatChannelRsp>();
        assert_eq!(r.channel_id, 77);
    }
    assert_eq!(
        say(&mut a, ROOM, 0, "room!").await.status,
        Status::Ok as i32
    );
    let n = heard(&mut b).await.expect("b is in room 77");
    assert_eq!((n.r#type, n.msg.unwrap().text.as_str()), (ROOM, "room!"));
}

#[tokio::test]
async fn private_messages_reach_players_online_or_later() {
    let (srv, players) = server(&["a", "b"]).await;
    let (a_id, b_id) = (players[0].0.player_id, players[1].0.player_id);
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    // b is offline: kept, listed at b's login, shown when b opens the conversation.
    assert_eq!(
        say(&mut a, PRIVATE, b_id, "while you were away")
            .await
            .status,
        Status::Ok as i32
    );
    let (mut b, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    let offline = frames
        .iter()
        .find(|f| f.name == "PrivateChatOfflineNotice")
        .unwrap()
        .msg::<pb::PrivateChatOfflineNotice>();
    assert_eq!(
        offline
            .offline_msg
            .iter()
            .map(|o| o.player_id)
            .collect::<Vec<_>>(),
        [a_id]
    );

    // b is online now: it arrives at once.
    pace().await;
    assert_eq!(
        say(&mut a, PRIVATE, b_id, "now?").await.status,
        Status::Ok as i32
    );
    let n = heard(&mut b).await.expect("delivered");
    assert_eq!((n.r#type, n.msg.unwrap().text.as_str()), (PRIVATE, "now?"));

    b.send(&pb::PrivateChatMsgRecordReq {
        target_player_id: a_id,
    })
    .await;
    let rec = next_named(&mut b, "PrivateChatMsgRecordRsp")
        .await
        .msg::<pb::PrivateChatMsgRecordRsp>();
    let texts: Vec<_> = rec.msg_record.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["while you were away", "now?"]);

    drop(b);
    let (_b, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    let offline = frames
        .iter()
        .find(|f| f.name == "PrivateChatOfflineNotice")
        .unwrap()
        .msg::<pb::PrivateChatOfflineNotice>();
    assert!(
        offline.offline_msg.is_empty(),
        "read when the conversation was opened"
    );

    pace().await;
    assert_eq!(
        say(&mut a, PRIVATE, 4_000_000_000, "nobody").await.status,
        Status::PlayerNotFound as i32
    );
}

/// A message shows the badge the sender's team leader wears (none if the leader wears none),
/// and the new leader's once the team changes.
#[tokio::test]
async fn a_message_shows_the_team_leaders_badge() {
    let (srv, players) = server_with(&["a", "b"], |db, p| {
        wear_badge(db, p[0].player_id, SECOND, 5_001);
    })
    .await;
    let b_id = players[1].0.player_id;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let mut badge_heard = async |a: &mut Client, text: &str| {
        pace().await;
        assert_eq!(say(a, PRIVATE, b_id, text).await.status, Status::Ok as i32);
        heard(&mut b).await.expect("delivered").msg.unwrap().badge
    };
    assert_eq!(
        badge_heard(&mut a, "first").await,
        0,
        "the leader wears none"
    );
    a.send(&pb::UpdateTeamReq {
        char1: SECOND,
        char2: CHAR,
        char3: 0,
    })
    .await;
    let r = next_named(&mut a, "UpdateTeamRsp")
        .await
        .msg::<pb::UpdateTeamRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        badge_heard(&mut a, "second").await,
        5_001,
        "the new leader's"
    );
}

async fn block(c: &mut Client, player_id: u32, is_remove: bool) {
    c.send(&pb::FriendBlackReq {
        player_id,
        is_remove,
    })
    .await;
    let r = next_named(c, "FriendBlackRsp")
        .await
        .msg::<pb::FriendBlackRsp>();
    assert_eq!(r.status, Status::Ok as i32);
}

/// The private conversation between two players, as `c` reads it.
async fn conversation(c: &mut Client, with: u32) -> Vec<String> {
    c.send(&pb::PrivateChatMsgRecordReq {
        target_player_id: with,
    })
    .await;
    let rec = next_named(c, "PrivateChatMsgRecordRsp")
        .await
        .msg::<pb::PrivateChatMsgRecordRsp>();
    rec.msg_record.into_iter().map(|m| m.text).collect()
}

/// Chat_Text_MaxCount (180) characters, counted as characters, not bytes; longer is refused
/// and nobody hears it.
#[tokio::test]
async fn a_message_takes_up_to_180_characters() {
    let (srv, players) = server(&["a", "b"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut a).await;
    enter_field(&mut b).await;
    for (text, status, why) in [
        ("x".repeat(180), Status::Ok, "180 letters"),
        (
            "字".repeat(180),
            Status::Ok,
            "180 characters of 3 bytes each",
        ),
        ("x".repeat(181), Status::IllegalLen, "181"),
        ("字".repeat(181), Status::IllegalLen, "181 characters"),
    ] {
        pace().await;
        let rsp = say(&mut a, DEFAULT, 0, &text).await;
        assert_eq!(rsp.status, status as i32, "{why}");
        let n = heard(&mut b).await;
        match status {
            Status::Ok => assert_eq!(n.unwrap().msg.unwrap().text, text, "{why}"),
            _ => assert!(n.is_none(), "{why}: not heard"),
        }
    }
    let b_id = players[1].0.player_id;
    let rsp = say(&mut a, PRIVATE, b_id, &"x".repeat(181)).await;
    assert_eq!(rsp.status, Status::IllegalLen as i32, "private too");
    assert!(
        conversation(&mut b, players[0].0.player_id)
            .await
            .is_empty()
    );
}

/// The client's own pace (Chat.json, which it checks before sending): a message sooner than a
/// second after the last in the scene channel, or the same text a fourth time in 90 s, is
/// dropped (IGNORE) and nobody hears it. Each channel type keeps its own pace; a refused message
/// doesn't count; a sticker repeats nothing.
#[tokio::test]
async fn messages_faster_or_more_repeated_than_the_clients_pace_are_dropped() {
    let (srv, players) = server(&["a", "b"]).await;
    let b_id = players[1].0.player_id;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut a).await;
    enter_field(&mut b).await;

    assert_eq!(
        say(&mut a, DEFAULT, 0, "one").await.status,
        Status::Ok as i32
    );
    assert!(heard(&mut b).await.is_some());
    let rsp = say(&mut a, DEFAULT, 0, "two").await;
    assert_eq!(rsp.status, Status::Ignore as i32, "within a second");
    assert!(heard(&mut b).await.is_none(), "dropped");
    let private = say(&mut a, PRIVATE, b_id, "private").await;
    assert_eq!(
        private.status,
        Status::Ok as i32,
        "another channel type, its own pace"
    );
    heard(&mut b).await;

    // The same text: three times in 90 s, not a fourth.
    for n in 1..=2 {
        pace().await;
        let rsp = say(&mut a, DEFAULT, 0, "one").await;
        assert_eq!(rsp.status, Status::Ok as i32, "repeat {n}");
        assert!(heard(&mut b).await.is_some());
    }
    pace().await;
    let rsp = say(&mut a, DEFAULT, 0, "one").await;
    assert_eq!(rsp.status, Status::Ignore as i32, "a fourth time");
    assert!(heard(&mut b).await.is_none());
    let other = say(&mut a, DEFAULT, 0, "something else").await;
    assert_eq!(
        other.status,
        Status::Ok as i32,
        "a refused message keeps no pace"
    );
    heard(&mut b).await;
    pace().await;
    for n in 1..=4 {
        let sticker = pb::SendChatMsgReq {
            r#type: DEFAULT,
            expression: 102,
            ..Default::default()
        };
        a.send(&sticker).await;
        let rsp = next_named(&mut a, "SendChatMsgRsp")
            .await
            .msg::<pb::SendChatMsgRsp>();
        assert_eq!(rsp.status, Status::Ok as i32, "sticker {n}");
        pace().await;
    }
}

/// A chat room's pace is three seconds (Chat.json ChatRoom IntervalSeconds 3).
#[tokio::test]
async fn a_chat_room_takes_a_message_every_three_seconds() {
    let (srv, players) = server(&["a"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    a.send(&pb::ChangeChatChannelReq { channel_id: 39 }).await;
    next_named(&mut a, "ChangeChatChannelRsp").await;
    assert_eq!(say(&mut a, ROOM, 0, "hi").await.status, Status::Ok as i32);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(
        say(&mut a, ROOM, 0, "again").await.status,
        Status::Ignore as i32
    );
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert_eq!(
        say(&mut a, ROOM, 0, "again").await.status,
        Status::Ok as i32
    );
}

/// A player who blocked the sender gets no private message from them, online or not
/// (FRIEND_BLACK); unblocked, they do. The sender's own block list doesn't stop them writing.
#[tokio::test]
async fn private_messages_to_a_player_who_blocked_me_are_refused() {
    let (srv, players) = server(&["a", "b"]).await;
    let (a_id, b_id) = (players[0].0.player_id, players[1].0.player_id);
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    block(&mut b, a_id, false).await;
    let rsp = say(&mut a, PRIVATE, b_id, "online").await;
    assert_eq!(rsp.status, Status::FriendBlack as i32, "b online");
    assert!(heard(&mut b).await.is_none());

    drop(b);
    pace().await;
    let rsp = say(&mut a, PRIVATE, b_id, "offline").await;
    assert_eq!(rsp.status, Status::FriendBlack as i32, "b offline");
    let (mut b, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    let offline = frames
        .iter()
        .find(|f| f.name == "PrivateChatOfflineNotice")
        .unwrap()
        .msg::<pb::PrivateChatOfflineNotice>();
    assert!(offline.offline_msg.is_empty(), "nothing waits for b");
    assert!(conversation(&mut b, a_id).await.is_empty());

    // b writes to a, whom b blocked: allowed.
    assert_eq!(
        say(&mut b, PRIVATE, a_id, "from b").await.status,
        Status::Ok as i32
    );
    assert!(heard(&mut a).await.is_some());

    block(&mut b, a_id, true).await;
    pace().await;
    assert_eq!(
        say(&mut a, PRIVATE, b_id, "unblocked").await.status,
        Status::Ok as i32
    );
    let n = heard(&mut b).await.expect("delivered");
    assert_eq!(n.msg.unwrap().text, "unblocked");
    assert_eq!(conversation(&mut b, a_id).await, ["from b", "unblocked"]);
}

/// Chat rooms are 1-9999, as the client's channel box takes them; any other number is
/// CHAT_CHANNEL_NOT_EXIST, and the room stays.
#[tokio::test]
async fn chat_rooms_are_1_to_9999() {
    let (srv, players) = server(&["a"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    async fn change(c: &mut Client, channel_id: u32) -> pb::ChangeChatChannelRsp {
        c.send(&pb::ChangeChatChannelReq { channel_id }).await;
        next_named(c, "ChangeChatChannelRsp").await.msg()
    }
    for room in [1, 9999] {
        let r = change(&mut a, room).await;
        assert_eq!((r.status, r.channel_id), (Status::Ok as i32, room));
        next_named(&mut a, "ChatMsgRecordInitNotice").await;
    }
    for room in [0, 10_000, 1_000_000, u32::MAX] {
        let r = change(&mut a, room).await;
        assert_eq!(r.status, Status::ChatChannelNotExist as i32, "room {room}");
    }
    assert_eq!(
        say(&mut a, ROOM, 0, "still in 9999").await.status,
        Status::Ok as i32
    );
}

/// A channel type the protocol lacks is BAD_REQ, not world chat; the server's own channels and
/// the ones not built are MODULE_CLOSE; nobody hears any of them.
#[tokio::test]
async fn only_the_chat_channels_players_use_are_taken() {
    let (srv, players) = server(&["a", "b"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut a).await;
    enter_field(&mut b).await;
    let closed = [3, 4, 5, 6, 7].map(|t| (t, Status::ModuleClose));
    for (kind, status) in [
        (8, Status::BadReq),
        (42, Status::BadReq),
        (-1, Status::BadReq),
    ]
    .into_iter()
    .chain(closed)
    {
        let rsp = say(&mut a, kind, 0, "hello?").await;
        assert_eq!(rsp.status, status as i32, "channel type {kind}");
    }
    assert!(heard(&mut b).await.is_none(), "nobody heard");
}

/// The world chat room a login lands in (ChangeChatChannelRsp among the login's frames).
fn login_room(frames: &[crate::common::Frame]) -> u32 {
    frames
        .iter()
        .find(|f| f.name == "ChangeChatChannelRsp")
        .expect("the login names a room")
        .msg::<pb::ChangeChatChannelRsp>()
        .channel_id
}

/// A login lands in a world chat room others use, never the player's own channel (a plaza's is
/// their UID): room 1 when nobody is in a room, else the fullest; world chat then reaches
/// players in other scene channels.
#[tokio::test]
async fn a_login_lands_in_the_world_room_others_use() {
    let (srv, players) = server(&["a", "b"]).await;
    let (mut a, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        login_room(&frames),
        bugfield::game::chat::FIRST_ROOM,
        "nobody in a room"
    );
    a.send(&pb::ChangeChatChannelReq { channel_id: 39 }).await;
    next_named(&mut a, "ChangeChatChannelRsp").await;
    let (mut b, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(login_room(&frames), 39, "where a is, not b's plaza channel");
    enter_field(&mut a).await; // `a` in a field, `b` in their plaza: different scene channels
    assert_eq!(
        say(&mut a, ROOM, 0, "world hello").await.status,
        Status::Ok as i32
    );
    let n = heard(&mut b).await.expect("b hears world chat");
    assert_eq!(
        (n.r#type, n.msg.unwrap().text.as_str()),
        (ROOM, "world hello")
    );
}

/// Back within ChatReturnLastChannelDuration (30 minutes): the room the player was last in, even
/// when another is fuller; away longer: the fullest room.
#[tokio::test]
async fn a_player_back_within_half_an_hour_returns_to_their_room() {
    use bugfield::game::chat::LAST_ROOM;
    use bugfield::game::scene::LAST_LOGOUT;
    let (srv, players) = server_with(&["back", "away", "busy"], |db, rows| {
        let ago = |m: i64| bugfield::log::unix_now() - m * 60;
        db.put_counter(rows[0].player_id, LAST_ROOM, 77).unwrap();
        db.put_counter(rows[0].player_id, LAST_LOGOUT, ago(29))
            .unwrap();
        db.put_counter(rows[1].player_id, LAST_ROOM, 77).unwrap();
        db.put_counter(rows[1].player_id, LAST_LOGOUT, ago(31))
            .unwrap();
    })
    .await;
    let (mut busy, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    busy.send(&pb::ChangeChatChannelReq { channel_id: 39 })
        .await;
    next_named(&mut busy, "ChangeChatChannelRsp").await;
    let (_back, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(login_room(&frames), 77, "29 minutes away: their room");
    let (_away, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(login_room(&frames), 39, "31 minutes away: the fullest room");
}

/// A sticker everyone has, one an item unlocks, and that item's own number.
const FREE: u32 = 102;
const LOCKED: u32 = 641_051;

async fn stick(c: &mut Client, r#type: i32, player_id: u32, expression: u32) -> i32 {
    c.send(&pb::SendChatMsgReq {
        r#type,
        player_id,
        expression,
        ..Default::default()
    })
    .await;
    let r: pb::SendChatMsgRsp = next_named(c, "SendChatMsgRsp").await.msg();
    r.status
}

/// A sticker the sender has not unlocked is refused in every kind of chat, reaches nobody and
/// keeps no pace; one that is unlocked, or everyone's, goes through.
#[tokio::test]
async fn only_unlocked_stickers_are_sent() {
    let (srv, players) = server_with(&["a", "b", "owner"], |db, rows| {
        give(db, rows[2].player_id, LOCKED, 1)
    })
    .await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let (mut owner, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    for c in [&mut a, &mut b, &mut owner] {
        enter_field(c).await;
    }
    let (ok, locked) = (Status::Ok as i32, Status::ActionNotUnlock as i32);
    let to = players[1].0.player_id;
    // Locked, unknown to the game, and an action's number.
    for sticker in [LOCKED, 999_999, 3010] {
        for (kind, player) in [(DEFAULT, 0), (ROOM, 0), (PRIVATE, to)] {
            let got = stick(&mut a, kind, player, sticker).await;
            assert_eq!(got, locked, "sticker {sticker}, chat {kind}");
        }
    }
    assert!(heard(&mut b).await.is_none(), "nobody saw them");

    assert_eq!(stick(&mut a, DEFAULT, 0, FREE).await, ok, "at once after");
    let seen = heard(&mut b).await.expect("everyone's sticker");
    assert_eq!(seen.msg.unwrap().expression, FREE);
    assert_eq!(stick(&mut owner, DEFAULT, 0, LOCKED).await, ok);
    let seen = heard(&mut b).await.expect("the owner's sticker");
    assert_eq!(seen.msg.unwrap().expression, LOCKED);
}
