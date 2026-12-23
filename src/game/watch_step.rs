//! Watch Step's event (activity 2102): what its missions count.
//!
//! The missions are event quests (game::activity_quests) whose conditions have kinds of their own,
//! FIRST_KIND to LAST_KIND, above the client's. They are read from a player's tally (`count`), as
//! the conditions on what a player holds are: the tally only grows, so a mission that opens later
//! has everything since the event began.
//!
//! A round counts with the results, for who is still in the room (`round`). On the floor an
//! Interaction Action counts as it is made (`acted`), Hug Slam for both once the second joins in
//! (`joined`, `due`). Falling through a Crumble Block is seen in the player's own movement
//! (`moved`): they stood on it, and are lower a moment later. The client drops the block and says
//! nothing.
//!
//! Record: Activities, kind TALLY, id = the event.

use std::collections::HashMap;

use super::{Ctx, Game, PlayerState, friendship, garden, periods};
use crate::gamedata::GameData;
use crate::gamedata::quests::Condition;
use crate::log::{unix_ms, unix_now};
use crate::proto::pb;
use crate::store::{System, Vec3};

pub const ACTIVITY: u32 = 2102;
/// The first Crumble Block, as an item and as furniture; those in the colors of the game's own
/// blocks (5040006 to 5040063) are 9000 above these.
pub const BLOCK: u32 = 5_049_001;
const COLORED: std::ops::RangeInclusive<u32> = 5_049_006..=5_049_063;
/// Hug Slam's action.
pub const HUG_SLAM: u32 = 10_043;

pub fn is_block(item: u32) -> bool {
    item == BLOCK || COLORED.contains(&item)
}

/// The missions' condition kinds. Those with a threshold have it as their first Param.
pub mod kind {
    pub const DAYS: u32 = 901;
    pub const ROUNDS: u32 = 902;
    pub const LONGEST: u32 = 903;
    pub const TIME: u32 = 904;
    pub const OUTLASTED: u32 = 905;
    pub const MAPS: u32 = 906;
    pub const STARS: u32 = 907;
    pub const FALLS: u32 = 908;
    pub const FIRST_TO_FALL: u32 = 909;
    pub const LED: u32 = 910;
    pub const WITH_FRIEND: u32 = 911;
    pub const COLOR_CHANGES: u32 = 912;
    pub const ACTIONS: u32 = 913;
    pub const BLOCK_FALLS: u32 = 914;
    pub const EARLY_FALLS: u32 = 915;
    pub const FALLS_TOGETHER: u32 = 916;
    pub const CHARACTERS: u32 = 917;
    pub const SAME_PARTY: u32 = 918;
    pub const MAP_AGAIN: u32 = 919;
    pub const BLOCKS_PLACED: u32 = 920;
    pub const LAST_STANDING: u32 = 921;
    pub const NOT_FIRST: u32 = 922;
    pub const STAR_ROUNDS: u32 = 923;
    pub const STAY_ROUNDS: u32 = 924;
    pub const STAY_MAPS: u32 = 925;
    pub const HUG_SLAM: u32 = 926;
}
pub const FIRST_KIND: u32 = kind::DAYS;
pub const LAST_KIND: u32 = kind::HUG_SLAM;

/// Activities record kind of the tally (those below are the activity types').
const TALLY: i64 = 100;
/// "Fall within the first 15 seconds", "within 2 seconds of someone else".
pub const EARLY_S: i64 = 15;
pub const TOGETHER_S: i64 = 2;
/// The floor gets its next colors this often.
pub const COLORS_S: i64 = 30;

/// One map, as often as it was played.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Played {
    #[prost(uint32, tag = "1")]
    pub map: u32,
    #[prost(uint32, tag = "2")]
    pub rounds: u32,
    /// The longest time on its floor, seconds.
    #[prost(uint32, tag = "3")]
    pub longest: u32,
}

