//! The Game Hall's parties, shared by every player (kept in the world).

use std::collections::{HashMap, HashSet};

use super::room::Room;
use crate::gamedata::game_hall::SubMode;
use crate::proto::pb::{self, MpBeaconStatus};
use crate::store::Vec3;

/// A party: its leader, members in the order they joined, and its beacon once out.
#[derive(Debug, Clone)]
pub struct Party {
    /// The party's id: its leader's player id.
    pub id: u32,
    pub name: String,
    pub mode_id: u32,
    pub sub_mode_id: u32,
    pub play_mode: i32,
    pub min_members: u32,
    pub max_members: u32,
    pub leader: u32,
    pub members: Vec<Member>,
    pub beacon: Option<Beacon>,
    /// The game being played, from its start to its results.
    pub room: Option<Room>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub player_id: u32,
    /// The character they play as.
    pub character: pb::Character,
    pub brief: pb::PlayerBriefInfo,
}

#[derive(Debug, Clone)]
pub struct Beacon {
    pub status: MpBeaconStatus,
    pub pos: Vec3,
    pub rot: Vec3,
    pub scene_id: u32,
    pub channel_id: u32,
    pub channel_label: u32,
    /// Who answered the call-in (the leader's confirm may come first: it shows once everyone
    /// else has).
    pub ready: HashSet<u32>,
    /// What the party was last told by MPBeaconCanStartNotice.
    pub told_others_ready: bool,
}

impl Party {
    /// A new party of one: its leader, playing `sub`.
    pub fn new(leader: Member, name: String, sub: &SubMode) -> Self {
        let mut party = Self {
            id: leader.player_id,
            name,
            mode_id: 0,
            sub_mode_id: 0,
            play_mode: 0,
            min_members: 0,
            max_members: 0,
            leader: leader.player_id,
            members: vec![leader],
            beacon: None,
            room: None,
        };
        party.set_mode(sub);
        party
    }

    pub fn set_mode(&mut self, sub: &SubMode) {
        (self.mode_id, self.sub_mode_id) = (sub.mode_id, sub.sub_mode_id);
        self.play_mode = sub.play_mode;
        (self.min_members, self.max_members) = (sub.min_players, sub.max_players);
    }

    pub fn has(&self, player_id: u32) -> bool {
        self.members.iter().any(|m| m.player_id == player_id)
    }

    pub fn ids(&self) -> Vec<u32> {
        self.members.iter().map(|m| m.player_id).collect()
    }

    pub fn is_full(&self) -> bool {
        self.members.len() as u32 >= self.max_members
    }

    pub fn playing(&self) -> bool {
        self.room.is_some()
    }

    pub fn calling_in(&self) -> bool {
        (self.beacon.as_ref()).is_some_and(|b| b.status == MpBeaconStatus::CallingIn)
    }

    /// Whether the party has the members its mode needs at least.
    pub fn has_enough(&self) -> bool {
        self.members.len() as u32 >= self.min_members
    }

    /// Whether, in a call-in, every member but the leader has answered and there are enough.
    pub fn others_ready(&self) -> bool {
        let Some(b) = self.beacon.as_ref().filter(|_| self.calling_in()) else {
            return false;
        };
        self.has_enough()
            && (self.members.iter())
                .filter(|m| m.player_id != self.leader)
                .all(|m| b.ready.contains(&m.player_id))
    }

    /// Whether the game can start: everyone else is ready and the leader has confirmed.
    pub fn can_start(&self) -> bool {
        self.others_ready()
            && (self.beacon.as_ref()).is_some_and(|b| b.ready.contains(&self.leader))
    }

    /// Whether the party is shown `player_id` as ready: a member once they answered; the leader
    /// once they confirmed and the party was told everyone else is ready.
    pub fn shown_ready(&self, player_id: u32) -> bool {
        (self.beacon.as_ref()).is_some_and(|b| {
            b.ready.contains(&player_id) && (player_id != self.leader || b.told_others_ready)
        })
    }

