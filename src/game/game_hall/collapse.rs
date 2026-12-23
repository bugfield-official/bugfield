//! The collapsing floor: ten by ten tiles that fall in patterns and come back, faster and faster.
//!
//! SETUP_MS on a whole floor, then the play, to the map's time at most. The clients run the same
//! clock from GameStart, and work out from its time which tiles fall.
//!
//! Who is off the floor during the play is out for good. The match ends when one is left on it
//! (or none), and with its time. The ranking is by the time on the floor. The team's stars go by
//! the share of the longest play everyone who began lasted, on average.

use std::collections::HashMap;

use crate::gamedata::game_hall::Floor;
use crate::store::Vec3;

/// Before the play, the floor whole.
pub const SETUP_MS: i64 = 3000;

#[derive(Debug, Clone)]
pub struct Collapse {
    floor: Floor,
    /// The longest play.
    play_ms: i64,
    began_with: u32,
    /// Who is out, and how long into the play that was.
    out: HashMap<u32, i64>,
    /// How long the play lasted, once it is over.
    ended: Option<i64>,
}

impl Collapse {
    pub fn new(floor: Floor, time_limit_s: i64, players: &[u32]) -> Self {
        Self {
            floor,
            play_ms: (time_limit_s * 1000 - SETUP_MS).max(0),
            began_with: players.len() as u32,
            out: HashMap::new(),
            ended: None,
        }
    }

    /// How long the play has lasted; None before it and after it.
    fn play_time(&self, elapsed_ms: i64) -> Option<i64> {
        let into = elapsed_ms - SETUP_MS;
        (self.ended.is_none() && (0..self.play_ms).contains(&into)).then_some(into)
    }

    /// A player is at `at`: whether that puts them out.
    pub fn seen(&mut self, players: &[u32], player: u32, at: Vec3, elapsed_ms: i64) -> bool {
        !self.floor.holds(at) && self.fell(players, player, elapsed_ms)
    }

    /// A player fell: whether that puts them out. Before and after the play nobody can be put out.
    pub fn fell(&mut self, players: &[u32], player: u32, elapsed_ms: i64) -> bool {
        let Some(into) = self.play_time(elapsed_ms) else {
            return false;
        };
        if !players.contains(&player) || self.out.contains_key(&player) {
            return false;
        }
        self.out.insert(player, into);
        true
    }

    /// Ends the play when its time is up, or one of `players` (who is still in the room) at most
    /// is left on the floor. Whether it is over.
    pub fn over(&mut self, players: &[u32], elapsed_ms: i64) -> bool {
        let into = elapsed_ms - SETUP_MS;
        if self.ended.is_none() && into >= 0 {
            let left = players.iter().filter(|p| !self.out.contains_key(p)).count();
            if into >= self.play_ms || left <= 1 {
                self.ended = Some(into.min(self.play_ms));
            }
        }
        self.ended.is_some()
    }

    pub fn ended(&self) -> bool {
        self.ended.is_some()
    }

    /// Whether the play runs and this player is still in it.
    pub fn stands(&self, player: u32, elapsed_ms: i64) -> bool {
        self.play_time(elapsed_ms).is_some() && !self.out.contains_key(&player)
    }

    /// Who fell and how far into the play (ms), and how long it lasted, once it is over.
    pub fn falls(&self) -> Option<(&HashMap<u32, i64>, i64)> {
        Some((&self.out, self.ended?))
    }

    /// How long a player lasted (ms), once the play is over; the last one, to its end.
    fn lasted(&self, player: u32) -> i64 {
        (self.out.get(&player).copied())
            .or(self.ended)
            .unwrap_or_default()
    }

    /// How long everyone who began lasted, in percent of the longest play. Who left without a
    /// fall lasted no time.
    pub fn percent(&self, players: &[u32]) -> u32 {
        let standing = players.iter().filter(|p| !self.out.contains_key(p));
        let all: i64 =
            self.out.values().sum::<i64>() + standing.map(|&p| self.lasted(p)).sum::<i64>();
        (all * 100)
            .checked_div(self.play_ms * i64::from(self.began_with))
            .unwrap_or(0) as u32
    }

    /// `players` with the seconds they lasted, the longest first.
    pub fn ranking(&self, players: &[u32]) -> Vec<(u32, u32)> {
        let mut rows: Vec<_> = players.iter().map(|&id| (id, self.lasted(id))).collect();
        rows.sort_by_key(|&(id, ms)| (std::cmp::Reverse(ms), id));
        (rows.into_iter())
            .map(|(id, ms)| (id, (ms / 1000) as u32))
            .collect()
    }
}
