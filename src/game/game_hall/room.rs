//! A party's game: its room, the course (platforms, balloons or a collapsing floor) and the
//! results.
//! The rules and where they come from are in game_hall/mod.rs.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::collapse::Collapse;
use crate::gamedata::game_hall::{BALLOONS, COLLAPSE, GameHall, Map};
use crate::proto::pb::{self, MpPlayRoomEventType as Ev};
use crate::store::Vec3;

/// From GameReady to GameStart (ms).
pub const COUNTDOWN_MS: i64 = 5000;
/// Finish times are in tenths of a second.
const TIME_STEP_MS: i64 = 100;

#[derive(Debug, Clone)]
pub struct Room {
    pub map: Map,
    pub play_mode: i32,
    /// Who is playing, in the order they came (a player who exits is removed).
    pub players: Vec<u32>,
    /// Who started the game; the party may have another leader by the end.
    pub started_by: u32,
    /// How many began: platform stars count the share of them who finished.
    pub began_with: u32,
    /// Who said they are ready (MPPlayRoomReadyReq).
    pub ready: HashSet<u32>,
    pub opened_ms: i64,
    pub phase: Phase,
    pub course: Course,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The players are loading the map.
    Loading,
    /// GameReady sent; the game starts at this time (ms).
    Counting {
        start_ms: i64,
    },
    Playing {
        started_ms: i64,
    },
    /// Over; the results go out at settle_ms.
    Ending {
        started_ms: i64,
        settle_ms: i64,
    },
}

#[derive(Debug, Clone)]
pub enum Course {
    Platforms(Platforms),
    Balloons(Balloons),
    Collapse(Collapse),
}

impl Room {
    /// A room its first player started (play::start names the leader).
    pub fn new(map: Map, play_mode: i32, players: Vec<u32>, now_ms: i64) -> Self {
        let course = match (play_mode, map.floor) {
            (BALLOONS, _) => Course::Balloons(Balloons::new(map.pieces)),
            (COLLAPSE, Some(floor)) => {
                Course::Collapse(Collapse::new(floor, map.time_limit_s, &players))
            }
            _ => Course::Platforms(Platforms::new(map.pieces)),
        };
        Self {
            started_by: players.first().copied().unwrap_or(0),
            began_with: players.len() as u32,
            map,
            play_mode,
            players,
            ready: HashSet::new(),
            opened_ms: now_ms,
            phase: Phase::Loading,
            course,
        }
    }

    /// What a room's clock brings at `now`: the events to show its players, and whether its results
    /// are due.
    pub fn tick(&mut self, hall: &GameHall, now: i64) -> (Vec<pb::MpPlayRoomEvent>, bool) {
        match self.phase {
            Phase::Loading => {
                let waited = now - self.opened_ms >= hall.ready_timeout_s * 1000;
                let all = self.players.iter().all(|p| self.ready.contains(p));
                if !(all || waited) {
                    return (vec![], false);
                }
                self.phase = Phase::Counting {
                    start_ms: now + COUNTDOWN_MS,
                };
                let ready = pb::MpPlayRoomEvent {
                    time: self.limit_s(hall),
                    ..event(Ev::MpPlayRoomEventGameReady, 0)
                };
                (vec![ready], false)
            }
            Phase::Counting { start_ms } if now >= start_ms => {
                self.phase = Phase::Playing { started_ms: now };
                let start = pb::MpPlayRoomEvent {
                    game_start_time: now,
                    ..event(Ev::MpPlayRoomEventGameStart, 0)
                };
                (vec![start], false)
            }
            Phase::Playing { started_ms } => {
                let hides = match &mut self.course {
                    Course::Platforms(p) => p.hide_due(now, hall.hide_wait_ms),
                    Course::Balloons(_) => vec![],
                    Course::Collapse(c) => {
                        if c.over(&self.players, now - started_ms) {
                            self.phase = Phase::Ending {
                                started_ms,
                                settle_ms: now + hall.finish_delay_ms,
                            };
                            return (vec![], false);
                        }
                        vec![]
                    }
                };
                if now - started_ms >= self.limit_s(hall) * 1000 {
                    self.phase = Phase::Ending {
                        started_ms,
                        settle_ms: now,
                    };
                }
                (hides, false)
            }
            Phase::Ending { settle_ms, .. } => (vec![], now >= settle_ms),
            Phase::Counting { .. } => (vec![], false),
        }
    }