    pub fn mode_info(&self) -> pb::MpGameModeInfo {
        pb::MpGameModeInfo {
            mode_id: self.mode_id,
            sub_mode_id: self.sub_mode_id,
            game_mode: self.play_mode,
            ..Default::default()
        }
    }

    pub fn base(&self) -> pb::MpTeamBase {
        pb::MpTeamBase {
            mode_info: Some(self.mode_info()),
            team_id: self.id,
            team_name: self.name.clone(),
            current_members: self.members.len() as u32,
            max_members: self.max_members,
        }
    }

    pub fn members_info(&self) -> pb::MpTeamMembers {
        pb::MpTeamMembers {
            leader: self.leader,
            members: (self.members.iter())
                .map(|m| (m.player_id, m.mp_player()))
                .collect(),
        }
    }

    pub fn detail(&self) -> pb::MpTeamDetail {
        pb::MpTeamDetail {
            base: Some(self.base()),
            members: Some(self.members_info()),
        }
    }

    /// The beacon as its party is shown it: each member with whether they answered.
    pub fn beacon_info(&self) -> Option<pb::MpBeacon> {
        let b = self.beacon.as_ref()?;
        let v = |p: Vec3| pb::Vector3 {
            x: p.0,
            y: p.1,
            z: p.2,
            ..Default::default()
        };
        Some(pb::MpBeacon {
            owner_id: self.leader,
            name: self.name.clone(),
            status: b.status as i32,
            position: Some(v(b.pos)),
            rotation: Some(v(b.rot)),
            channel_label: b.channel_label,
            scene_id: b.scene_id,
            mode_info: Some(self.mode_info()),
            members: (self.members.iter())
                .map(|m| (m.player_id, self.shown_ready(m.player_id)))
                .collect(),
            can_start: self.can_start() && b.told_others_ready,
        })
    }

    /// The beacon as its channel is shown it: as the party's, without where it is.
    pub fn scene_beacon(&self) -> Option<pb::MpBeacon> {
        Some(pb::MpBeacon {
            channel_label: 0,
            scene_id: 0,
            ..self.beacon_info()?
        })
    }
}

impl Member {
    pub fn mp_player(&self) -> pb::MpPlayer {
        pb::MpPlayer {
            player_id: self.player_id,
            player_info: Some(pb::MpPlayerInfo {
                character: Some(self.character.clone()),
            }),
            player_brief: Some(self.brief.clone()),
        }
    }
}

/// Every party, which party each player is in, who was kicked from which party until when, and
/// who left a game early: until that game ends (by leaving it) or for a while (by going offline).
#[derive(Debug, Default)]
pub struct Parties {
    by_id: HashMap<u32, Party>,
    of: HashMap<u32, u32>,
    kicked: HashMap<(u32, u32), i64>,
    /// Player -> the party whose game they left.
    left_game: HashMap<u32, u32>,
    /// Player -> until when (unix s).
    restricted: HashMap<u32, i64>,
}

/// Why a player may not make or join a party now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    /// Left a game that still goes on.
    GameGoesOn,
    /// Left a game by going offline, until this time (unix s).
    Until(i64),
}

impl Parties {
    pub fn get(&self, team_id: u32) -> Option<&Party> {
        self.by_id.get(&team_id)
    }

    pub fn get_mut(&mut self, team_id: u32) -> Option<&mut Party> {
        self.by_id.get_mut(&team_id)
    }

    /// The party a player is in.
    pub fn of(&self, player_id: u32) -> Option<&Party> {
        self.by_id.get(self.of.get(&player_id)?)
    }

    pub fn create(&mut self, party: Party) {
        for m in &party.members {
            self.of.insert(m.player_id, party.id);
        }
        self.by_id.insert(party.id, party);
    }

    pub fn join(&mut self, team_id: u32, member: Member) {
        if let Some(p) = self.by_id.get_mut(&team_id) {
            self.of.insert(member.player_id, team_id);
            p.members.push(member);
        }
    }

