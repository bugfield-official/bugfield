//! Who is where, and what players in a scene see of each other.
//!
//! The world knows every player (by shown UID, for plaza visits) and holds each scene channel
//! with its online members. A member carries what the others need: their outbox, how they look
//! (their ScenePlayer "card"), where they stand, who they are shown (`view`), and the movement
//! they sent since the last round.
//!
//! - entering: the newcomer's SceneDataNotice lists the players it is shown; those who see the
//!   newcomer get ServerSceneSyncDataNotice ENTER with its card;
//! - leaving (another channel, a dungeon, logging out): LEAVE to everyone who saw them;
//! - movement: relayed in rounds (`sync`), to the mover too;
//! - a visible change (team, outfit, gear): an UPDATE_* to the player and everyone who sees them;
//! - seats: who sits on which chair seat, freed when they stand up or leave (game::chairs);
//! - rides: who sits in whose vehicle, freed as well when the vehicle goes (game::vehicles).
//!
//! Frames go straight into the members' outboxes; a member whose outbox is full is noted in
//! `broken` for the game to disconnect.

pub mod sync;
pub mod view;

use std::collections::{BTreeMap, HashMap, HashSet};

use prost::Message;

use crate::config::WorldSettings;
use crate::game::session::{Outbox, Outgoing};
use crate::gamedata::{ChannelRules, PLAZA};
use crate::proto::{MsgId, Status, pb, pb::SceneActionType};
use crate::store::Vec3;

/// A scene instance: (scene id, channel id). A player's own channel is their player id; low
/// numbers are public channels.
pub type ChannelKey = (u32, u32);

/// A place to sit: (chair id, seat index). Plaza furniture chairs are minus the furniture id.
pub type Seat = (i64, i32);

/// A passenger's place: (the player whose vehicle it is, seat index).
pub type Ride = (u32, i32);

/// A piece of furniture a player put down or holds, keyed by its id (SceneGardenData's
/// otherPlayerFurnitureInfoMap / playerHandingFurnitureInfoMap entries).
pub type OtherFurniture = (i64, pb::SceneGardenOtherPlayerData);

/// Movement a member may have waiting for the next round before more is dropped (a client
/// sends about four records a second, each well under 1 KB).
const MOVED_MAX: usize = 64 * 1024;

/// How a player comes into a channel, which decides how full it may be (see `ChannelRules`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Put there by matchmaking (or logging back in).
    Match,
    /// Chose the channel by its number.
    Number,
    /// Followed another player (their plaza or channel).
    Follow,
}

#[derive(Debug, Clone)]
pub struct Known {
    pub player_id: u32,
    pub label: u32,
    pub name: String,
}

#[derive(Debug)]
pub struct Member {
    pub outbox: Outbox,
    /// How the others see this player (positions are filled in when it is sent).
    pub card: pb::ScenePlayer,
    pub pos: Option<Vec3>,
    pub rot: Option<Vec3>,
    /// The other members this one is shown.
    view: HashSet<u32>,
    /// Movement since the last round, as SceneSyncData field 2 entries.
    moved: Vec<u8>,
    /// The status the game keeps for the player (game::social), on their card.
    kept: Option<pb::ScenePlayerActionStatus>,
}

impl Member {
    pub fn new(
        outbox: Outbox,
        card: pb::ScenePlayer,
        pos: Option<Vec3>,
        rot: Option<Vec3>,
    ) -> Self {
        Self {
            outbox,
            card,
            pos,
            rot,
            view: HashSet::new(),
            moved: Vec::new(),
            kept: None,
        }
    }

    /// The card where the player stands now, with the status they keep.
    pub fn placed_card(&self) -> pb::ScenePlayer {
        let mut c = self.card.clone();
        c.status = self.kept;
        if let Some(t) = c.team.as_mut() {
            for ch in [&mut t.char1, &mut t.char2, &mut t.char3]
                .into_iter()
                .flatten()
            {
                if let Some(p) = self.pos {
                    ch.pos = Some(vector(p));
                }
                if let Some(r) = self.rot {
                    ch.rot = Some(vector(r));
                }
            }
        }
        c
    }
}

/// A piece of furniture: its item, and where it stands (its foot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub item: u32,
    pub at: Vec3,
}

impl From<&pb::FurnitureDetailsInfo> for Piece {
    fn from(piece: &pb::FurnitureDetailsInfo) -> Self {
        let at = piece.pos.unwrap_or_default();
        Self {
            item: piece.furniture_item_id,
            at: (at.x, at.y, at.z),
        }
    }
}

pub fn vector(v: Vec3) -> pb::Vector3 {
    pb::Vector3 {
        x: v.0,
        y: v.1,
        z: v.2,
        ..Default::default()
    }
}

/// Whether `a` and `b` are at most `reach` apart, in a straight line. Worked in i128: two
/// far-apart i32 coordinates differ by more than an i32 holds, and the square of that by
/// more than an i64 holds.
pub fn within(a: Vec3, b: Vec3, reach: i64) -> bool {
    let d = |x: i32, y: i32| i128::from(x) - i128::from(y);
    let (dx, dy, dz) = (d(a.0, b.0), d(a.1, b.1), d(a.2, b.2));
    let reach = i128::from(reach);
    dx * dx + dy * dy + dz * dz <= reach * reach
}

