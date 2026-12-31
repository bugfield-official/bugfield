//! Chat.
//!
//!   SendChatMsgReq{type, playerId, text, expression}  (a sticker is an expression, no text)
//!     Default   the scene channel: ChatMsgNotice to its other players; its last 101 messages
//!               are kept and sent on entering it (ChatMsgRecordInitNotice).
//!     ChatRoom  the player's chat room (by number, ChangeChatChannelReq): ChatMsgNotice to the
//!               other players in it; its last 301 are kept and sent when joining it.
//!     Private   to `playerId`, online or not (they get it at once, or listed at their next
//!               login in PrivateChatOfflineNotice); kept for both (PrivateChatMsgRecordReq).
//!     -> SendChatMsgRsp{text} to the sender only, who never gets their own notice. The text is
//!        what the others read: listed words are masked (game::words).
//!   ChangeChatChannelReq{channel_id} -> the room changed, then its record; rooms are 1-9999
//!     (ROOMS, the client's channel box), any other CHAT_CHANNEL_NOT_EXIST.
//!   PrivateChatMsgRecordReq{targetPlayerId} -> the conversation (newest 101), now read.
//!
//! At login, after the scene: ChangeChatChannelRsp (the world chat room, login_room), the
//! channel's record, the room's record. Not built: chat in teams, guilds and the horn.
//!
//! Refused: a muted player's MUTED_PLAYER_CHAT_FAIL (game::moderation); a message with neither text
//! nor sticker BAD_REQ; a sticker the player has not unlocked ACTION_NOT_UNLOCK (game::actions; the
//! client offers none of them); text longer than Chat_Text_MaxCount characters ILLEGAL_LEN; sooner
//! after the last message of its channel type than Chat.json's IntervalSeconds, or a text sent
//! RepeatedTimes in RepeatedTime already, IGNORE (the client checks the same before sending and
//! shows its own "too fast" / "repeated" tips, so only a changed client gets this; the game has no
//! status code for it); to a player who blocked the sender FRIEND_BLACK; to no player
//! PLAYER_NOT_FOUND; a channel type the protocol lacks BAD_REQ; System, Notice, Team, Guild and
//! Horn MODULE_CLOSE. Records are kept however long a channel or room is quiet.

use std::collections::{HashMap, VecDeque};

use prost::Message;

use super::world::ChannelKey;
use super::{
    Ctx, Game, HandlerResult, PlayerState, Refused, actions, friend, friendship, moderation,
    quests, refuse,
};
use crate::ensure;
use crate::gamedata::chat::Pace;
use crate::log::unix_ms;
use crate::proto::Status;
use crate::proto::pb::{self, ChatChannelType as Kind};
use crate::store::PenaltyKind;

/// The records kept and sent: a scene channel's and a conversation's newest
/// 101 (GlobalConfig ChatMsgRecordLimit 100, and one more), a chat room's 301.
pub const CHANNEL_KEPT: usize = 101;
pub const ROOM_KEPT: usize = 301;
/// Chat room numbers the client's channel box takes (UIChangeChannelSystem: 1 - 9999).
pub const ROOMS: std::ops::RangeInclusive<u32> = 1..=9999;
/// GlobalConfig ChatReturnLastChannelDuration and ChatChannelDefaultPlayerNum, if it lacks them.
const RETURN_S: i64 = 1800;
const ROOM_FILL: usize = 200;
/// The room a player is put in when no room has anyone.
pub const FIRST_ROOM: u32 = 1;
/// Counter: the world chat room the player was last in.
pub const LAST_ROOM: &str = "chat_room";
/// GlobalConfig Chat_Text_MaxCount, if it lacks it: the shipped one.
const TEXT_MAX: usize = 180;
/// Why a message may not go yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooMuch {
    /// Sooner after the last one in its channel type than the pace allows.
    Fast,
    /// The same text as often as the pace allows within its window already.
    Repeated,
}

/// What a connection sent lately, per channel type: when it last sent, and the texts it sent
/// within the repeat window.
#[derive(Debug, Default)]
pub struct Sent {
    by_kind: HashMap<i32, Recent>,
}

