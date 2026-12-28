//! Dungeons (Dungeon.json Dungeon) and what a resource stage's final box pays
//! (ResourceDungeons.json).
//!
//! Resource dungeons (EMissionType ResourceDungeon: the Sequence, Training, Model and Phantom
//! Moon Fields) are series of stages: each stage opens with the player's level (NeedPlayerLevel)
//! once the stage before it (DungeonID) was cleared, if its field opens it at all
//! (ResourceDungeons.json Open). Each clear ends with a final box paying the stage's pool
//! (ResourceDungeons.json Pool) for ItemID x ItemNum (Energy); a stage that IsCanSweep pays the
//! same without the run, once cleared.
//!
//! Aberrant Fields (EMissionType Dungeon) list their objectives (DungeonQuest: Achieve
//! conditions counted in that field); completing every one of them pays the field's RewardID.
//!
//! An event's dungeon is entered from an NPC in the plaza (NPC.json: the function that opens it),
//! which stands there between two times: the dungeon runs with it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::quests::{Condition, load_conditions};
use super::rows;
use super::shop::parse_time;
use crate::proto::pb::{EAchieveCondition, EMissionType};

#[derive(Debug, Clone)]
pub struct Dungeon {
    pub id: u32,
    /// WorldID: the field or event map it is entered from, if any.
    pub world_id: Option<u32>,
    /// The level it plays in.
    pub scene_id: u32,
    /// UseCharacterMaxNumber: 1 or 3.
    pub max_chars: usize,
    /// RewardID (a world-level reward pool): what clearing it gives, or for a dungeon with
    /// objectives what completing them all gives.
    pub reward_id: Option<u32>,
    /// StarTimer1..3: seconds within which a run earns 3, 2, 1 stars.
    pub star_timers: Vec<u32>,
    /// NewMissionType: its EMissionType (Dungeon, ResourceDungeon, AbyssDungeon, ...).
    pub mission: u32,
    /// NeedPlayerLevel
    pub need_level: u32,
    /// DungeonID: the stage cleared before this one opens.
    pub previous: Option<u32>,
    /// ItemID x ItemNum: what a resource stage's reward costs (its final box, or a sweep).
    pub cost: Option<(u32, i64)>,
    /// IsCanSweep
    pub sweepable: bool,
    /// A resource stage's final box: the reward pool it pays.
    pub final_box: Option<u32>,
    /// `false` for a resource stage that its field does not open.
    pub open: bool,
    /// An Aberrant Field's chests (TreasureBox ids), each at its index in this list
    /// (AberrantFields.json; empty for other dungeons and fields whose level was not read).
    pub chests: Vec<u32>,
    /// An Aberrant Field's Yellow Stars (coin indexes 0..coins).
    pub coins: u32,
    /// An Aberrant Field's objectives (DungeonQuest), in their table order; empty for others.
    pub objectives: Vec<Objective>,
    /// When an event's dungeon runs; None for a dungeon that is always there.
    pub event: Option<Event>,
}

/// The time an event's dungeon runs, both ends included (unix seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub opens: i64,
    pub closes: i64,
}

impl Event {
    pub fn open_at(&self, now: i64) -> bool {
        (self.opens..=self.closes).contains(&now)
    }
}

/// An Aberrant Field objective: an Achieve condition counted in its field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Objective {
    /// The Achieve condition, the id the client knows the objective by.
    pub id: u32,
    pub goal: Goal,
    /// CountParam: how many it takes.
    pub target: u32,
}

/// What an objective counts in its field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    /// DungeonKillMonestType: monsters of this EMonsterTag (the boss) defeated.
    KillTagged(u32),
    /// DungeonKillMonest: monsters of this id defeated.
    Kill(u32),
    /// OpenDungeonSpecialTypeTreasureBox of DungeonNormal: chests opened, in the open or sealed.
    OpenChests,
    /// GetDungeonCoin: Yellow Stars collected.
    Stars,
}

impl Dungeon {
    pub fn is_resource(&self) -> bool {
        self.mission == EMissionType::ResourceDungeon as u32
    }

    /// Whether it is a Resource Field, a place to gather in, entered with a key
    /// (gamedata::field_keys).
    pub fn is_key_field(&self) -> bool {
        self.mission == EMissionType::GatherDungeon as u32
    }

