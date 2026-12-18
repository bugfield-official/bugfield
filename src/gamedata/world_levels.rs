//! World levels (Level.json WorldLevel): level 0 is every player's from the start; each higher
//! level opens once its goals (WorldLevelInfo: Achieve conditions) are met, in practice a
//! player level (PlayerLv) and the level's breakthrough battle (DungeonPass of dungeons
//! 950001-950005). A battle stands in the fields as its quest's flag (quests 900101-900105:
//! one DungeonPass condition, whose resource is the battle's flag, 15401-15405).

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::quests::{Condition, Quests, kind, load_conditions};
use super::rows;

#[derive(Debug, Default)]
pub struct WorldLevels(BTreeMap<u32, WorldLevel>);

#[derive(Debug, Default)]
pub struct WorldLevel {
    pub goals: Vec<Condition>,
    /// The quest that puts the level's breakthrough battle in the fields.
    pub battle_quest: Option<u32>,
}

impl WorldLevel {
    /// The player level the level asks for (its PlayerLv goal's target).
    pub fn player_level(&self) -> Option<u32> {
        (self.goals.iter())
            .find(|g| g.kind == kind::PLAYER_LV)
            .map(|g| g.count)
    }
}

#[derive(Deserialize)]
struct LevelRow {
    /// World level 0 has no Level.
    #[serde(rename = "Level", default)]
    level: u32,
    #[serde(rename = "WorldLevelInfo", default)]
    goals: Vec<GoalRow>,
}

#[derive(Deserialize)]
struct GoalRow {
    #[serde(rename = "AchieveID")]
    achieve_id: u32,
}

/// The quest whose condition with a field flag is clearing this dungeon.
fn battle_quest(quests: &Quests, dungeon: u32) -> Option<u32> {
    let clears = |c: &u32| {
        quests
            .conditions
            .get(c)
            .is_some_and(|c| c.kind == kind::DUNGEON_PASS && c.params.first() == Some(&dungeon))
    };
    (quests.quests.values())
        .filter(|q| {
            (q.sets.iter())
                .flat_map(|s| &s.flags)
                .any(|(c, _)| clears(c))
        })
        .map(|q| q.id)
        .min()
}

impl WorldLevels {
    pub fn load(dir: &Path, quests: &Quests) -> Result<Self> {
        let levels = rows::<LevelRow>(dir, "Level.json", "WorldLevel")?;
        let ids: HashSet<u32> = (levels.iter())
            .flat_map(|l| l.goals.iter().map(|g| g.achieve_id))
            .collect();
        let conditions = load_conditions(dir, &ids)?;
        Ok(Self(
            levels
                .into_iter()
                .map(|l| {
                    let goals: Vec<Condition> = (l.goals.iter())
                        .filter_map(|g| conditions.get(&g.achieve_id).cloned())
                        .collect();
                    let battle_quest = (goals.iter())
                        .find(|g| g.kind == kind::DUNGEON_PASS)
                        .and_then(|g| g.params.first())
                        .and_then(|&d| battle_quest(quests, d));
                    (
                        l.level,
                        WorldLevel {
                            goals,
                            battle_quest,
                        },
                    )
                })
                .collect(),
        ))
    }

    /// A world level; None for a level the table does not hold.
    pub fn get(&self, level: u32) -> Option<&WorldLevel> {
        self.0.get(&level)
    }

    /// The goals that open a world level; None for a level the table does not hold.
    pub fn goals(&self, level: u32) -> Option<&[Condition]> {
        self.get(level).map(|l| l.goals.as_slice())
    }

    /// Every world level, in level order.
    pub fn all(&self) -> impl Iterator<Item = &WorldLevel> {
        self.0.values()
    }

    /// Every world level's goals, in level order.
    pub fn all_goals(&self) -> impl Iterator<Item = &Condition> {
        self.all().flat_map(|l| &l.goals)
    }
}
