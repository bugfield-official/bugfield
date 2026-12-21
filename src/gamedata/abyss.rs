//! The abyss (Abyss table): seasons of ranked dungeons and their goals.
//!
//! A season (dated, or the permanent one without dates) has a stage list of dungeons (some
//! for two teams, one a challenge) and goals (SeasonAchieve: an Achieve condition and a
//! reward each): clear N stages (AbyssStageClear), all stages within a total time
//! (AbyssTime, Param = ms), a dungeon (DungeonPass), or N stars (AbyssStar).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::quests::{Condition, load_conditions};
use super::rows;
use super::shop::parse_time;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    pub dungeon: u32,
    pub double_team: bool,
    pub challenge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub condition: u32,
    pub reward: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Season {
    pub id: u32,
    /// Unix seconds; None for the permanent season.
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// UnlockDungeonID: the permanent season's last stage, cleared before a dated one opens.
    pub unlock: Option<u32>,
    pub stages: Vec<Stage>,
    pub goals: Vec<Goal>,
}

impl Season {
    pub fn stage(&self, dungeon: u32) -> Option<&Stage> {
        self.stages.iter().find(|s| s.dungeon == dungeon)
    }

    pub fn open_at(&self, now: i64) -> bool {
        self.start.is_none_or(|s| s <= now) && self.end.is_none_or(|e| now <= e)
    }
}

#[derive(Debug, Default)]
pub struct Abyss {
    pub seasons: HashMap<u32, Season>,
    /// The goals' conditions (Achieve rows).
    pub conditions: HashMap<u32, Condition>,
}

impl Abyss {
    /// The open dated season at `now`, if any.
    pub fn current(&self, now: i64) -> Option<&Season> {
        self.seasons
            .values()
            .filter(|s| s.start.is_some() && s.open_at(now))
            .max_by_key(|s| s.start)
    }

    /// The dated season that started last: its rankings are shown until the next one starts.
    pub fn ranked(&self, now: i64) -> Option<&Season> {
        self.seasons
            .values()
            .filter(|s| s.start.is_some_and(|start| start <= now))
            .max_by_key(|s| s.start)
    }

    /// The open season (dated or permanent) whose stages include this dungeon.
    pub fn season_of(&self, dungeon: u32, now: i64) -> Option<&Season> {
        self.seasons
            .values()
            .filter(|s| s.open_at(now) && s.stage(dungeon).is_some())
            .max_by_key(|s| s.start)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SeasonRow {
    #[serde(rename = "ID")]
    id: u32,
    start_time: Option<String>,
    end_time: Option<String>,
    #[serde(rename = "UnlockDungeonID")]
    unlock: Option<u32>,
    #[serde(default)]
    season_stage: u32,
    #[serde(default)]
    season_achieve: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StageRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    abyss_stage_group_info: Vec<StageGroup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StageGroup {
    #[serde(rename = "DungeonID", default)]
    dungeon_id: u32,
    #[serde(default)]
    is_double_team: bool,
    #[serde(default)]
    is_challenge_dungeon: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GoalRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    season_achieve_group_info: Vec<GoalGroup>,
}

#[derive(Deserialize)]
struct GoalGroup {
    #[serde(rename = "AchieveID", default)]
    achieve_id: u32,
    #[serde(rename = "RewardID", default)]
    reward_id: u32,
}

impl Abyss {
    /// `tz`: the server time zone (seconds east of UTC) the dates are in.
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let stages: HashMap<u32, Vec<Stage>> = rows::<StageRow>(dir, "Abyss.json", "AbyssStage")?
            .into_iter()
            .map(|r| {
                let list = r
                    .abyss_stage_group_info
                    .into_iter()
                    .map(|g| Stage {
                        dungeon: g.dungeon_id,
                        double_team: g.is_double_team,
                        challenge: g.is_challenge_dungeon,
                    })
                    .collect();
                (r.id, list)
            })
            .collect();
        let goals: HashMap<u32, Vec<Goal>> = rows::<GoalRow>(dir, "Abyss.json", "SeasonAchieve")?
            .into_iter()
            .map(|r| {
                let list = r
                    .season_achieve_group_info
                    .into_iter()
                    .map(|g| Goal {
                        condition: g.achieve_id,
                        reward: g.reward_id,
                    })
                    .collect();
                (r.id, list)
            })
            .collect();
        let seasons: HashMap<u32, Season> = rows::<SeasonRow>(dir, "Abyss.json", "AbyssSeason")?
            .into_iter()
            .map(|r| {
                let season = Season {
                    id: r.id,
                    start: r.start_time.as_deref().and_then(|t| parse_time(t, tz)),
                    end: r.end_time.as_deref().and_then(|t| parse_time(t, tz)),
                    unlock: r.unlock,
                    stages: stages.get(&r.season_stage).cloned().unwrap_or_default(),
                    goals: goals.get(&r.season_achieve).cloned().unwrap_or_default(),
                };
                (r.id, season)
            })
            .collect();
        let ids: HashSet<u32> = seasons
            .values()
            .flat_map(|s: &Season| s.goals.iter().map(|g| g.condition))
            .collect();
        let conditions = load_conditions(dir, &ids)?;
        Ok(Self {
            seasons,
            conditions,
        })
    }
}