    /// How long the game may last (s): the clients' clock counts it down.
    pub fn limit_s(&self, hall: &GameHall) -> i64 {
        self.map.time_limit_s.min(hall.max_game_s)
    }

    /// What MPRoomEnterNotice shows of the course.
    pub fn info(&self) -> pb::MpPlayRoomInfo {
        let mut info = pb::MpPlayRoomInfo::default();
        match &self.course {
            Course::Platforms(p) => {
                info.magic_platform = Some(pb::MpPlayRoomInfoMagicPlatform {
                    show_platform_list: p.shown(),
                    finished_player_list: vec![],
                })
            }
            Course::Balloons(b) => {
                info.destroy_object = Some(pb::MpPlayRoomInfoDestroyObject {
                    remain_object_list: b.left.iter().map(|&i| i as i32).collect(),
                })
            }
            Course::Collapse(_) => {} // The floor is whole at the start
        }
        info
    }

    pub fn started_ms(&self) -> Option<i64> {
        match self.phase {
            Phase::Playing { started_ms } | Phase::Ending { started_ms, .. } => Some(started_ms),
            _ => None,
        }
    }

    pub fn playing(&self) -> bool {
        matches!(self.phase, Phase::Playing { .. })
    }

    /// A player on a collapsing floor is at `at`: whether that puts them out.
    pub fn seen(&mut self, player: u32, at: Vec3, now: i64) -> bool {
        match (self.phase, &mut self.course) {
            (Phase::Playing { started_ms }, Course::Collapse(c)) => {
                c.seen(&self.players, player, at, now - started_ms)
            }
            _ => false,
        }
    }

    /// A player says they fell off a collapsing floor: whether that puts them out.
    pub fn fell(&mut self, player: u32, now: i64) -> bool {
        match (self.phase, &mut self.course) {
            (Phase::Playing { started_ms }, Course::Collapse(c)) => {
                c.fell(&self.players, player, now - started_ms)
            }
            _ => false,
        }
    }

    pub fn collapsing(&self) -> bool {
        matches!(self.course, Course::Collapse(_))
    }

    /// Whether a player stands on a collapsing floor that is being played.
    pub fn stands(&self, player: u32, now: i64) -> bool {
        match (&self.course, self.started_ms()) {
            (Course::Collapse(c), Some(started)) => {
                self.players.contains(&player) && c.stands(player, now - started)
            }
            _ => false,
        }
    }

    /// Who fell off a collapsing floor and when, and how long the play lasted, once it is over.
    pub fn falls(&self) -> Option<(&HashMap<u32, i64>, i64)> {
        match &self.course {
            Course::Collapse(c) => c.falls(),
            _ => None,
        }
    }

    /// Whether everyone still in the room is done: finished the course, no balloon is left, or
    /// the play on a collapsing floor is over.
    pub fn all_done(&self) -> bool {
        match &self.course {
            Course::Platforms(p) => self.players.iter().all(|id| p.finished(*id)),
            Course::Balloons(b) => b.left.is_empty(),
            Course::Collapse(c) => c.ended(),
        }
    }

    /// The stars the team earned.
    pub fn stars(&self) -> u32 {
        let got = match &self.course {
            Course::Platforms(p) => (p.finishes.len() as u32 * 100)
                .checked_div(self.began_with)
                .unwrap_or(0),
            Course::Balloons(b) => b.burst.values().sum(),
            Course::Collapse(c) => c.percent(&self.players),
        };
        self.map.stars_for(got)
    }