#[derive(Debug, Default)]
struct Channel {
    members: HashMap<u32, Member>,
    /// Who sits where.
    seats: HashMap<Seat, u32>,
    /// Who rides where.
    rides: HashMap<Ride, u32>,
    /// Seats the plaza owner's placed characters have (game::garden).
    placed: HashSet<Seat>,
    /// The plaza owner's furniture by its instance (game::music, game::furniture).
    furniture: HashMap<i64, Piece>,
    /// Furniture each player holds here (game::furniture).
    hands: HashMap<u32, pb::FurnitureDetailsInfo>,
    /// What visitors put down in a plaza not theirs, until they leave: id -> (player, piece).
    lent: HashMap<i64, (u32, pb::FurnitureDetailsInfo)>,
    /// The plaza's likes, while anyone is there (game::likes).
    likes: Option<i64>,
    /// The plaza's visits, once someone visited while it was up (game::visits).
    visits: Option<i64>,
    /// The plaza owner's lock as it was when a visitor came in or the owner last changed it
    /// (game::visits, game::hot).
    plaza_lock: Option<pb::GardenBaseInfo>,
    /// An offline owner's stored plaza (their SceneRow data), read for the first visitor and
    /// used for the next ones and for logins into it (game::scene).
    plaza_copy: Option<Vec<u8>>,
    /// Campfires burning here (game::campfires).
    fires: Vec<Fire>,
    /// The die each player threw, while it lies here (game::dice).
    dice: HashMap<u32, Die>,
}

/// A die where it was thrown.
#[derive(Debug, Clone, Copy)]
pub struct Die {
    pub id: u32,
    pub pos: Vec3,
    pub pips: u32,
}

/// A campfire and when it goes out (unix seconds).
#[derive(Debug, Clone, Copy)]
struct Fire {
    fire: pb::CampFire,
    out_at: i64,
}

impl Channel {
    /// A message for everyone here (but `except`).
    fn tell<T: MsgId>(&self, msg: &T, except: Option<u32>, broken: &mut Vec<u32>) {
        let body = msg.encode_to_vec();
        for (pid, m) in &self.members {
            if Some(*pid) != except {
                send(*pid, m, T::ID, body.clone(), broken);
            }
        }
    }

    /// SceneGardenFurnitureRemoveNotice for everyone here: the piece is gone.
    fn tell_removed(&self, piece: &pb::FurnitureDetailsInfo, broken: &mut Vec<u32>) {
        let notice = pb::SceneGardenFurnitureRemoveNotice {
            status: Status::Ok as i32,
            furniture_id: piece.furniture_id,
            item_id: piece.furniture_item_id,
            ..Default::default()
        };
        self.tell(&notice, None, broken);
    }

    /// A player's vehicle is gone: its passengers get off, SceneSitVehicleRsp for everyone here.
    fn empty_vehicle(&mut self, owner: u32, broken: &mut Vec<u32>) {
        let mut off: Vec<(i32, u32)> = (self.rides.iter())
            .filter(|(ride, _)| ride.0 == owner)
            .map(|(ride, passenger)| (ride.1, *passenger))
            .collect();
        off.sort_unstable();
        self.rides.retain(|ride, _| ride.0 != owner);
        for (seat_id, player_id) in off {
            let rsp = pb::SceneSitVehicleRsp {
                status: Status::Ok as i32,
                player_id,
                chair_id: owner,
                seat_id,
                is_sit: false,
            };
            self.tell(&rsp, None, broken);
        }
    }

    /// Put out the fires `gone` picks: RemoveCampFireNotice for everyone here.
    fn put_out(&mut self, gone: impl Fn(&Fire) -> bool, broken: &mut Vec<u32>) {
        let out: Vec<u32> = (self.fires.iter())
            .filter(|f| gone(f))
            .map(|f| f.fire.id)
            .collect();
        if out.is_empty() {
            return;
        }
        self.fires.retain(|f| !out.contains(&f.fire.id));
        let notice = pb::RemoveCampFireNotice {
            status: Status::Ok as i32,
            camp_fire_id: out,
        };
        self.tell(&notice, None, broken);
    }
}

#[derive(Debug, Default)]
pub struct World {
    pub settings: WorldSettings,
    /// How many players a channel takes (the game's own GlobalConfig).
    pub rules: ChannelRules,
    by_label: HashMap<u32, u32>,
    known: HashMap<u32, Known>,
    channels: HashMap<ChannelKey, Channel>,
    location: HashMap<u32, ChannelKey>,
    broken: Vec<u32>,
    rounds: u64,
    /// Chat records and who is in which chat room.
    pub chat: super::chat::History,
    /// Paired actions waiting for a partner, by the player who started each.
    pub paired: super::actions::PairedOffers,
    /// Who started a Hug Slam that was joined in, until it is counted (game::watch_step).
    pub hug_slams: Vec<u32>,
    /// Wrong plaza passwords, by visitor and plaza.
    pub tries: super::visits::PasswordTries,
    /// The Game Hall's parties.
    pub halls: super::game_hall::Parties,
    /// The abyss rankings and titles.
    pub abyss: super::abyss_ranks::Rankings,
    /// The gaps found and opened, and who is in them.
    pub gaps: super::gaps::Gaps,
    /// The operator's list of words nobody is to read.
    pub words: super::words::List,
    /// What players may not do.
    pub penalties: super::moderation::Penalties,
    /// The last campfire id given.
    last_fire: u32,
}

fn notice(data: Vec<pb::ServerSceneSyncData>) -> Vec<u8> {
    pb::ServerSceneSyncDataNotice {
        status: Status::Ok as i32,
        data,
    }
    .encode_to_vec()
}