#[derive(Debug, Default)]
struct Recent {
    last_ms: Option<i64>,
    texts: VecDeque<(i64, String)>,
}

impl Sent {
    /// Whether a message of channel type `kind` saying `text` may go at `now_ms` under `pace`
    /// (gamedata::chat, the client's own rule); counted if so. Repeats count only text: a
    /// sticker alone repeats nothing.
    pub fn allow(&mut self, kind: i32, text: &str, pace: Pace, now_ms: i64) -> Result<(), TooMuch> {
        let r = self.by_kind.entry(kind).or_default();
        if r.last_ms.is_some_and(|t| now_ms - t < pace.interval_ms) {
            return Err(TooMuch::Fast);
        }
        let repeats = pace.repeats.filter(|_| !text.is_empty());
        if let Some(rep) = repeats {
            r.texts.retain(|(t, _)| now_ms - t < rep.window_ms);
            let same = r.texts.iter().filter(|(_, x)| x == text).count();
            if same >= rep.times as usize {
                return Err(TooMuch::Repeated);
            }
            r.texts.push_back((now_ms, text.to_owned()));
        }
        r.last_ms = Some(now_ms);
        Ok(())
    }
}

/// What the world keeps of chat: the newest messages per scene channel and per chat room, and
/// which room each online player is in.
#[derive(Debug, Default)]
pub struct History {
    channels: HashMap<ChannelKey, VecDeque<pb::ChatMsgData>>,
    rooms: HashMap<u32, VecDeque<pb::ChatMsgData>>,
    room_of: HashMap<u32, u32>,
}

fn keep(list: &mut VecDeque<pb::ChatMsgData>, msg: pb::ChatMsgData, max: usize) {
    if list.len() == max {
        list.pop_front();
    }
    list.push_back(msg);
}

