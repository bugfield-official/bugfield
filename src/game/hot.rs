//! The hot channel of a scene: where the channel window's Hot Channel button ("Try joining the
//! most active channel now?") and the setting Auto-Join Popular Channel (game::scene) put a
//! player.
//!
//! The candidates are the scene's public channels with room for matchmaking (Join::Match) and,
//! in the plaza, the players' plazas that are lively: open to everyone (no lock, or a password
//! lock that ran out), with room, at least MIN_PLAYERS players and at least MIN_CHATTERS
//! chatters. Its owner need not be there or online. A chatter is a player in the channel who
//! wrote in its chat within CHAT_WINDOW_MS; how many lines they wrote does not count. The hot
//! channel is the candidate with the most chatters, then the most players, a public channel
//! before a plaza, then the lower number. With no candidate that has players, it is the lowest
//! public channel with room.

use std::cmp::Reverse;

use super::visits;
use super::world::{Join, World};
use crate::gamedata::PLAZA;

/// The fewest players a plaza needs to be the hot channel.
pub const MIN_PLAYERS: usize = 3;
/// The fewest chatters a plaza needs to be the hot channel.
pub const MIN_CHATTERS: usize = 2;
/// How far back a line in a channel's chat makes its writer a chatter.
pub const CHAT_WINDOW_MS: i64 = 10 * 60 * 1000;

/// A channel that may be the hot one, as it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub channel: u32,
    pub players: usize,
    pub chatters: usize,
    pub public: bool,
}

/// Whether a plaza with `players` and `chatters` is lively enough to be the hot channel.
pub fn lively(players: usize, chatters: usize) -> bool {
    players >= MIN_PLAYERS && chatters >= MIN_CHATTERS
}

/// The hot one of the candidates: the most chatters, then the most players, a public channel
/// before a plaza, then the lower number.
pub fn best(candidates: impl IntoIterator<Item = Candidate>) -> Option<u32> {
    (candidates.into_iter())
        .max_by_key(|c| (c.chatters, c.players, c.public, Reverse(c.channel)))
        .map(|c| c.channel)
}

/// The hot channel of `scene_id` for `player_id` at `now_ms`; None when every public channel is
/// full and no plaza qualifies. `usable` says whether a plaza (by its owner) can be entered
/// this way at all: a login can only enter one whose plaza is at hand.
pub fn channel(
    w: &World,
    player_id: u32,
    scene_id: u32,
    now_ms: i64,
    usable: impl Fn(u32) -> bool,
) -> Option<u32> {
    let candidates = (w.occupied(scene_id))
        .filter(|&(channel, _)| w.has_room(player_id, (scene_id, channel), Join::Match))
        .filter_map(|(channel, players)| {
            let key = (scene_id, channel);
            let chatters =
                (w.chat).chatters(key, now_ms - CHAT_WINDOW_MS, |p| w.location(p) == Some(key));
            let public = w.is_public(channel);
            let plaza = scene_id == PLAZA
                && w.known(channel).is_some()
                && lively(players, chatters)
                && w.plaza_lock(key)
                    .is_some_and(|info| visits::is_open(info, now_ms / 1000))
                && usable(channel);
            (public || plaza).then_some(Candidate {
                channel,
                players,
                chatters,
                public,
            })
        });
    best(candidates).or_else(|| w.open_channel(player_id, scene_id))
}