    /// What a chest of this dungeon (by index) is and the pool it pays: an event's dungeon's own
    /// (`gingerbread_house_pool`), else an Aberrant Field's (`chest_pool`).
    ///
    /// The field's chests in the open and its sealed ones pay their kind's pools in the order of
    /// their variants: the k-th lowest pays pool k (a field's variants run 1, 2, ..., except for
    /// Dream City's open chests 1, 3, 4 and sealed 1, 3).
    pub fn chest_pool(&self, kinds: &DungeonChests, index: usize) -> Option<(DungeonChest, u32)> {
        let kind = kinds.kind(*self.chests.get(index)?)?;
        if self.id == GINGERBREAD_HOUSE {
            return Some((kind, gingerbread_house_pool(kind)?));
        }
        let rank = |variant: u32, of_kind: fn(DungeonChest) -> Option<u32>| {
            let lower = (self.chests.iter())
                .filter_map(|&b| kinds.kind(b).and_then(of_kind))
                .filter(|&v| v < variant)
                .count();
            1 + lower as u32
        };
        let numbered = match kind {
            DungeonChest::Normal(v) => DungeonChest::Normal(rank(v, |k| match k {
                DungeonChest::Normal(w) => Some(w),
                _ => None,
            })),
            DungeonChest::Sealed(v) => DungeonChest::Sealed(rank(v, |k| match k {
                DungeonChest::Sealed(w) => Some(w),
                _ => None,
            })),
            other => other,
        };
        Some((kind, chest_pool(self.id, numbered)?))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DungeonRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "WorldID")]
    world_id: Option<u32>,
    #[serde(rename = "SceneID", default)]
    scene_id: u32,
    #[serde(default = "three")]
    use_character_max_number: usize,
    #[serde(default)]
    new_mission_type: u32,
    #[serde(rename = "RewardID")]
    reward_id: Option<u32>,
    star_timer1: Option<u32>,
    star_timer2: Option<u32>,
    star_timer3: Option<u32>,
    #[serde(default)]
    need_player_level: u32,
    #[serde(rename = "DungeonID")]
    dungeon_id: Option<u32>,
    #[serde(rename = "ItemID")]
    item_id: Option<u32>,
    #[serde(default)]
    item_num: i64,
    #[serde(default)]
    is_can_sweep: bool,
    /// The table's own spelling.
    #[serde(rename = "DengeonQuestID")]
    dungeon_quest_id: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct QuestRow {
    #[serde(rename = "ID")]
    id: u32,
    dungeon_quest_group_info: Vec<QuestEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct QuestEntry {
    #[serde(default)]
    index: u32,
    #[serde(rename = "AchieveConditionID")]
    condition: u32,
}

/// An objective from its condition, which must be counted in `dungeon`.
fn objective(c: &Condition, dungeon: u32) -> Result<Objective> {
    let param = |i: usize| c.params.get(i).copied();
    if param(0) != Some(dungeon) {
        bail!(
            "objective {} is counted in {:?}, not {dungeon}",
            c.id,
            param(0)
        );
    }
    let of = || param(1).with_context(|| format!("objective {}: no second parameter", c.id));
    let goal = match EAchieveCondition::try_from(c.kind as i32) {
        Ok(EAchieveCondition::DungeonKillMonestType) => Goal::KillTagged(of()?),
        Ok(EAchieveCondition::DungeonKillMonest) => Goal::Kill(of()?),
        Ok(EAchieveCondition::OpenDungeonSpecialTypeTreasureBox) if of()? == DUNGEON_NORMAL => {
            Goal::OpenChests
        }
        Ok(EAchieveCondition::GetDungeonCoin) => Goal::Stars,
        _ => bail!(
            "objective {} (condition kind {}) is not built",
            c.id,
            c.kind
        ),
    };
    Ok(Objective {
        id: c.id,
        goal,
        target: c.count,
    })
}

/// Each DungeonQuest's conditions, in their Index order.
fn objective_lists(dir: &Path) -> Result<HashMap<u32, Vec<u32>>> {
    Ok(rows::<QuestRow>(dir, "Dungeon.json", "DungeonQuest")?
        .into_iter()
        .map(|mut q| {
            q.dungeon_quest_group_info.sort_by_key(|e| e.index);
            let ids = q.dungeon_quest_group_info.iter().map(|e| e.condition);
            (q.id, ids.collect())
        })
        .collect())
}

fn three() -> usize {
    3
}

/// A chest inside an Aberrant Field (EMissionType Dungeon), by what it pays.
///
/// The levels place chests whose ids (TreasureBox.json NewTreasureBoxRewardType) name the kind:
/// DungeonBoss the boss chest, DungeonSpecial the hidden chest, Activity the one an event's
/// ticket pays for, DungeonNormal one of the others: ...1VV in the open, ...2VV inside a sealed
/// chest (an event dungeon's say it by their level: `SEALED_EVENT_CHESTS`). The levels copy chest ids from
/// field to field, so a chest's own dungeon digits are not trusted: its pool follows the
/// dungeon the player is in (`chest_pool`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DungeonChest {
    Boss,
    Hidden,
    /// Back on every visit; opening it costs the dungeon's ItemID x ItemNum.
    Ticket,
    Normal(u32),
    Sealed(u32),
}