impl History {
    pub fn channel(&self, key: ChannelKey) -> Vec<pb::ChatMsgData> {
        self.channels
            .get(&key)
            .map(|l| l.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn room(&self, room: u32) -> Vec<pb::ChatMsgData> {
        self.rooms
            .get(&room)
            .map(|l| l.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// How many different players for whom `present` holds wrote in a scene channel at
    /// `since_ms` or later (game::hot).
    pub fn chatters(&self, key: ChannelKey, since_ms: i64, present: impl Fn(u32) -> bool) -> usize {
        let Some(list) = self.channels.get(&key) else {
            return 0;
        };
        let mut who: Vec<u32> = (list.iter())
            .filter(|m| m.send_time >= since_ms && present(m.player_id))
            .map(|m| m.player_id)
            .collect();
        who.sort_unstable();
        who.dedup();
        who.len()
    }

    /// A message said in a scene channel, kept with its newest CHANNEL_KEPT.
    pub fn keep_in_channel(&mut self, key: ChannelKey, msg: pb::ChatMsgData) {
        keep(self.channels.entry(key).or_default(), msg, CHANNEL_KEPT);
    }

    /// A message said in a chat room, kept with its newest ROOM_KEPT.
    pub fn keep_in_room(&mut self, room: u32, msg: pb::ChatMsgData) {
        keep(self.rooms.entry(room).or_default(), msg, ROOM_KEPT);
    }

    pub fn join_room(&mut self, player_id: u32, room: u32) {
        self.room_of.insert(player_id, room);
    }

    pub fn leave(&mut self, player_id: u32) {
        self.room_of.remove(&player_id);
    }

    /// The room with the most players short of `fill` (the lowest number among equals), if any
    /// room has a player.
    pub fn fullest_room(&self, fill: usize) -> Option<u32> {
        let mut counts: HashMap<u32, usize> = HashMap::new();
        for &room in self.room_of.values() {
            *counts.entry(room).or_default() += 1;
        }
        (counts.into_iter())
            .filter(|&(_, n)| n < fill)
            .max_by_key(|&(room, n)| (n, std::cmp::Reverse(room)))
            .map(|(room, _)| room)
    }

    fn in_room(&self, room: u32) -> impl Iterator<Item = u32> + '_ {
        self.room_of
            .iter()
            .filter(move |(_, r)| **r == room)
            .map(|(p, _)| *p)
    }
}

/// The player as a message shows them.
fn from(p: &PlayerState, text: String, expression: u32) -> pb::ChatMsgData {
    pb::ChatMsgData {
        player_id: p.id(),
        head: p.row.head,
        badge: friend::badge(p.leader()),
        name: p.row.name.clone(),
        text,
        expression,
        send_time: unix_ms(),
        avatar_frame: p.profile.appearance.as_ref().map_or(0, |a| a.avatar_frame),
    }
}

fn notice(kind: Kind, msg: &pb::ChatMsgData) -> pb::ChatMsgNotice {
    pb::ChatMsgNotice {
        status: Status::Ok as i32,
        r#type: kind as i32,
        msg: Some(msg.clone()),
    }
}

pub fn record(kind: Kind, msg: Vec<pb::ChatMsgData>) -> pb::ChatMsgRecordInitNotice {
    pb::ChatMsgRecordInitNotice {
        status: Status::Ok as i32,
        r#type: kind as i32,
        msg,
    }
}

pub fn send(ctx: &mut Ctx, req: pb::SendChatMsgReq) -> HandlerResult {
    moderation::allowed(ctx, PenaltyKind::Mute, Status::MutedPlayerChatFail)?;
    ensure!(
        !req.text.trim().is_empty() || req.expression != 0,
        Status::BadReq,
        "an empty message"
    );
    let Ok(kind) = Kind::try_from(req.r#type) else {
        return refuse(Status::BadReq, format!("chat channel type {}", req.r#type));
    };
    let max = (ctx.data().items.global_number("Chat_Text_MaxCount"))
        .map_or(TEXT_MAX, |n| n.max(0) as usize);
    let n = req.text.chars().count();
    ensure!(
        n <= max,
        Status::IllegalLen,
        "a message of {n} characters (at most {max})"
    );
    ensure!(
        req.expression == 0 || actions::may_send(ctx.player, ctx.data(), req.expression),
        Status::ActionNotUnlock,
        "sticker {} is not unlocked",
        req.expression
    );
    if let Some(pace) = ctx.data().chat.pace(req.r#type) {
        let pacing = ctx
            .session
            .chat_sent
            .allow(req.r#type, &req.text, pace, unix_ms());
        ensure!(
            pacing.is_ok(),
            Status::Ignore,
            "{pacing:?} for channel type {} ({pace:?})",
            req.r#type
        );
    }
    let me = ctx.player.id();
    let text = ctx.world.words.words.masked(&req.text);
    let msg = from(ctx.player, text.clone(), req.expression);
    match kind {
        Kind::ChatChannelDefault => {
            if let Some(key) = ctx.world.location(me) {
                let n = notice(Kind::ChatChannelDefault, &msg);
                let others: Vec<u32> = ctx.world.members(key).filter(|p| *p != me).collect();
                for p in others {
                    ctx.world.tell(p, &n);
                }
                ctx.world.chat.keep_in_channel(key, msg);
            }
        }
        Kind::ChatChannelChatRoom => {
            let Some(&room) = ctx.world.chat.room_of.get(&me) else {
                return refuse(Status::BadReq, "in no chat room");
            };
            let n = notice(Kind::ChatChannelChatRoom, &msg);
            let others: Vec<u32> = ctx.world.chat.in_room(room).filter(|p| *p != me).collect();
            for p in others {
                ctx.world.tell(p, &n);
            }
            ctx.world.chat.keep_in_room(room, msg);
        }
        Kind::ChatChannelPrivate => {
            let to = req.player_id;
            ensure!(
                to != me && ctx.world.known(to).is_some(),
                Status::PlayerNotFound,
                "no player {to} to write to"
            );
            friendship::blocked_by(ctx, to, move |ctx, blocked| {
                if blocked {
                    let why = Refused::new(Status::FriendBlack, format!("player {to} blocked me"));
                    return ctx.refused("SendChatMsgReq", why, |status| pb::SendChatMsgRsp {
                        status,
                        ..Default::default()
                    });
                }
                ctx.world.tell(to, &notice(Kind::ChatChannelPrivate, &msg));
                let (data, at) = (msg.encode_to_vec(), msg.send_time);
                ctx.uow.push(move |db| db.add_private(me, to, at, &data));
                sent(ctx, text, req.expression);
            });
            return Ok(());
        }
        other => {
            return refuse(
                Status::ModuleClose,
                format!("chat channel {} is not built", other.as_str_name()),
            );
        }
    }
    sent(ctx, text, req.expression);
    Ok(())
}

/// A message went out: the sender's reply, and a sticker counted for quests.
fn sent(ctx: &mut Ctx, text: String, expression: u32) {
    ctx.reply(&pb::SendChatMsgRsp {
        status: Status::Ok as i32,
        text,
    });
    if expression != 0 {
        quests::on(ctx, quests::Event::Emoji); // SendChatMsgReq{expression 102} moves 522001
    }
}

pub fn change_room(ctx: &mut Ctx, req: pb::ChangeChatChannelReq) -> HandlerResult {
    ensure!(
        ROOMS.contains(&req.channel_id),
        Status::ChatChannelNotExist,
        "chat room {} (rooms are {ROOMS:?})",
        req.channel_id
    );
    let rsp = join_room(ctx, req.channel_id);
    ctx.reply(&rsp);
    ctx.notify(&record(
        Kind::ChatChannelChatRoom,
        ctx.world.chat.room(req.channel_id),
    ));
    Ok(())
}

/// The world chat room a player is put in at login.
///
/// It is the room they were last in if they left less than ChatReturnLastChannelDuration ago;
/// else the room with the most players short of ChatChannelDefaultPlayerNum; FIRST_ROOM when
/// no room has anyone. It is never their scene channel's number (a plaza's is the owner's
/// UID, a room nobody else would share). Live put players in rooms others were in, never
/// their own channel; the choice past the return is read from the config's names (verify).
pub fn login_room(ctx: &Ctx) -> u32 {
    let items = &ctx.data().items;
    let global = |key, default: i64| items.global_number(key).unwrap_or(default);
    let left = unix_ms() / 1000 - ctx.player.counter(super::scene::LAST_LOGOUT);
    let last = u32::try_from(ctx.player.counter(LAST_ROOM)).unwrap_or(0);
    if ROOMS.contains(&last) && left < global("ChatReturnLastChannelDuration", RETURN_S) {
        return last;
    }
    let fill = global("ChatChannelDefaultPlayerNum", ROOM_FILL as i64).max(1) as usize;
    ctx.world.chat.fullest_room(fill).unwrap_or(FIRST_ROOM)
}

/// Put the player in a chat room (kept as the room they were last in); the reply that says so.
pub fn join_room(ctx: &mut Ctx, room: u32) -> pb::ChangeChatChannelRsp {
    ctx.world.chat.join_room(ctx.player.id(), room);
    ctx.player
        .set_counter(LAST_ROOM, i64::from(room), &mut ctx.uow);
    pb::ChangeChatChannelRsp {
        status: Status::Ok as i32,
        channel_id: room,
    }
}

pub fn private_record(ctx: &mut Ctx, req: pb::PrivateChatMsgRecordReq) -> HandlerResult {
    let (me, other) = (ctx.player.id(), req.target_player_id);
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move {
            store
                .call(move |db| {
                    db.mark_private_read(me, other)?;
                    db.private_between(me, other)
                })
                .await
        },
        move |game: &mut Game, rows| {
            game.with_ctx(sid, pkt, |ctx| {
                let msg_record = rows
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|b| pb::ChatMsgData::decode(b.as_slice()).ok())
                    .collect();
                ctx.reply(&pb::PrivateChatMsgRecordRsp {
                    status: Status::Ok as i32,
                    msg_record,
                });
            });
        },
    );
    Ok(())
}

/// At login: who wrote while the player was away.
pub fn offline_notice(p: &PlayerState) -> pb::PrivateChatOfflineNotice {
    pb::PrivateChatOfflineNotice {
        status: Status::Ok as i32,
        offline_msg: p
            .unread_private
            .iter()
            .map(|m| pb::PrivateChatOffline {
                player_id: m.player_id,
                name: m.name.clone(),
                head: m.head,
                is_new_msg: true,
                avatar_frame: m.avatar_frame,
            })
            .collect(),
    }
}