    /// The results' ranking: platform finishers by time, or every player by balloons burst or by
    /// seconds on a collapsing floor.
    pub fn rank(&self) -> pb::MpPlayRoomRankInfo {
        let mut rank = pb::MpPlayRoomRankInfo {
            star: self.stars() as i32,
            ..Default::default()
        };
        match &self.course {
            Course::Platforms(p) => {
                rank.magic_platform = (p.finishes.iter())
                    .map(|&(player_id, time)| pb::MpPlayRoomRankMagicPlatform { player_id, time })
                    .collect();
            }
            Course::Balloons(b) => {
                let mut rows: Vec<_> = (self.players.iter())
                    .map(|&id| (id, b.burst.get(&id).copied().unwrap_or(0)))
                    .collect();
                rows.sort_by_key(|&(id, n)| (std::cmp::Reverse(n), id));
                rank.destroy_object = (rows.into_iter())
                    .map(|(player_id, count)| pb::MpPlayRoomRankDestroyObject { player_id, count })
                    .collect();
            }
            Course::Collapse(c) => {
                // The client draws no ranking from collapse_object; the parkour's is one of times.
                for (player_id, time) in c.ranking(&self.players) {
                    let count = (time / 1000) as u32;
                    (rank.collapse_object)
                        .push(pb::MpPlayRoomRankCollapseObject { player_id, count });
                    (rank.magic_platform).push(pb::MpPlayRoomRankMagicPlatform { player_id, time });
                }
            }
        }
        rank
    }
}

/// Of a sub mode's maps those nobody plays on beside, or all when each is taken.
pub fn maps_left(maps: &[u32], taken: &[u32]) -> Vec<u32> {
    let free: Vec<u32> = (maps.iter().copied())
        .filter(|m| !taken.contains(m))
        .collect();
    if free.is_empty() { maps.to_vec() } else { free }
}

/// The maps with the least in their way: those with nothing, if there are any.
pub fn clearest(maps: Vec<u32>, in_the_way: impl Fn(u32) -> usize) -> Vec<u32> {
    let counted: Vec<(usize, u32)> = maps.into_iter().map(|m| (in_the_way(m), m)).collect();
    let least = counted.iter().map(|(n, _)| *n).min();
    (counted.into_iter())
        .filter(|(n, _)| Some(*n) == least)
        .map(|(_, m)| m)
        .collect()
}

/// A room event the server makes.
pub fn event(kind: Ev, id: i32) -> pb::MpPlayRoomEvent {
    pb::MpPlayRoomEvent {
        event_type: kind as i32,
        id,
        ..Default::default()
    }
}

// --- platform parkour -----------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Shown,
    /// No one holds it since this time (ms).
    Hiding(i64),
    Hidden,
}

/// Platforms 1..n, where n is the goal (only its magic area is ever entered).
///
/// A platform is held while someone stands on it or is in the magic area of the platform before
/// or after it. A platform no longer held starts to hide, and goes once no one has held it for
/// TeamPlayPlatformHideWaitTime; if it is held again, it is shown again. The first platform and
/// the goal are shown at the start; the goal never hides.
#[derive(Debug, Clone)]
pub struct Platforms {
    n: u32,
    shown: Vec<Shown>,
    /// Player -> the platforms they stand on.
    on: HashMap<u32, HashSet<u32>>,
    /// Player -> the magic areas they are in.
    areas: HashMap<u32, HashSet<u32>>,
    /// Who finished, when (ms from the start).
    pub finishes: Vec<(u32, i64)>,
}

impl Platforms {
    pub fn new(n: u32) -> Self {
        let mut shown = vec![Shown::Hidden; n as usize + 1];
        for p in [1, n] {
            shown[p as usize] = Shown::Shown;
        }
        Self {
            n,
            shown,
            on: HashMap::new(),
            areas: HashMap::new(),
            finishes: vec![],
        }
    }

    /// The platforms shown at the start: the goal, then the first.
    pub fn shown(&self) -> Vec<i32> {
        vec![self.n as i32, 1]
    }

    pub fn state(&self, p: u32) -> Option<Shown> {
        self.shown.get(p as usize).copied().filter(|_| p >= 1)
    }

    pub fn finished(&self, player: u32) -> bool {
        self.finishes.iter().any(|f| f.0 == player)
    }

    fn holders(&self, p: u32) -> usize {
        let on = self.on.values().filter(|s| s.contains(&p)).count();
        let near = (self.areas.values())
            .filter(|s| s.contains(&(p.wrapping_sub(1))) || s.contains(&(p + 1)))
            .count();
        on + near
    }

