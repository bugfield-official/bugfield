//! The Game Hall: party minigames played around a beacon (game::game_hall), and the Game Coins
//! that start them (game::game_coins).
//!
//!   TeamGameplay Mode     each mode and its sub modes: the play mode (NewPlayMode:
//!                         EMultiplayerPlayMode), how many players (PlayerMin-PlayerMax), what
//!                         starting a game costs (RoomCost: item, count)
//!   TeamGameplay SubMode  a sub mode's maps (gameplay ids, one picked per game)
//!   TeamGameplayMaps      each map's time limit, star thresholds and pieces, read from its prefab;
//!                         a collapsing floor's place (cm: its middle, how high players on it
//!                         are at least, and how far it reaches from the middle)
//!   GlobalConfig          TeamNameMaxLen, BeaconRange (m), TeamKickRejoinCD, TeamPlayReadyTimeout,
//!                         TeamPlayPlatformHideWaitTime, TeamPlayPlatformFinishDelay (ms),
//!                         TeamGameMaxTime, TeamGameRestrictJoin; GameCoinIni / Max /
//!                         TimeRecover / Buy; GameCredits_ItemId / WeekMax / DayBonus
//! Modes: 1001 balloons (DestroyObject), 1002 platform parkour (MagicPlatform) and 1006 the
//! collapsing floor (Collapse). The other sub modes (spear fight, ...) belong to no mode.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::items::Items;
use super::rows;

const CM: i64 = 100;
/// EMultiplayerPlayMode of the modes.
pub const BALLOONS: i32 = 1;
pub const PLATFORMS: i32 = 2;
pub const COLLAPSE: i32 = 5;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ModeRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    mode_items: Vec<SubModeRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SubModeRow {
    sub_mode_id: u32,
    #[serde(default)]
    player_min: u32,
    #[serde(default)]
    player_max: u32,
    #[serde(default)]
    new_play_mode: i32,
    #[serde(default)]
    room_cost: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MapsRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    sub_mode_items: Vec<MapRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MapRow {
    index: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MapRulesRow {
    #[serde(rename = "ID")]
    id: u32,
    time_limit: u32,
    stars: Vec<u32>,
    #[serde(default)]
    balloons: u32,
    #[serde(default)]
    platforms: u32,
    #[serde(default)]
    tiles: u32,
    floor: Option<Floor>,
}

/// Where a collapsing floor is (cm).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Floor {
    pub x: i32,
    pub z: i32,
    /// Lower than this is off the floor.
    pub lowest: i32,
    /// From the middle to each side.
    pub reach: i32,
}

impl Floor {
    /// Whether someone at (x, y, z) is on the floor or in the air above it.
    pub fn holds(&self, (x, y, z): (i32, i32, i32)) -> bool {
        y >= self.lowest && (x - self.x).abs() <= self.reach && (z - self.z).abs() <= self.reach
    }

    /// Whether furniture that stands at (x, y, z) may be in the way of the floor, of who plays on
    /// it or of who falls: no table has a piece's size.
    pub fn is_near(&self, (x, y, z): (i32, i32, i32)) -> bool {
        const BESIDE: i32 = 300;
        const BELOW: i32 = 600;
        const ABOVE: i32 = 1100;
        (self.lowest - BELOW..=self.lowest + ABOVE).contains(&y)
            && (x - self.x).abs() <= self.reach + BESIDE
            && (z - self.z).abs() <= self.reach + BESIDE
    }
}

/// One sub mode of a mode: what a party plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubMode {
    pub mode_id: u32,
    pub sub_mode_id: u32,
    /// EMultiplayerPlayMode
    pub play_mode: i32,
    pub min_players: u32,
    pub max_players: u32,
    /// What starting a game takes (item, count).
    pub cost: Option<(u32, i64)>,
    /// Its maps (gameplay ids).
    pub maps: Vec<u32>,
}

/// A map's rules, from its prefab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    pub gameplay_id: u32,
    pub time_limit_s: i64,
    /// What 1, 2 and 3 stars take: balloons burst, the percent of players who finish, or the
    /// percent of the longest play everyone lasts on a collapsing floor.
    pub stars: Vec<u32>,
    /// Its balloons (ids 0..n), platforms (ids 1..n, n the goal) or tiles.
    pub pieces: u32,
    /// Where it is, for a collapsing floor.
    pub floor: Option<Floor>,
}

impl Map {
    /// The stars `got` (counted as `stars` says) earns.
    pub fn stars_for(&self, got: u32) -> u32 {
        self.stars.iter().filter(|&&need| got >= need).count() as u32
    }
}

/// Game Coins (item GameCoin): what a player starts with, holds at most, regains and buys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coins {
    pub item: u32,
    pub start: i64,
    pub max: i64,
    /// One coin comes back every this many seconds of server time (a fixed clock: 00:00, 03:00,
    /// ...).
    pub every_s: i64,
    /// What buying one coin costs (currency, price).
    pub price: Option<(u32, i64)>,
}

/// Game Points (GameCredits): the item games pay, the week's most and the day's first-game bonus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credits {
    pub item: u32,
    pub week_max: i64,
    pub day_bonus: i64,
}