fn action(
    player_id: u32,
    t: SceneActionType,
    player: Option<pb::ScenePlayer>,
) -> pb::ServerSceneSyncData {
    pb::ServerSceneSyncData {
        player_id,
        server_data: vec![pb::SceneServerData {
            action_type: t as i32,
            player,
            ..Default::default()
        }],
    }
}

/// Queue an already encoded message; a member that cannot take it is noted as broken.
fn send(id: u32, m: &Member, msg_id: u32, body: Vec<u8>, broken: &mut Vec<u32>) {
    let ok = m.outbox.send(Outgoing {
        msg_id,
        packet_id: None,
        numbered: true,
        body,
    });
    if !ok {
        broken.push(id);
    }
}

const SERVER_SYNC: u32 = <pb::ServerSceneSyncDataNotice as MsgId>::ID;
const PLAYER_SYNC: u32 = <pb::PlayerSceneSyncDataNotice as MsgId>::ID;

/// How often the world forgets what it no longer needs (World::prune; seconds).
pub const PRUNE_EVERY_S: u64 = 3600;

impl World {
    /// Forget what no longer counts at `now_ms`: plaza password tries given up, Game Hall time-outs
    /// that ended.
    pub fn prune(&mut self, now_ms: i64) {
        super::visits::prune_tries(&mut self.tries, now_ms / 1000);
        self.halls.prune(now_ms / 1000);
    }

    pub fn new(
        settings: WorldSettings,
        rules: ChannelRules,
        players: impl IntoIterator<Item = Known>,
    ) -> Self {
        let mut w = Self {
            settings,
            rules,
            ..Default::default()
        };
        for k in players {
            w.add_known(k);
        }
        w
    }

    // --- the directory ------------------------------------------------------------------

    pub fn add_known(&mut self, k: Known) {
        self.by_label.insert(k.label, k.player_id);
        self.known.insert(k.player_id, k);
    }

    pub fn known(&self, player_id: u32) -> Option<&Known> {
        self.known.get(&player_id)
    }

    pub fn by_label(&self, label: u32) -> Option<&Known> {
        self.by_label.get(&label).and_then(|id| self.known.get(id))
    }

    /// The player who goes by this name (names are unique; the directory holds every player).
    pub fn by_name(&self, name: &str) -> Option<&Known> {
        self.known.values().find(|k| k.name == name)
    }

    /// Whether another player already goes by this name.
    pub fn name_taken(&self, name: &str, except: u32) -> bool {
        self.by_name(name).is_some_and(|k| k.player_id != except)
    }

    // --- channels -----------------------------------------------------------------------

    pub fn location(&self, player_id: u32) -> Option<ChannelKey> {
        self.location.get(&player_id).copied()
    }

