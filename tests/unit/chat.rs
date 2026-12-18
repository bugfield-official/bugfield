//! Chat's pace (the client's own, Chat.json), its rooms and the records kept (game::chat).

use bugfield::game::chat::{CHANNEL_KEPT, History, ROOM_KEPT, ROOMS, Sent, TooMuch};
use bugfield::gamedata::chat::{Pace, Repeats};
use bugfield::proto::pb;

use crate::common::game_data;

const DEFAULT: i32 = pb::ChatChannelType::ChatChannelDefault as i32;
const ROOM: i32 = pb::ChatChannelType::ChatChannelChatRoom as i32;
const PRIVATE: i32 = pb::ChatChannelType::ChatChannelPrivate as i32;

/// Chat.json's pace per channel type, as the client checks it.
#[test]
fn each_channel_type_has_the_clients_pace() {
    let rules = &game_data().chat;
    let repeats = Some(Repeats {
        times: 3,
        window_ms: 90_000,
    });
    let pace = |interval_ms, repeats| {
        Some(Pace {
            interval_ms,
            repeats,
        })
    };
    assert_eq!(
        rules.pace(DEFAULT),
        pace(1000, repeats),
        "the scene channel"
    );
    assert_eq!(rules.pace(ROOM), pace(3000, repeats), "a chat room");
    assert_eq!(
        rules.pace(PRIVATE),
        pace(1000, None),
        "private: no repeat check"
    );
    assert_eq!(rules.pace(99), None);
}

const PACE: Pace = Pace {
    interval_ms: 1000,
    repeats: Some(Repeats {
        times: 3,
        window_ms: 90_000,
    }),
};

#[test]
fn a_message_waits_its_interval_after_the_last_of_its_kind() {
    let mut sent = Sent::default();
    assert_eq!(sent.allow(DEFAULT, "a", PACE, 0), Ok(()));
    assert_eq!(sent.allow(DEFAULT, "b", PACE, 999), Err(TooMuch::Fast));
    assert_eq!(sent.allow(PRIVATE, "b", PACE, 999), Ok(()), "another kind");
    assert_eq!(
        sent.allow(DEFAULT, "b", PACE, 1000),
        Ok(()),
        "a refusal keeps no pace"
    );
    assert_eq!(sent.allow(DEFAULT, "c", PACE, 1500), Err(TooMuch::Fast));
}

#[test]
fn the_same_text_goes_at_most_times_in_its_window() {
    let mut sent = Sent::default();
    for t in [0, 1000, 2000] {
        assert_eq!(sent.allow(DEFAULT, "hi", PACE, t), Ok(()), "at {t}");
    }
    assert_eq!(
        sent.allow(DEFAULT, "hi", PACE, 3000),
        Err(TooMuch::Repeated)
    );
    assert_eq!(
        sent.allow(DEFAULT, "other", PACE, 3000),
        Ok(()),
        "other text"
    );
    assert_eq!(
        sent.allow(DEFAULT, "hi", PACE, 89_999),
        Err(TooMuch::Repeated)
    );
    assert_eq!(
        sent.allow(DEFAULT, "hi", PACE, 90_000),
        Ok(()),
        "the first left the window"
    );
    for t in [91_000, 92_000, 93_000] {
        assert_eq!(
            sent.allow(DEFAULT, "", PACE, t),
            Ok(()),
            "a sticker repeats nothing"
        );
    }
    let no_repeats = Pace {
        repeats: None,
        ..PACE
    };
    for t in [0, 1000, 2000, 3000, 4000] {
        assert_eq!(
            sent.allow(PRIVATE, "hi", no_repeats, t),
            Ok(()),
            "unchecked at {t}"
        );
    }
}

fn said(at_ms: i64) -> pb::ChatMsgData {
    pb::ChatMsgData {
        text: format!("at {at_ms}"),
        send_time: at_ms,
        ..Default::default()
    }
}

/// A scene channel keeps its newest 101 messages and a chat room its newest 301,
/// however long ago they were said.
#[test]
fn records_keep_the_newest_101_and_301() {
    assert_eq!((CHANNEL_KEPT, ROOM_KEPT), (101, 301));
    let mut h = History::default();
    for t in 0..=CHANNEL_KEPT as i64 {
        h.keep_in_channel((1, 10), said(t));
    }
    for t in 0..=ROOM_KEPT as i64 {
        h.keep_in_room(39, said(t));
    }
    let channel = h.channel((1, 10));
    assert_eq!(channel.len(), CHANNEL_KEPT);
    assert_eq!(
        (channel[0].send_time, channel[CHANNEL_KEPT - 1].send_time),
        (1, CHANNEL_KEPT as i64),
        "the oldest went"
    );
    let room = h.room(39);
    assert_eq!((room.len(), room[0].send_time), (ROOM_KEPT, 1));
    assert!(h.channel((1, 11)).is_empty() && h.room(40).is_empty());
}

#[test]
fn chat_rooms_are_the_ones_the_clients_box_takes() {
    assert_eq!(ROOMS, 1..=9999);
}

/// The room a login fills: the one with the most players short of `fill`, the lowest number
/// among equals; none when nobody is in a room.
#[test]
fn the_fullest_room_short_of_the_fill_is_picked() {
    let mut h = History::default();
    assert_eq!(h.fullest_room(3), None, "nobody in a room");
    for (player, room) in [
        (1, 50),
        (2, 50),
        (3, 40),
        (4, 40),
        (5, 9),
        (6, 70),
        (7, 70),
        (8, 70),
    ] {
        h.join_room(player, room);
    }
    assert_eq!(
        h.fullest_room(3),
        Some(40),
        "70 is full (3); 40 and 50 tie: the lower"
    );
    assert_eq!(h.fullest_room(4), Some(70));
    assert_eq!(h.fullest_room(2), Some(9), "only room 9 is short of 2");
    assert_eq!(h.fullest_room(1), None, "every room has someone");
    h.leave(8);
    assert_eq!(
        h.fullest_room(3),
        Some(40),
        "70 has two now: ties with 40 and 50"
    );
}