/// What a player did since the event began.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Tally {
    #[prost(uint32, tag = "1")]
    pub days: u32,
    /// The game day of the last round.
    #[prost(int64, tag = "2")]
    pub last_day: i64,
    #[prost(message, repeated, tag = "3")]
    pub maps: Vec<Played>,
    /// The seconds on the floor of every round, for "Stay up .. seconds in .. rounds".
    #[prost(uint32, repeated, tag = "4")]
    pub seconds: Vec<u32>,
    #[prost(uint32, tag = "5")]
    pub outlasted: u32,
    /// Rounds by their stars: 1, 2, 3.
    #[prost(uint32, repeated, tag = "6")]
    pub by_stars: Vec<u32>,
    #[prost(uint32, tag = "7")]
    pub falls: u32,
    #[prost(uint32, tag = "8")]
    pub first_to_fall: u32,
    #[prost(uint32, tag = "9")]
    pub not_first: u32,
    #[prost(uint32, tag = "10")]
    pub early_falls: u32,
    #[prost(uint32, tag = "11")]
    pub falls_together: u32,
    /// Rounds in which one other at most lasted longer.
    #[prost(uint32, tag = "12")]
    pub last_standing: u32,
    #[prost(uint32, tag = "13")]
    pub led: u32,
    #[prost(uint32, tag = "14")]
    pub with_friend: u32,
    #[prost(uint32, tag = "15")]
    pub color_changes: u32,
    #[prost(uint32, tag = "16")]
    pub actions: u32,
    #[prost(uint32, repeated, tag = "17")]
    pub characters: Vec<u32>,
    /// Who played the last round, in order, and how many in a row they have.
    #[prost(uint32, repeated, tag = "18")]
    pub party: Vec<u32>,
    #[prost(uint32, tag = "19")]
    pub in_a_row: u32,
    #[prost(uint32, tag = "20")]
    pub longest_row: u32,
    #[prost(uint32, tag = "21")]
    pub block_falls: u32,
    #[prost(uint32, tag = "22")]
    pub hug_slams: u32,
}

/// A round as it ended, the same for everyone who sees the results.
#[derive(Debug, Clone)]
pub struct Round {
    pub map: u32,
    pub stars: u32,
    pub leader: u32,
    /// Everyone still in the room.
    pub players: Vec<u32>,
    /// Who fell, and how far into the play (ms); players who left since are among them.
    pub fell: HashMap<u32, i64>,
    /// How long the play lasted (ms).
    pub ended: i64,
}

impl Round {
    fn lasted(&self, player: u32) -> i64 {
        self.fell.get(&player).copied().unwrap_or(self.ended)
    }
}

impl Tally {
    /// Counts a round of `me`, played on game day `day` as `character`.
    pub fn add(&mut self, r: &Round, me: u32, day: i64, character: u32, friend: bool) {
        if self.days == 0 || self.last_day != day {
            self.days += 1;
            self.last_day = day;
        }
        let mine = r.lasted(me);
        let seconds = (mine / 1000) as u32;
        self.seconds.push(seconds);
        match self.maps.iter_mut().find(|m| m.map == r.map) {
            Some(m) => {
                m.rounds += 1;
                m.longest = m.longest.max(seconds);
            }
            None => self.maps.push(Played {
                map: r.map,
                rounds: 1,
                longest: seconds,
            }),
        }
        self.by_stars.resize(3, 0);
        if let Some(n) = (r.stars as usize)
            .checked_sub(1)
            .and_then(|i| self.by_stars.get_mut(i))
        {
            *n += 1;
        }
        let others = || r.fell.iter().filter(|&(&id, _)| id != me);
        self.outlasted += others().filter(|&(_, &at)| at < mine).count() as u32;
        let earliest = r.fell.values().min().copied();
        if let Some(&at) = r.fell.get(&me) {
            self.falls += 1;
            self.early_falls += u32::from(at < EARLY_S * 1000);
            let together = others().any(|(_, &t)| (t - at).abs() <= TOGETHER_S * 1000);
            self.falls_together += u32::from(together);
            self.first_to_fall += u32::from(earliest == Some(at));
        }
        self.not_first += u32::from(earliest.is_some_and(|at| at < mine));
        let standing = r.players.iter().filter(|p| !r.fell.contains_key(p));
        let longer = standing
            .chain(r.fell.keys())
            .filter(|&&p| r.lasted(p) > mine);
        self.last_standing += u32::from(longer.count() <= 1);
        self.led += u32::from(r.leader == me);
        self.with_friend += u32::from(friend);
        self.color_changes += (r.ended / (COLORS_S * 1000)) as u32;
        if character != 0 && !self.characters.contains(&character) {
            self.characters.push(character);
        }
        let mut party = r.players.clone();
        party.sort_unstable();
        self.in_a_row = if party == self.party {
            self.in_a_row + 1
        } else {
            1
        };
        self.party = party;
        self.longest_row = self.longest_row.max(self.in_a_row);
    }