    /// A member out (quit, kicked, gone); their answer to a call-in with them.
    pub fn remove(&mut self, team_id: u32, player_id: u32) {
        if let Some(p) = self.by_id.get_mut(&team_id) {
            p.members.retain(|m| m.player_id != player_id);
            if let Some(b) = p.beacon.as_mut() {
                b.ready.remove(&player_id);
            }
        }
        self.of.remove(&player_id);
    }

    /// The party gone, and who was kept out of it.
    pub fn dismiss(&mut self, team_id: u32) {
        if let Some(p) = self.by_id.remove(&team_id) {
            for m in &p.members {
                self.of.remove(&m.player_id);
            }
        }
        self.kicked.retain(|(team, _), _| *team != team_id);
        self.game_over(team_id);
    }

    pub fn kick_until(&mut self, team_id: u32, player_id: u32, until: i64) {
        self.kicked.insert((team_id, player_id), until);
    }

    /// Whether a kicked player is still kept out of that party at `now`.
    pub fn kept_out(&self, team_id: u32, player_id: u32, now: i64) -> bool {
        self.kicked
            .get(&(team_id, player_id))
            .is_some_and(|u| now < *u)
    }

    /// The room of a party known to be playing.
    pub fn room_mut(&mut self, team_id: u32) -> &mut Room {
        (self.get_mut(team_id).and_then(|p| p.room.as_mut())).expect("checked by the caller")
    }

    /// The party of `old` is now `new`'s (its leader left mid-game): kept under their id.
    pub fn rekey(&mut self, old: u32, new: u32) {
        let Some(mut p) = self.by_id.remove(&old) else {
            return;
        };
        p.id = new;
        for m in &p.members {
            self.of.insert(m.player_id, new);
        }
        self.by_id.insert(new, p);
        self.kicked = std::mem::take(&mut self.kicked)
            .into_iter()
            .map(|((team, who), until)| ((if team == old { new } else { team }, who), until))
            .collect();
        for team in self.left_game.values_mut().filter(|t| **t == old) {
            *team = new;
        }
    }

    /// Whether a player stands on a collapsing floor that is being played.
    pub fn on_a_floor(&self, player_id: u32, now: i64) -> bool {
        (self.of(player_id).and_then(|p| p.room.as_ref())).is_some_and(|r| r.stands(player_id, now))
    }

    /// The parties playing a game.
    pub fn playing(&self) -> Vec<u32> {
        (self.by_id.values())
            .filter(|p| p.playing())
            .map(|p| p.id)
            .collect()
    }

    /// A player left the game of `team_id` early: kept out until it ends, and when by going
    /// offline also until `until`.
    pub fn left_game(&mut self, player_id: u32, team_id: u32, until: Option<i64>) {
        self.left_game.insert(player_id, team_id);
        if let Some(until) = until {
            self.restricted.insert(player_id, until);
        }
    }

    /// Forget the offline leavers whose time out ended before `now`.
    pub fn prune(&mut self, now: i64) {
        self.restricted.retain(|_, until| now < *until);
    }

    /// How many players are kept out for leaving a game by going offline.
    pub fn restricted(&self) -> usize {
        self.restricted.len()
    }

    /// The game of `team_id` is over: those who left it early are free of it.
    pub fn game_over(&mut self, team_id: u32) {
        self.left_game.retain(|_, team| *team != team_id);
    }

    /// Whether a player may not make or join a party at `now`, and why.
    pub fn lock(&self, player_id: u32, now: i64) -> Option<Lock> {
        if let Some(&until) = self.restricted.get(&player_id).filter(|u| now < **u) {
            return Some(Lock::Until(until));
        }
        let team = self.left_game.get(&player_id)?;
        self.get(*team)
            .is_some_and(Party::playing)
            .then_some(Lock::GameGoesOn)
    }

    /// The parties with a beacon in a channel.
    pub fn beacons_in(&self, scene_id: u32, channel_id: u32) -> Vec<&Party> {
        (self.by_id.values())
            .filter(|p| {
                p.beacon
                    .as_ref()
                    .is_some_and(|b| (b.scene_id, b.channel_id) == (scene_id, channel_id))
            })
            .collect()
    }
}