    pub fn members(&self, key: ChannelKey) -> impl Iterator<Item = u32> + '_ {
        self.channels
            .get(&key)
            .into_iter()
            .flat_map(|c| c.members.keys().copied())
    }

    pub fn population(&self, key: ChannelKey) -> usize {
        self.channels.get(&key).map_or(0, |c| c.members.len())
    }

    pub fn member(&self, player_id: u32) -> Option<&Member> {
        let key = self.location.get(&player_id)?;
        self.channels.get(key)?.members.get(&player_id)
    }

    fn member_mut(&mut self, player_id: u32) -> Option<&mut Member> {
        let key = self.location.get(&player_id)?;
        self.channels.get_mut(key)?.members.get_mut(&player_id)
    }

    /// The other players `player_id` is shown.
    pub fn view_of(&self, player_id: u32) -> HashSet<u32> {
        self.member(player_id)
            .map(|m| m.view.clone())
            .unwrap_or_default()
    }

    /// The other members of the player's channel who are shown the player.
    pub fn watchers(&self, player_id: u32) -> Vec<u32> {
        let Some(ch) = self
            .location
            .get(&player_id)
            .and_then(|k| self.channels.get(k))
        else {
            return Vec::new();
        };
        ch.members
            .iter()
            .filter(|(id, m)| **id != player_id && m.view.contains(&player_id))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Whether `watcher` is shown `player` now.
    pub fn sees(&self, watcher: u32, player: u32) -> bool {
        self.member(watcher)
            .is_some_and(|m| m.view.contains(&player))
    }

    /// A notice for one player in a channel. False if they are in none.
    pub fn tell<T: MsgId>(&mut self, player_id: u32, msg: &T) -> bool {
        let Some(m) = self.member(player_id) else {
            return false;
        };
        let mut broken = Vec::new();
        send(player_id, m, T::ID, msg.encode_to_vec(), &mut broken);
        self.broken.append(&mut broken);
        true
    }

    /// Whether a channel number is a public channel (1..=MaxPublicChannelId).
    pub fn is_public(&self, channel_id: u32) -> bool {
        (1..=self.rules.max_public).contains(&channel_id)
    }

    /// The public channel matchmaking puts a player entering `scene_id` in: the lowest-numbered
    /// one filled below the scene's `fill` (30; the stage 100), so players meet rather than
    /// spread out; the one they are in counts as room for them. None when every public channel
    /// is full.
    pub fn open_channel(&self, player_id: u32, scene_id: u32) -> Option<u32> {
        (1..=self.rules.max_public).find(|n| self.has_room(player_id, (scene_id, *n), Join::Match))
    }

    /// Whether one more player may join channel `key` this way (already being there counts as
    /// room).
    pub fn has_room(&self, player_id: u32, key: ChannelKey, how: Join) -> bool {
        let l = self.rules.limits(key.0);
        let cap = match how {
            Join::Match => l.fill,
            Join::Number => l.buffer,
            Join::Follow => l.max,
        };
        self.location(player_id) == Some(key) || self.population(key) < cap
    }

    /// Put a player into a channel (out of the one they were in). Returns the others they are
    /// shown, where they stand, for the newcomer's SceneDataNotice. Members with room in their
    /// view see the newcomer at once; the rest at the next view round.
    pub fn join(
        &mut self,
        player_id: u32,
        key: ChannelKey,
        mut me: Member,
    ) -> Vec<pb::ScenePlayer> {
        self.leave(player_id);
        let (max, slack) = (self.settings.view, self.settings.view_slack);
        let ch = self.channels.entry(key).or_default();
        let others: Vec<(u32, Option<Vec3>)> =
            ch.members.iter().map(|(id, m)| (*id, m.pos)).collect();
        me.view = view::choose(me.pos, &HashSet::new(), &others, max, slack);
        let mut shown: Vec<(u32, pb::ScenePlayer)> = me
            .view
            .iter()
            .map(|id| (*id, ch.members[id].placed_card()))
            .collect();
        shown.sort_by_key(|(id, _)| *id);
        let enter = notice(vec![action(
            player_id,
            SceneActionType::Enter,
            Some(me.placed_card()),
        )]);
        for (id, m) in ch.members.iter_mut() {
            if m.view.len() < max {
                m.view.insert(player_id);
                send(*id, m, SERVER_SYNC, enter.clone(), &mut self.broken);
            }
        }
        ch.members.insert(player_id, me);
        self.location.insert(player_id, key);
        shown.into_iter().map(|(_, c)| c).collect()
    }

    /// Take a player out of their channel: their passengers get off, LEAVE to everyone who saw
    /// them; what they held or
    /// put down in a plaza not theirs, and their campfires, go with them (a remove notice to
    /// those left).
    pub fn leave(&mut self, player_id: u32) -> Option<ChannelKey> {
        self.paired.remove(&player_id);
        let key = self.location.remove(&player_id)?;
        if let Some(ch) = self.channels.get_mut(&key) {
            ch.members.remove(&player_id);
            ch.seats.retain(|_, p| *p != player_id);
            ch.rides.retain(|_, p| *p != player_id);
            ch.empty_vehicle(player_id, &mut self.broken);
            let body = notice(vec![action(player_id, SceneActionType::Leave, None)]);
            for (id, m) in ch.members.iter_mut() {
                if m.view.remove(&player_id) {
                    send(*id, m, SERVER_SYNC, body.clone(), &mut self.broken);
                }
            }
            ch.put_out(|f| f.fire.player_id == player_id, &mut self.broken);
            ch.dice.remove(&player_id);
            let lent: Vec<i64> = (ch.lent.iter())
                .filter(|(_, (p, _))| *p == player_id)
                .map(|(id, _)| *id)
                .collect();
            let gone = (ch.hands.remove(&player_id).into_iter())
                .chain(lent.iter().filter_map(|id| ch.lent.remove(id)).map(|l| l.1));
            for piece in gone.collect::<Vec<_>>() {
                ch.tell_removed(&piece, &mut self.broken);
            }
            if ch.members.is_empty() {
                self.channels.remove(&key);
            }
        }
        Some(key)
    }

    // --- movement and changes -------------------------------------------------------------

    /// The player keeps this status from now on, in place of the one before.
    pub fn keep(&mut self, player_id: u32, status: pb::ScenePlayerActionStatus) {
        if let Some(m) = self.member_mut(player_id) {
            m.kept = Some(status);
        }
    }

    /// The player's status of this kind is over.
    pub fn end_kept(&mut self, player_id: u32, id: u32) {
        if let Some(m) = self.member_mut(player_id) {
            m.kept = m.kept.filter(|s| s.id != id);
        }
    }

    /// Movement from a player (SceneSyncData field 2 entries, see `sync::records`), and where
    /// it leaves them. Relayed at the next round.
    pub fn record(&mut self, player_id: u32, records: &[u8], at: Option<(Vec3, Vec3)>) {
        let Some(m) = self.member_mut(player_id) else {
            return;
        };
        if m.moved.len() + records.len() <= MOVED_MAX {
            m.moved.extend_from_slice(records);
        }
        if let Some((p, r)) = at {
            (m.pos, m.rot) = (Some(p), Some(r));
        }
    }

    /// A change the others see: the player's new card, and the UPDATE_* entries sent to the
    /// player and everyone who sees them. Their passengers get off first when the vehicle
    /// changes.
    pub fn update(
        &mut self,
        player_id: u32,
        card: pb::ScenePlayer,
        changes: Vec<pb::SceneServerData>,
    ) {
        let Some(&key) = self.location.get(&player_id) else {
            return;
        };
        let Some(ch) = self.channels.get_mut(&key) else {
            return;
        };
        if let Some(me) = ch.members.get_mut(&player_id) {
            let vehicle_before = me.card.vehicle_item_id;
            me.card = card;
            if me.card.vehicle_item_id != vehicle_before {
                ch.empty_vehicle(player_id, &mut self.broken);
            }
        }
        if changes.is_empty() {
            return;
        }
        let body = notice(vec![pb::ServerSceneSyncData {
            player_id,
            server_data: changes,
        }]);
        for (id, m) in &ch.members {
            if *id == player_id || m.view.contains(&player_id) {
                send(*id, m, SERVER_SYNC, body.clone(), &mut self.broken);
            }
        }
    }

    /// A notice about what a player does (an emote, an interaction) for that player and everyone
    /// shown that player. False if the player is in no channel (the caller tells them alone).
    pub fn tell_watchers<T: MsgId>(&mut self, player_id: u32, msg: &T) -> bool {
        let Some(&key) = self.location.get(&player_id) else {
            return false;
        };
        let Some(ch) = self.channels.get(&key) else {
            return false;
        };
        let body = msg.encode_to_vec();
        for (id, m) in &ch.members {
            if *id == player_id || m.view.contains(&player_id) {
                send(*id, m, T::ID, body.clone(), &mut self.broken);
            }
        }
        true
    }

    /// The same, for everyone shown that player but not the player.
    pub fn tell_others<T: MsgId>(&mut self, player_id: u32, msg: &T) {
        let Some(ch) = self
            .location
            .get(&player_id)
            .and_then(|k| self.channels.get(k))
        else {
            return;
        };
        let body = msg.encode_to_vec();
        for (id, m) in &ch.members {
            if *id != player_id && m.view.contains(&player_id) {
                send(*id, m, T::ID, body.clone(), &mut self.broken);
            }
        }
    }

    // --- seats ----------------------------------------------------------------------------

    /// Whether a player or a placed character has a seat of a channel.
    pub fn seat_taken(&self, key: ChannelKey, seat: Seat) -> bool {
        self.channels
            .get(&key)
            .is_some_and(|c| c.seats.contains_key(&seat) || c.placed.contains(&seat))
    }

    /// The seats the channel owner's placed characters have (set when a plaza is entered or
    /// its owner places or recalls one).
    pub fn set_placed(&mut self, key: ChannelKey, seats: impl IntoIterator<Item = Seat>) {
        if let Some(ch) = self.channels.get_mut(&key) {
            ch.placed = seats.into_iter().collect();
        }
    }

    /// Keep a plaza channel's furniture (its owner's, as the player entering was shown it).
    pub fn set_furniture(
        &mut self,
        key: ChannelKey,
        furniture: impl IntoIterator<Item = (i64, Piece)>,
    ) {
        if let Some(ch) = self.channels.get_mut(&key) {
            ch.furniture = furniture.into_iter().collect();
        }
    }

    /// The owner put a piece of their furniture down in their plaza channel (or took it up).
    pub fn put_furniture(&mut self, key: ChannelKey, id: i64, piece: Option<Piece>) {
        if let Some(ch) = self.channels.get_mut(&key) {
            match piece {
                Some(piece) => ch.furniture.insert(id, piece),
                None => ch.furniture.remove(&id),
            };
        }
    }

    /// The furniture that stands in the plaza a player is in, its owner's and visitors'.
    pub fn pieces_beside(&self, player_id: u32) -> impl Iterator<Item = Piece> + '_ {
        (self.channel_of(player_id).into_iter()).flat_map(|ch| {
            let lent = ch.lent.values().map(|(_, piece)| Piece::from(piece));
            ch.furniture.values().copied().chain(lent)
        })
    }

    fn channel_of(&self, player_id: u32) -> Option<&Channel> {
        self.channels.get(self.location.get(&player_id)?)
    }

    fn channel_of_mut(&mut self, player_id: u32) -> Option<&mut Channel> {
        self.channels.get_mut(self.location.get(&player_id)?)
    }

    /// The furniture a player holds in their channel.
    pub fn held(&self, player_id: u32) -> Option<&pb::FurnitureDetailsInfo> {
        self.channel_of(player_id)?.hands.get(&player_id)
    }

    /// Put furniture in a player's hands; false if they are in no channel.
    pub fn hold(&mut self, player_id: u32, piece: pb::FurnitureDetailsInfo) -> bool {
        self.channel_of_mut(player_id)
            .map(|ch| ch.hands.insert(player_id, piece))
            .is_some()
    }

    pub fn take_held(&mut self, player_id: u32) -> Option<pb::FurnitureDetailsInfo> {
        self.channel_of_mut(player_id)?.hands.remove(&player_id)
    }

    /// The piece a player put down in the plaza they visit.
    pub fn lent_by(&self, player_id: u32) -> Option<&pb::FurnitureDetailsInfo> {
        (self.channel_of(player_id)?.lent.values())
            .find(|(p, _)| *p == player_id)
            .map(|(_, piece)| piece)
    }

    /// A visitor puts a piece down in the plaza they are in; false if they are in no channel.
    pub fn lend(&mut self, player_id: u32, piece: pb::FurnitureDetailsInfo) -> bool {
        self.channel_of_mut(player_id)
            .map(|ch| ch.lent.insert(piece.furniture_id, (player_id, piece)))
            .is_some()
    }

    /// The visitor takes up the piece they put down.
    pub fn take_lent(&mut self, player_id: u32, id: i64) -> Option<pb::FurnitureDetailsInfo> {
        let ch = self.channel_of_mut(player_id)?;
        if ch.lent.get(&id)?.0 != player_id {
            return None;
        }
        ch.lent.remove(&id).map(|(_, piece)| piece)
    }

    /// What visitors put down and what players hold in a channel, as SceneGardenData lists
    /// them (otherPlayerFurnitureInfoMap, playerHandingFurnitureInfoMap).
    pub fn garden_extras(&self, key: ChannelKey) -> (Vec<OtherFurniture>, Vec<OtherFurniture>) {
        let Some(ch) = self.channels.get(&key) else {
            return Default::default();
        };
        let entry = |player_id: u32, piece: &pb::FurnitureDetailsInfo| {
            let data = pb::SceneGardenOtherPlayerData {
                player_id,
                furniture_info: Some(*piece),
            };
            (piece.furniture_id, data)
        };
        let lent = ch
            .lent
            .values()
            .map(|(p, piece)| entry(*p, piece))
            .collect();
        let hands = ch.hands.iter().map(|(p, piece)| entry(*p, piece)).collect();
        (lent, hands)
    }

    // --- campfires -------------------------------------------------------------------------

    /// The campfires burning in a channel, as SceneData.campFires.
    pub fn fires(&self, key: ChannelKey) -> Vec<pb::CampFire> {
        (self.channels.get(&key).into_iter())
            .flat_map(|c| &c.fires)
            .map(|f| f.fire)
            .collect()
    }

    /// Whether a fire burns within `reach` of `pos` in the player's channel.
    pub fn fire_near(&self, player_id: u32, pos: Vec3, reach: i64) -> bool {
        let Some(ch) = self.channel_of(player_id) else {
            return false;
        };
        (ch.fires.iter())
            .any(|f| (f.fire.pos.as_ref()).is_some_and(|p| within((p.x, p.y, p.z), pos, reach)))
    }

    /// The player lights a campfire in their channel (going out at `out_at`). Returns the fire with
    /// its id, or None if they are in no channel. Nobody is told of it here.
    pub fn light(
        &mut self,
        player_id: u32,
        fire: pb::CampFire,
        out_at: i64,
    ) -> Option<pb::CampFire> {
        self.last_fire += 1;
        let fire = pb::CampFire {
            id: self.last_fire,
            player_id,
            ..fire
        };
        let ch = self.channel_of_mut(player_id)?;
        ch.fires.push(Fire { fire, out_at });
        Some(fire)
    }

    /// The player puts out their campfire `id`; false if they have none of that id.
    pub fn douse(&mut self, player_id: u32, id: u32) -> bool {
        let broken = &mut self.broken;
        let Some(ch) = (self.location.get(&player_id)).and_then(|k| self.channels.get_mut(k))
        else {
            return false;
        };
        let theirs = |f: &Fire| f.fire.id == id && f.fire.player_id == player_id;
        let found = ch.fires.iter().any(theirs);
        ch.put_out(theirs, broken);
        found
    }

    /// Campfires whose time is up go out.
    pub fn burn_out(&mut self, now: i64) {
        for ch in self.channels.values_mut() {
            ch.put_out(|f| f.out_at <= now, &mut self.broken);
        }
    }

    /// A player's die lies in their channel now, in place of the one before.
    pub fn lay_die(&mut self, player_id: u32, die: Die) {
        if let Some(ch) = self.channel_of_mut(player_id) {
            ch.dice.insert(player_id, die);
        }
    }

    /// A player's die `id` is taken away, if it is the one lying there.
    pub fn take_die(&mut self, player_id: u32, id: u32) {
        if let Some(ch) = self.channel_of_mut(player_id) {
            ch.dice.retain(|p, die| *p != player_id || die.id != id);
        }
    }

    /// The dice lying within `reach` of the player's, theirs too, by player.
    pub fn dice_near(&self, player_id: u32, reach: i64) -> Vec<pb::ThrowDiceResult> {
        let Some(ch) = self.channel_of(player_id) else {
            return Vec::new();
        };
        let Some(own) = ch.dice.get(&player_id) else {
            return Vec::new();
        };
        let mut near: Vec<pb::ThrowDiceResult> = (ch.dice.iter())
            .filter(|(_, die)| within(own.pos, die.pos, reach))
            .filter_map(|(id, die)| {
                Some(pb::ThrowDiceResult {
                    dice_id: die.id,
                    pips: die.pips,
                    player_name: ch.members.get(id)?.card.player_name.clone(),
                    player_id: *id,
                    ..Default::default()
                })
            })
            .collect();
        near.sort_unstable_by_key(|d| d.player_id);
        near
    }

    /// A message for some of the players in one channel.
    pub fn tell_some<T: MsgId>(&mut self, key: ChannelKey, players: &[u32], msg: &T) {
        let Some(ch) = self.channels.get(&key) else {
            return;
        };
        let body = msg.encode_to_vec();
        for id in players {
            if let Some(m) = ch.members.get(id) {
                send(*id, m, T::ID, body.clone(), &mut self.broken);
            }
        }
    }

    /// A message for everyone in the player's channel but them.
    pub fn tell_rest<T: MsgId>(&mut self, player_id: u32, msg: &T) {
        let broken = &mut self.broken;
        if let Some(ch) = (self.location.get(&player_id)).and_then(|k| self.channels.get(k)) {
            ch.tell(msg, Some(player_id), broken);
        }
    }

    /// Everyone on a chair's seats in a channel stands up (its furniture was taken away). Returns
    /// who sat on which seat.
    pub fn clear_chair(&mut self, key: ChannelKey, chair: i64) -> Vec<(u32, Seat)> {
        let Some(ch) = self.channels.get_mut(&key) else {
            return Vec::new();
        };
        let sitters: Vec<(u32, Seat)> = (ch.seats.iter())
            .filter(|(seat, _)| seat.0 == chair)
            .map(|(seat, p)| (*p, *seat))
            .collect();
        for (_, seat) in &sitters {
            ch.seats.remove(seat);
        }
        sitters
    }

    /// A plaza channel's likes: every visitor sees and adds to the same count; None until the
    /// first visitor brings the owner's stored count.
    pub fn plaza_likes(&self, key: ChannelKey) -> Option<i64> {
        self.channels.get(&key)?.likes
    }

    pub fn set_plaza_likes(&mut self, key: ChannelKey, likes: i64) {
        if let Some(ch) = self.channels.get_mut(&key) {
            ch.likes = Some(likes);
        }
    }

    /// A plaza channel's visits, as `plaza_likes`.
    pub fn plaza_visits(&self, key: ChannelKey) -> Option<i64> {
        self.channels.get(&key)?.visits
    }

    pub fn set_plaza_visits(&mut self, key: ChannelKey, visits: i64) {
        if let Some(ch) = self.channels.get_mut(&key) {
            ch.visits = Some(visits);
        }
    }

    /// The scene's channels that have players, with how many.
    pub fn occupied(&self, scene_id: u32) -> impl Iterator<Item = (u32, usize)> + '_ {
        (self.channels.iter())
            .filter(move |((s, _), ch)| *s == scene_id && !ch.members.is_empty())
            .map(|((_, c), ch)| (*c, ch.members.len()))
    }

    /// A plaza channel's lock, as it was when a visitor came in or its owner changed it; None
    /// while nobody but its owner came.
    pub fn plaza_lock(&self, key: ChannelKey) -> Option<&pb::GardenBaseInfo> {
        self.channels.get(&key)?.plaza_lock.as_ref()
    }

    pub fn set_plaza_lock(&mut self, key: ChannelKey, info: pb::GardenBaseInfo) {
        if let Some(ch) = self.channels.get_mut(&key) {
            ch.plaza_lock = Some(info);
        }
    }

    /// The offline owner's stored plaza kept by its channel, if any.
    pub fn plaza_copy(&self, key: ChannelKey) -> Option<&[u8]> {
        self.channels.get(&key)?.plaza_copy.as_deref()
    }

    pub fn keep_plaza_copy(&mut self, key: ChannelKey, data: Vec<u8>) {
        if let Some(ch) = self.channels.get_mut(&key) {
            ch.plaza_copy = Some(data);
        }
    }

    /// The owner is online: their plaza comes from their own state from now on.
    pub fn drop_plaza_copy(&mut self, owner: u32) {
        if let Some(ch) = self.channels.get_mut(&(PLAZA, owner)) {
            ch.plaza_copy = None;
        }
    }

    /// The item of a furniture piece in the plaza the player is in.
    pub fn furniture_item(&self, player_id: u32, instance: i64) -> Option<u32> {
        self.channel_of(player_id)?
            .furniture
            .get(&instance)
            .map(|piece| piece.item)
    }

    /// The seat a player sits on in their channel.
    pub fn seat_of(&self, player_id: u32) -> Option<Seat> {
        self.channel_of(player_id)?
            .seats
            .iter()
            .find(|(_, p)| **p == player_id)
            .map(|(s, _)| *s)
    }

    /// Seat a player in their channel (the caller checks the seat is free). False if they are
    /// in no channel.
    pub fn sit(&mut self, player_id: u32, seat: Seat) -> bool {
        self.channel_of_mut(player_id)
            .map(|ch| ch.seats.insert(seat, player_id))
            .is_some()
    }

    /// The player stands up; returns the seat they had.
    pub fn stand(&mut self, player_id: u32) -> Option<Seat> {
        let seat = self.seat_of(player_id)?;
        self.channel_of_mut(player_id)?.seats.remove(&seat);
        Some(seat)
    }

    /// Who sits where in a channel, as SceneData.chairInfoList.
    pub fn chairs(&self, key: ChannelKey) -> Vec<pb::ChairInfo> {
        let mut list: Vec<pb::ChairInfo> = self
            .channels
            .get(&key)
            .into_iter()
            .flat_map(|c| &c.seats)
            .map(|(&(chair_id, seat_id), &player_id)| pb::ChairInfo {
                chair_id,
                seat_id,
                player_id,
            })
            .collect();
        list.sort_by_key(|c| (c.chair_id, c.seat_id));
        list
    }

    // --- vehicles -------------------------------------------------------------------------

    /// Whether `owner` has a vehicle out in the channel the player is in.
    pub fn vehicle_near(&self, player_id: u32, owner: u32) -> bool {
        (self.channel_of(player_id))
            .and_then(|ch| ch.members.get(&owner))
            .is_some_and(|m| m.card.vehicle_item_id != 0)
    }

    /// Whose vehicle a player rides in, and on which seat.
    pub fn ride_of(&self, player_id: u32) -> Option<Ride> {
        (self.channel_of(player_id)?.rides.iter())
            .find(|(_, p)| **p == player_id)
            .map(|(ride, _)| *ride)
    }

    /// Whether someone has this place, in the channel the player is in.
    pub fn ride_taken(&self, player_id: u32, ride: Ride) -> bool {
        self.channel_of(player_id)
            .is_some_and(|ch| ch.rides.contains_key(&ride))
    }

    /// Whether `player_id`'s vehicle carries `other`: themself, a passenger, or someone in a
    /// passenger's vehicle. Getting into `other`'s vehicle would close a loop then.
    pub fn carries(&self, player_id: u32, other: u32) -> bool {
        let mut at = other;
        while at != player_id {
            match self.ride_of(at) {
                Some((owner, _)) => at = owner,
                None => return false,
            }
        }
        true
    }

    /// Put a player on a place (the caller checks that it is free and closes no loop).
    pub fn ride(&mut self, player_id: u32, ride: Ride) {
        if let Some(ch) = self.channel_of_mut(player_id) {
            ch.rides.insert(ride, player_id);
        }
    }

    /// The player gets off; returns the place they had.
    pub fn get_off(&mut self, player_id: u32) -> Option<Ride> {
        let ride = self.ride_of(player_id)?;
        self.channel_of_mut(player_id)?.rides.remove(&ride);
        Some(ride)
    }

    /// The vehicles with passengers in a channel, as SceneData.vehicleInfoList.
    pub fn vehicles(&self, key: ChannelKey) -> Vec<pb::VehicleInfo> {
        let mut by_owner: BTreeMap<u32, Vec<(i32, u32)>> = BTreeMap::new();
        for (&(owner, seat), &passenger) in self.channels.get(&key).iter().flat_map(|c| &c.rides) {
            by_owner.entry(owner).or_default().push((seat, passenger));
        }
        (by_owner.into_iter())
            .map(|(chair_id, seats)| pb::VehicleInfo {
                chair_id,
                seat_info: seats.into_iter().collect(),
            })
            .collect()
    }

    /// A notice for every player in one channel (a plaza's change, whoever sees whom); false if
    /// no one is there.
    pub fn tell_channel<T: MsgId>(&mut self, key: ChannelKey, msg: &T) -> bool {
        let Some(ch) = self.channels.get(&key) else {
            return false;
        };
        let body = msg.encode_to_vec();
        for (id, m) in &ch.members {
            send(*id, m, T::ID, body.clone(), &mut self.broken);
        }
        !ch.members.is_empty()
    }

    /// A notice for every player in the world (the time of day).
    pub fn broadcast<T: MsgId>(&mut self, msg: &T) {
        let body = msg.encode_to_vec();
        for ch in self.channels.values() {
            for (id, m) in &ch.members {
                send(*id, m, T::ID, body.clone(), &mut self.broken);
            }
        }
    }

    /// The change of the weather, for every player in a scene that has it (game::weather).
    pub fn tell_weather(&mut self, change: &pb::SceneWeatherChangeNotice) {
        if !self.settings.rain_in_plaza_only {
            return self.broadcast(change);
        }
        let plazas: Vec<ChannelKey> = (self.channels.keys().copied())
            .filter(|&(scene, _)| scene == PLAZA)
            .collect();
        for key in plazas {
            self.tell_channel(key, change);
        }
    }

    /// One round: every client gets the movement of the players it is shown (and its own) since
    /// the last round; every `view_every` rounds who sees whom is worked out again first.
    pub fn round(&mut self) {
        self.rounds += 1;
        let every = u64::from(self.settings.view_every.max(1));
        let refresh = self.rounds.is_multiple_of(every);
        let (max, slack) = (self.settings.view, self.settings.view_slack);
        let head = sync::notice_head();
        for ch in self.channels.values_mut() {
            if refresh {
                refresh_views(ch, max, slack, &mut self.broken);
            }
            let entries: HashMap<u32, Vec<u8>> = ch
                .members
                .iter_mut()
                .filter(|(_, m)| !m.moved.is_empty())
                .map(|(id, m)| (*id, sync::entry(*id, &std::mem::take(&mut m.moved))))
                .collect();
            if entries.is_empty() {
                continue;
            }
            for (id, m) in &ch.members {
                let mut body = head.clone();
                let mine = entries.get(id).into_iter();
                let theirs = m.view.iter().filter_map(|o| entries.get(o));
                for e in mine.chain(theirs) {
                    body.extend_from_slice(e);
                }
                if body.len() > head.len() {
                    send(*id, m, PLAYER_SYNC, body, &mut self.broken);
                }
            }
        }
    }

    /// Members whose outbox was full since the last call (to be disconnected).
    pub fn take_broken(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.broken)
    }
}