    /// Where a mission stands; None for BLOCKS_PLACED, which is not in the tally.
    pub fn count(&self, c: &Condition) -> Option<u32> {
        let over = c.params.first().copied().unwrap_or(0);
        let rounds = || self.maps.iter().map(|m| m.rounds).sum::<u32>();
        let n = |n: usize| n as u32;
        let stars = |from: usize| self.by_stars.iter().skip(from.max(1) - 1);
        Some(match c.kind {
            kind::DAYS => self.days,
            kind::ROUNDS => rounds(),
            kind::LONGEST => self.seconds.iter().max().copied().unwrap_or(0),
            kind::TIME => self.seconds.iter().sum(),
            kind::OUTLASTED => self.outlasted,
            kind::MAPS => n(self.maps.len()),
            kind::STARS => (1..).zip(&self.by_stars).map(|(s, r)| s * r).sum(),
            kind::FALLS => self.falls,
            kind::FIRST_TO_FALL => self.first_to_fall,
            kind::LED => self.led,
            kind::WITH_FRIEND => self.with_friend,
            kind::COLOR_CHANGES => self.color_changes,
            kind::ACTIONS => self.actions,
            kind::BLOCK_FALLS => self.block_falls,
            kind::EARLY_FALLS => self.early_falls,
            kind::FALLS_TOGETHER => self.falls_together,
            kind::CHARACTERS => n(self.characters.len()),
            kind::SAME_PARTY => self.longest_row,
            kind::MAP_AGAIN => rounds() - n(self.maps.len()),
            kind::LAST_STANDING => self.last_standing,
            kind::NOT_FIRST => self.not_first,
            kind::STAR_ROUNDS => stars(over as usize).sum(),
            kind::STAY_ROUNDS => n(self.seconds.iter().filter(|&&s| s >= over).count()),
            kind::STAY_MAPS => n(self.maps.iter().filter(|m| m.longest >= over).count()),
            kind::HUG_SLAM => self.hug_slams,
            _ => return None,
        })
    }
}

fn open(data: &GameData) -> bool {
    (data.activity_quests.get(ACTIVITY)).is_some_and(|e| e.open_at(unix_now()))
}

pub fn tally(p: &PlayerState) -> Tally {
    p.record(System::Activities, TALLY, ACTIVITY.into())
        .unwrap_or_default()
}

/// Changes the tally while the event runs; its missions are read again after the request.
fn change(ctx: &mut Ctx, with: impl FnOnce(&mut Tally)) {
    if !open(ctx.data()) {
        return;
    }
    let mut t = tally(ctx.player);
    with(&mut t);
    ctx.player
        .put_record(System::Activities, TALLY, ACTIVITY.into(), &t, &mut ctx.uow);
    ctx.quests.state_changed();
}

/// Where the mission with this condition stands, if it is one of the event's.
pub fn count(p: &PlayerState, c: &Condition) -> Option<u32> {
    match c.kind {
        kind::BLOCKS_PLACED => Some(blocks_of(p).len() as u32),
        FIRST_KIND..=LAST_KIND => tally(p).count(c),
        _ => None,
    }
}

/// The player sees the results of a round.
pub fn round(ctx: &mut Ctx, r: &Round) {
    let me = ctx.player.id();
    let friend = (r.players.iter()).any(|&p| p != me && friendship::is_friend(ctx.player, p));
    let (day, character) = (periods::today(ctx), ctx.player.row.team[0]);
    change(ctx, |t| t.add(r, me, day, character, friend));
}

/// The player made an action: it counts if it is an Interaction Action. The phone and carrying
/// are actions of no emote.
pub fn acted(ctx: &mut Ctx, action: u32) {
    let emote = ctx.data().actions.rule(action).is_some();
    if emote && ctx.world.halls.on_a_floor(ctx.player.id(), unix_ms()) {
        change(ctx, |t| t.actions += 1);
    }
}