#[derive(Debug, Default)]
pub struct GameHall {
    /// (mode, sub mode) -> the sub mode.
    modes: HashMap<(u32, u32), SubMode>,
    /// Gameplay id -> the map.
    maps: HashMap<u32, Map>,
    /// The most characters a party name may have.
    pub name_max: usize,
    /// How near the beacon members must be (cm).
    pub beacon_reach: i64,
    /// How long a kicked player cannot join that party again (s).
    pub kick_rejoin_s: i64,
    /// How long a room waits for its players to be ready (s).
    pub ready_timeout_s: i64,
    /// How long a platform no one holds takes to go (ms).
    pub hide_wait_ms: i64,
    /// From the last finisher to the results (ms).
    pub finish_delay_ms: i64,
    /// The longest any game lasts (s).
    pub max_game_s: i64,
    /// How long a player who left a game by going offline cannot make or join a party (s).
    pub restrict_join_s: i64,
    pub coins: Option<Coins>,
    pub credits: Option<Credits>,
}

impl GameHall {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let maps_of: HashMap<u32, Vec<u32>> = rows::<MapsRow>(dir, "TeamGameplay.json", "SubMode")?
            .into_iter()
            .map(|r| (r.id, r.sub_mode_items.iter().map(|m| m.index).collect()))
            .collect();
        let maps: HashMap<u32, Map> = rows::<MapRulesRow>(dir, "TeamGameplayMaps.json", "Maps")?
            .into_iter()
            .map(|r| {
                let map = Map {
                    gameplay_id: r.id,
                    time_limit_s: r.time_limit.into(),
                    stars: r.stars,
                    pieces: r.balloons.max(r.platforms).max(r.tiles),
                    floor: r.floor,
                };
                (r.id, map)
            })
            .collect();
        let mut modes = HashMap::new();
        for mode in rows::<ModeRow>(dir, "TeamGameplay.json", "Mode")? {
            for s in mode.mode_items {
                let cost = match s.room_cost[..] {
                    [item, n] => Some((u32::try_from(item)?, n)),
                    [] => None,
                    _ => bail!("sub mode {}: RoomCost {:?}", s.sub_mode_id, s.room_cost),
                };
                let sub = SubMode {
                    mode_id: mode.id,
                    sub_mode_id: s.sub_mode_id,
                    play_mode: s.new_play_mode,
                    min_players: s.player_min,
                    max_players: s.player_max,
                    cost,
                    maps: maps_of.get(&s.sub_mode_id).cloned().unwrap_or_default(),
                };
                if sub.maps.is_empty() {
                    bail!("sub mode {} has no maps", s.sub_mode_id);
                }
                for id in &sub.maps {
                    let map = (maps.get(id))
                        .with_context(|| format!("map {id}: not in TeamGameplayMaps.json"))?;
                    if map.pieces == 0 || map.stars.is_empty() {
                        bail!("map {id}: no pieces or stars");
                    }
                    if sub.play_mode == COLLAPSE && map.floor.is_none() {
                        bail!("map {id}: a collapsing floor without its place");
                    }
                }
                modes.insert((mode.id, s.sub_mode_id), sub);
            }
        }
        let number = |key: &str, default: i64| items.global_number(key).unwrap_or(default);
        let buy = items.global_numbers("GameCoinBuy").unwrap_or_default();
        let price = match buy[..] {
            [currency, price, 1] => Some((u32::try_from(currency)?, price)),
            _ => None,
        };
        let coins = number("GameCoinMax", 0).gt(&0).then(|| {
            Coins {
                // The coin every mode costs.
                item: (modes.values())
                    .find_map(|s| s.cost.map(|c| c.0))
                    .unwrap_or_default(),
                start: number("GameCoinIni", 0),
                max: number("GameCoinMax", 0),
                every_s: number("GameCoinTimeRecover", 0),
                price,
            }
        });
        let credits = number("GameCredits_ItemId", 0).gt(&0).then(|| Credits {
            item: number("GameCredits_ItemId", 0) as u32,
            week_max: number("GameCredits_WeekMax", 0),
            day_bonus: number("GameCredits_DayBonus", 0),
        });
        Ok(Self {
            modes,
            maps,
            name_max: usize::try_from(number("TeamNameMaxLen", 20))?,
            beacon_reach: number("BeaconRange", 7) * CM,
            kick_rejoin_s: number("TeamKickRejoinCD", 0),
            ready_timeout_s: number("TeamPlayReadyTimeout", 10),
            hide_wait_ms: number("TeamPlayPlatformHideWaitTime", 5) * 1000,
            finish_delay_ms: number("TeamPlayPlatformFinishDelay", 600),
            max_game_s: number("TeamGameMaxTime", 1800),
            restrict_join_s: number("TeamGameRestrictJoin", 300),
            coins,
            credits,
        })
    }

    pub fn sub_mode(&self, mode_id: u32, sub_mode_id: u32) -> Option<&SubMode> {
        self.modes.get(&(mode_id, sub_mode_id))
    }

    pub fn map(&self, gameplay_id: u32) -> Option<&Map> {
        self.maps.get(&gameplay_id)
    }
}
