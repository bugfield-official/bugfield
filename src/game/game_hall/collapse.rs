//! The collapsing floor: ten by ten tiles that fall in patterns and come back, in four rounds.
//!
//! A round is SETUP_MS on a whole floor, the play, and REST_MS while the floor comes back. The plays
//! share what the map's time leaves beside those, SHORTEST_MS to LONGEST_MS each. The clients
//! run the same clock from GameStart.
//!
//! Who is off the floor during a play is out until the next round. A round's points go to those
//! still on it when its play ends, one each. The ranking is by points, then by the time on the
//! floor in all the plays. The team's stars go by the share of the points everyone who began
//! could have made.

use std::collections::{HashMap, HashSet};

use crate::gamedata::game_hall::Floor;
use crate::store::Vec3;

pub const ROUNDS: u32 = 4;
/// Before a play, the floor whole.
pub const SETUP_MS: i64 = 3000;
/// After a play, while the floor comes back.
pub const REST_MS: i64 = 3000;
const SHORTEST_MS: i64 = 5000;
const LONGEST_MS: i64 = 60_000;

/// What a player has reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Score {
    /// Rounds they were on the floor to the end.
    pub rounds: u32,
    /// How long they were on it in all the plays (ms).
    pub stayed_ms: i64,
}

#[derive(Debug, Clone)]
pub struct Collapse {
    floor: Floor,
    play_ms: i64,
    /// Rounds whose points are given.
    counted: u32,
    /// Who is out of the round.
    out: HashSet<u32>,
    /// Everyone who began.
    scores: HashMap<u32, Score>,
}

impl Collapse {
    pub fn new(floor: Floor, time_limit_s: i64, players: &[u32]) -> Self {
        let rounds = i64::from(ROUNDS);
        let left = time_limit_s * 1000 - rounds * (SETUP_MS + REST_MS);
        Self {
            floor,
            play_ms: (left / rounds).clamp(SHORTEST_MS, LONGEST_MS),
            counted: 0,
            out: HashSet::new(),
            scores: players.iter().map(|&p| (p, Score::default())).collect(),
        }
    }

    pub fn play_ms(&self) -> i64 {
        self.play_ms
    }

    /// From one round's start to the next one's.
    fn round_ms(&self) -> i64 {
        SETUP_MS + self.play_ms + REST_MS
    }

    /// How long the play going on has lasted; None between the plays.
    fn play_time(&self, elapsed_ms: i64) -> Option<i64> {
        let round = elapsed_ms.div_euclid(self.round_ms());
        let into = elapsed_ms.rem_euclid(self.round_ms()) - SETUP_MS;
        ((0..i64::from(ROUNDS)).contains(&round) && (0..self.play_ms).contains(&into))
            .then_some(into)
    }

    /// Gives the points of the rounds whose play has ended, to those of `players` (who is still
    /// in the room) not out; everyone is in again.
    pub fn count(&mut self, players: &[u32], elapsed_ms: i64) {
        while !self.over()
            && elapsed_ms >= i64::from(self.counted) * self.round_ms() + SETUP_MS + self.play_ms
        {
            for player in players.iter().filter(|p| !self.out.contains(p)) {
                let score = self.scores.entry(*player).or_default();
                score.rounds += 1;
                score.stayed_ms += self.play_ms;
            }
            self.out.clear();
            self.counted += 1;
        }
    }

    /// A player is at `at`: whether that puts them out.
    pub fn seen(&mut self, players: &[u32], player: u32, at: Vec3, elapsed_ms: i64) -> bool {
        !self.floor.holds(at) && self.fell(players, player, elapsed_ms)
    }

    /// A player fell: whether that puts them out. Between the plays nobody can be put out.
    pub fn fell(&mut self, players: &[u32], player: u32, elapsed_ms: i64) -> bool {
        self.count(players, elapsed_ms);
        let Some(into) = self.play_time(elapsed_ms) else {
            return false;
        };
        if !players.contains(&player) || !self.out.insert(player) {
            return false;
        }
        self.scores.entry(player).or_default().stayed_ms += into;
        true
    }

    /// Whether every round is played.
    pub fn over(&self) -> bool {
        self.counted == ROUNDS
    }

    /// The percent of the points everyone who began could have made.
    pub fn percent(&self) -> u32 {
        let made: u32 = self.scores.values().map(|s| s.rounds).sum();
        (made * 100)
            .checked_div(self.scores.len() as u32 * ROUNDS)
            .unwrap_or(0)
    }

    /// `players` with their scores, the best first.
    pub fn ranking(&self, players: &[u32]) -> Vec<(u32, Score)> {
        let mut rows: Vec<_> = (players.iter())
            .map(|&id| (id, self.scores.get(&id).copied().unwrap_or_default()))
            .collect();
        rows.sort_by_key(|&(id, s)| (std::cmp::Reverse((s.rounds, s.stayed_ms)), id));
        rows
    }
}