/// Work out again who each member is shown; ENTER/LEAVE for the differences, one notice each.
fn refresh_views(ch: &mut Channel, max: usize, slack: usize, broken: &mut Vec<u32>) {
    let at: Vec<(u32, Option<Vec3>)> = ch.members.iter().map(|(id, m)| (*id, m.pos)).collect();
    for (id, _) in &at {
        let m = &ch.members[id];
        let others: Vec<(u32, Option<Vec3>)> =
            at.iter().filter(|(o, _)| o != id).copied().collect();
        let next = view::choose(m.pos, &m.view, &others, max, slack);
        if next == m.view {
            continue;
        }
        let mut gone: Vec<u32> = m.view.difference(&next).copied().collect();
        let mut new: Vec<u32> = next.difference(&m.view).copied().collect();
        gone.sort_unstable();
        new.sort_unstable();
        let data = gone
            .iter()
            .map(|g| action(*g, SceneActionType::Leave, None))
            .chain(new.iter().map(|n| {
                action(
                    *n,
                    SceneActionType::Enter,
                    Some(ch.members[n].placed_card()),
                )
            }))
            .collect();
        let m = ch.members.get_mut(id).expect("member");
        m.view = next;
        send(*id, m, SERVER_SYNC, notice(data), broken);
    }
}