    /// A player's move (EnterPlatform, LeavePlatform, EnterMagicArea, LeaveMagicArea): the
    /// platforms it shows or starts hiding. None if it names no platform of the course.
    pub fn moved(
        &mut self,
        player: u32,
        kind: Ev,
        id: u32,
        now_ms: i64,
    ) -> Option<Vec<pb::MpPlayRoomEvent>> {
        if id == 0 || id > self.n {
            return None;
        }
        let platform = matches!(
            kind,
            Ev::MpPlayRoomEventEnterPlatform | Ev::MpPlayRoomEventLeavePlatform
        );
        let set = if platform {
            &mut self.on
        } else {
            &mut self.areas
        };
        let mine = set.entry(player).or_default();
        match kind {
            Ev::MpPlayRoomEventEnterPlatform | Ev::MpPlayRoomEventEnterMagicArea => mine.insert(id),
            _ => mine.remove(&id),
        };
        // The platforms whose holders this changed: the one stood on, or the area's neighbours.
        let touched = if platform {
            vec![id]
        } else {
            vec![id.wrapping_sub(1), id + 1]
        };
        let mut out = vec![];
        for p in touched {
            if p == 0 || p >= self.n {
                continue; // No such platform, or the goal: always there
            }
            let held = self.holders(p) > 0;
            let state = &mut self.shown[p as usize];
            match (*state, held) {
                (Shown::Hiding(_) | Shown::Hidden, true) => {
                    *state = Shown::Shown;
                    out.push(event(Ev::MpPlayRoomEventShowPlatform, p as i32));
                }
                (Shown::Shown, false) => {
                    *state = Shown::Hiding(now_ms);
                    out.push(event(Ev::MpPlayRoomEventStartHidePlatform, p as i32));
                }
                _ => {}
            }
        }
        Some(out)
    }

    /// A player reached the goal's magic area: their time in ms from the start, rounded to a tenth
    /// of a second. Only the first time counts.
    pub fn finish(&mut self, player: u32, kind: Ev, id: u32, elapsed_ms: i64) -> Option<i64> {
        if kind != Ev::MpPlayRoomEventEnterMagicArea || id != self.n || self.finished(player) {
            return None;
        }
        let time = (elapsed_ms + TIME_STEP_MS / 2) / TIME_STEP_MS * TIME_STEP_MS;
        self.finishes.push((player, time));
        Some(time)
    }

    /// Platforms no one held for `wait_ms` go.
    pub fn hide_due(&mut self, now_ms: i64, wait_ms: i64) -> Vec<pb::MpPlayRoomEvent> {
        let mut out = vec![];
        for (p, state) in self.shown.iter_mut().enumerate() {
            if let Shown::Hiding(since) = *state
                && now_ms - since >= wait_ms
            {
                *state = Shown::Hidden;
                out.push(event(Ev::MpPlayRoomEventHidePlatform, p as i32));
            }
        }
        out
    }

    /// The earliest time a hide falls due.
    pub fn next_hide(&self, wait_ms: i64) -> Option<i64> {
        (self.shown.iter())
            .filter_map(|s| match s {
                Shown::Hiding(since) => Some(since + wait_ms),
                _ => None,
            })
            .min()
    }

    /// A player gone: they hold nothing any more.
    pub fn left(&mut self, player: u32, now_ms: i64) -> Vec<pb::MpPlayRoomEvent> {
        let mut out = vec![];
        let held: Vec<(Ev, u32)> = (self.on.get(&player).into_iter().flatten())
            .map(|&p| (Ev::MpPlayRoomEventLeavePlatform, p))
            .chain(
                (self.areas.get(&player).into_iter().flatten())
                    .map(|&p| (Ev::MpPlayRoomEventLeaveMagicArea, p)),
            )
            .collect();
        for (kind, id) in held {
            out.extend(self.moved(player, kind, id, now_ms).unwrap_or_default());
        }
        out
    }
}

// --- balloons ---------------------------------------------------------------------------------

/// Balloons 0..n-1 (the client sends a burst balloon's index): each bursts once, counted for
/// whoever burst it.
#[derive(Debug, Clone)]
pub struct Balloons {
    pub left: BTreeSet<u32>,
    pub burst: HashMap<u32, u32>,
}

impl Balloons {
    pub fn new(n: u32) -> Self {
        Self {
            left: (0..n).collect(),
            burst: HashMap::new(),
        }
    }

    /// A balloon burst by `player`: false if it was gone already or is no balloon of the map.
    pub fn burst(&mut self, player: u32, id: i32) -> bool {
        let Ok(id) = u32::try_from(id) else {
            return false;
        };
        if !self.left.remove(&id) {
            return false;
        }
        *self.burst.entry(player).or_default() += 1;
        true
    }
}