/// ETreasureBoxRewardType values.
const DUNGEON_NORMAL: u32 = 1;
const DUNGEON_BOSS: u32 = 2;
const ACTIVITY: u32 = 3;
const DUNGEON_SPECIAL: u32 = 4;

/// Every chest id that may stand in a dungeon, by kind.
#[derive(Debug, Default)]
pub struct DungeonChests(HashMap<u32, DungeonChest>);

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BoxRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_treasure_box_reward_type: u32,
}

impl DungeonChests {
    pub fn load(dir: &Path) -> Result<Self> {
        Ok(Self(
            rows::<BoxRow>(dir, "TreasureBox.json", "TreasureBox")?
                .into_iter()
                .filter_map(|r| Some((r.id, kind(r.id, r.new_treasure_box_reward_type)?)))
                .collect(),
        ))
    }

    pub fn kind(&self, box_id: u32) -> Option<DungeonChest> {
        self.0.get(&box_id).copied()
    }
}

/// A chest's kind from its id and reward type; None for other chests.
fn kind(box_id: u32, reward_type: u32) -> Option<DungeonChest> {
    match reward_type {
        DUNGEON_BOSS => Some(DungeonChest::Boss),
        DUNGEON_SPECIAL => Some(DungeonChest::Hidden),
        ACTIVITY => Some(DungeonChest::Ticket),
        DUNGEON_NORMAL if EVENT_CHESTS.contains(&box_id) => {
            let variant = box_id % 100;
            Some(if SEALED_EVENT_CHESTS.contains(&box_id) {
                DungeonChest::Sealed(variant)
            } else {
                DungeonChest::Normal(variant)
            })
        }
        // ... 1VV in the open, ... 2VV sealed (2 D 1VV in worlds 1-3, 5 11II 1VV in world 5).
        DUNGEON_NORMAL if box_id >= 10_000_000 => {
            let variant = box_id % 100;
            match box_id / 100 % 10 {
                1 => Some(DungeonChest::Normal(variant)),
                2 => Some(DungeonChest::Sealed(variant)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Snow Dome Gingerbread House, the Christmas dungeon.
pub const GINGERBREAD_HOUSE: u32 = 9_600_106;
/// The chests of the events' dungeons (96001DDVV, by dungeon and variant).
const EVENT_CHESTS: Range<u32> = 960_010_000..960_020_000;
/// Those that stand inside a sealed chest.
const SEALED_EVENT_CHESTS: [u32; 2] = [960_010_601, 960_010_602];

/// The reward pool a chest of the Gingerbread House pays (its pool 5040508 is for its
/// objectives).
fn gingerbread_house_pool(chest: DungeonChest) -> Option<u32> {
    match chest {
        DungeonChest::Sealed(_) => Some(5_040_504), // 10 Santa hats
        DungeonChest::Normal(_) => Some(5_040_505), // 3 to 5 Snowballs
        DungeonChest::Hidden => Some(5_040_506),    // the Snowdome Bell
        DungeonChest::Ticket => Some(5_040_507),    // 7 to 15 Santa hats
        DungeonChest::Boss => None,
    }
}

/// How many snowmen stand in the Gingerbread House to be broken, on every visit.
pub const SNOWMEN: u32 = 14;

/// The reward pool of a snowman's drop, by the GamePlayRewardReq rewardId the client asks for
/// it with.
pub fn snowman_drop(reward_id: u32) -> Option<u32> {
    match reward_id {
        1102 => Some(5_040_501), // 6,666 gold
        1103 => Some(5_040_502), // a Santa hat
        1104 => Some(5_040_503), // a Snowball
        _ => None,
    }
}

/// The reward pool an Aberrant Field's boss chest pays from the second time on (S is 7, V 1).
pub fn boss_again_pool(dungeon_id: u32) -> Option<u32> {
    Some(pool_family(dungeon_id)? + 71)
}

/// Where the pools of an Aberrant Field start: 30 W II 00 for a main world's (W11II), 3 5W II 00
/// for a season world's (5W11II).
fn pool_family(dungeon_id: u32) -> Option<u32> {
    let (world, index) = (dungeon_id / 10_000, dungeon_id % 100);
    let field = dungeon_id / 100 % 100 == 11 && matches!(world, 1..=9 | 51..=59);
    field.then_some(3_000_000 + world * 10_000 + index * 100)
}

/// The reward pool a chest pays in an Aberrant Field of a main world (dungeon W11II: world W,
/// index II) or of a season world (5W11II, W 1 for the Snowdome and 2 for Hot Pot: 5W is its W
/// here). The field's pools are 30 W II S V: S is 2 for the boss chest (with V 1), 5 for a chest
/// in the open and 6 for a sealed one (V is its variant). The hidden chest's pool is
/// 3000 + (W - 1) II, one specific item. None outside those fields, or for a variant no pool
/// digit can hold.
pub fn chest_pool(dungeon_id: u32, chest: DungeonChest) -> Option<u32> {
    let family = pool_family(dungeon_id)?;
    match chest {
        DungeonChest::Boss => Some(family + 21),
        DungeonChest::Hidden => {
            Some(3_000_000 + (dungeon_id / 10_000 - 1) * 100 + dungeon_id % 100)
        }
        DungeonChest::Ticket => None,
        DungeonChest::Normal(v) => (1..=9).contains(&v).then_some(family + 50 + v),
        DungeonChest::Sealed(v) => (1..=9).contains(&v).then_some(family + 60 + v),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StageRow {
    #[serde(rename = "ID")]
    id: u32,
    open: bool,
    pool: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FieldRow {
    #[serde(rename = "ID")]
    id: u32,
    chests: Vec<u32>,
    coins: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NpcRow {
    #[serde(rename = "ID")]
    id: u32,
    opening_time: Option<String>,
    closing_time: Option<String>,
    #[serde(default)]
    funcs: Vec<NpcFunction>,
}

#[derive(Deserialize)]
struct NpcFunction {
    #[serde(rename = "NewNPCFunction", default)]
    kind: u32,
    #[serde(rename = "SubMeterID", default)]
    target: u32,
}

/// NewNPCFunction: opens the dungeon SubMeterID.
const OPENS_DUNGEON: u32 = 21;

/// When each event's dungeon runs: while the NPC that opens it stands in the plaza.
fn events(dir: &Path, tz: i64) -> Result<HashMap<u32, Event>> {
    let mut events = HashMap::new();
    for npc in rows::<NpcRow>(dir, "NPC.json", "Info")? {
        let opened = npc.funcs.iter().filter(|f| f.kind == OPENS_DUNGEON);
        for dungeon in opened.map(|f| f.target) {
            let time = |text: &Option<String>| {
                let time = text.as_deref().and_then(|t| parse_time(t, tz));
                time.with_context(|| format!("NPC {}: no time for dungeon {dungeon}", npc.id))
            };
            let event = Event {
                opens: time(&npc.opening_time)?,
                closes: time(&npc.closing_time)?,
            };
            events.insert(dungeon, event);
        }
    }
    Ok(events)
}

/// `tz`: the server time zone the tables' times are in (seconds east of UTC).
pub fn load(dir: &Path, tz: i64) -> Result<HashMap<u32, Dungeon>> {
    let events = events(dir, tz)?;
    let stages: HashMap<u32, StageRow> = rows::<StageRow>(dir, "ResourceDungeons.json", "Stages")?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    let mut fields: HashMap<u32, FieldRow> =
        rows::<FieldRow>(dir, "AberrantFields.json", "Fields")?
            .into_iter()
            .map(|f| (f.id, f))
            .collect();
    let lists = objective_lists(dir)?;
    let wanted: HashSet<u32> = lists.values().flatten().copied().collect();
    let conditions = load_conditions(dir, &wanted)?;
    rows::<DungeonRow>(dir, "Dungeon.json", "Dungeon")?
        .into_iter()
        .map(|r| {
            let listed = r.dungeon_quest_id.and_then(|q| lists.get(&q));
            let objectives = (listed.into_iter().flatten())
                .map(|c| match conditions.get(c) {
                    Some(c) => objective(c, r.id),
                    None => bail!("dungeon {}: no condition {c}", r.id),
                })
                .collect::<Result<Vec<_>>>()?;
            let stage = stages.get(&r.id);
            let (chests, coins) = fields
                .remove(&r.id)
                .map_or((vec![], 0), |f| (f.chests, f.coins));
            let dungeon = Dungeon {
                id: r.id,
                world_id: r.world_id,
                scene_id: r.scene_id,
                max_chars: r.use_character_max_number,
                reward_id: r.reward_id,
                star_timers: [r.star_timer1, r.star_timer2, r.star_timer3]
                    .into_iter()
                    .flatten()
                    .collect(),
                mission: r.new_mission_type,
                need_level: r.need_player_level,
                previous: r.dungeon_id.filter(|&d| d != 0),
                cost: r
                    .item_id
                    .filter(|_| r.item_num > 0)
                    .map(|i| (i, r.item_num)),
                sweepable: r.is_can_sweep,
                final_box: stage.and_then(|s| s.pool),
                open: stage.is_none_or(|s| s.open),
                chests,
                coins,
                objectives,
                event: events.get(&r.id).copied(),
            };
            Ok((r.id, dungeon))
        })
        .collect()
}