/// The player joined in `starter`'s action for two: it counts for both, for the starter with the
/// next tick (`due`).
pub fn joined(ctx: &mut Ctx, starter: u32, action: u32) {
    if action == HUG_SLAM {
        change(ctx, |t| t.hug_slams += 1);
        ctx.world.hug_slams.push(starter);
    }
}

pub fn due(game: &mut Game) {
    for player in std::mem::take(&mut game.world.hug_slams) {
        if let Some(sid) = game.session_of(player) {
            game.with_ctx(sid, None, |ctx| change(ctx, |t| t.hug_slams += 1));
        }
    }
}

// --- Crumble Blocks -------------------------------------------------------------------------

/// A block's size (cm): its height, and how far from its middle one still stands on it.
pub const HEIGHT: i32 = 114;
const REACH: i32 = 85;
/// How far from its top one stands on it, and how far below it one has fallen.
const ON_TOP: i32 = 45;
const FALLEN: i32 = 60;
/// The block drops 0.7 seconds after the step; so long after, one has fallen.
const WITHIN_MS: i64 = 3000;
/// The blocks around are looked up again after this long.
const LOOK_MS: i64 = 5000;

/// The Crumble Blocks around a player, and the one they stand on. Not kept.
#[derive(Debug, Default)]
pub struct Around {
    owner: u32,
    looked_ms: i64,
    blocks: Vec<Vec3>,
    on: Option<(Vec3, i64)>,
}

impl Around {
    /// The player is at `at`: whether they fell through a block they stood on.
    pub fn moved(&mut self, at: Vec3, now: i64) -> bool {
        let over = |b: &Vec3| (at.0 - b.0).abs() <= REACH && (at.2 - b.2).abs() <= REACH;
        if let Some((b, since)) = self.on
            && now - since <= WITHIN_MS
            && over(&b)
            && at.1 <= b.1 + HEIGHT - FALLEN
        {
            self.on = None;
            return true;
        }
        let top = |b: &&Vec3| over(b) && (at.1 - b.1 - HEIGHT).abs() <= ON_TOP;
        if let Some(b) = self.blocks.iter().find(top) {
            self.on = Some((*b, now));
        }
        false
    }

    pub fn see(&mut self, owner: u32, blocks: Vec<Vec3>, now: i64) {
        (self.owner, self.looked_ms, self.blocks) = (owner, now, blocks);
    }
}

/// Where a piece of furniture stands, if it is a Crumble Block.
fn block_at(piece: &pb::FurnitureDetailsInfo) -> Option<Vec3> {
    let at = piece.pos.unwrap_or_default();
    is_block(piece.furniture_item_id).then_some((at.x, at.y, at.z))
}

/// The Crumble Blocks in a player's own plaza.
fn blocks_of(p: &PlayerState) -> Vec<Vec3> {
    let pieces = garden::own_garden(p).garden_furniture_info_map;
    pieces.values().filter_map(block_at).collect()
}

/// The player put a piece of furniture down: BLOCKS_PLACED may have moved, and the blocks around
/// are looked up again at their next step.
pub fn placed(ctx: &mut Ctx) {
    ctx.player.crumble_blocks = Around::default();
    ctx.quests.state_changed();
}

/// The player moved.
pub fn moved(ctx: &mut Ctx, at: Vec3) {
    if !open(ctx.data()) {
        return;
    }
    let me = ctx.player.id();
    let Some(owner) = ctx.world.plaza_with(me, is_block) else {
        return;
    };
    let now = unix_ms();
    let around = &ctx.player.crumble_blocks;
    if around.owner != owner || now - around.looked_ms > LOOK_MS {
        let mut blocks = if owner == me {
            blocks_of(ctx.player)
        } else {
            ctx.others.get(&owner).map(blocks_of).unwrap_or_default()
        };
        blocks.extend(ctx.world.lent_beside(me).filter_map(block_at));
        ctx.player.crumble_blocks.see(owner, blocks, now);
    }
    if ctx.player.crumble_blocks.moved(at, now) {
        change(ctx, |t| t.block_falls += 1);
    }
}
