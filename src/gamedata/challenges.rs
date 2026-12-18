//! Field challenges (Challenge.json Challenge): each a timed run at a spot of a field (SceneID;
//! the asset's folder names its kind, EChallengeType), measured against three limits: within
//! StarTimer1 seconds one star, within StarTimer2 two, within StarTimer3 three. A first finish
//! and a repeat both drop a chest (NewGainRewardType, NewRepeatGainRewardType: TreasureBox), each
//! a puzzle chest (TreasureBox RiddleTreasureBox):
//!   first finish  FIRST_CHEST_BOX holding FIRST_REWARD: 175 player EXP and 10 Starstones, at
//!                 any level (reward pool 1014010; its twin 1015010 is the same);
//!   repeat        REPEAT_CHEST_BOX holding the gold of the field's drop pool.
//! Repeats of challenges and puzzles drop RiddleTreasureLimitCountEveryDay (10) chests a day
//! between them; after that none (the limit's pool, RiddleTreasureLimitRewardPoolID 3, is in no
//! table).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::items::Items;
use super::rows;

/// The chest a challenge's first finish drops.
pub const FIRST_CHEST_BOX: u32 = 1002;
/// The chest a repeated challenge or puzzle drops.
pub const REPEAT_CHEST_BOX: u32 = 2002;
/// What a first finish's chest holds (a RewardPool).
pub const FIRST_REWARD: u32 = 1_014_010;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ChallengeRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "SceneID", default)]
    scene_id: u32,
    #[serde(default)]
    star_timer1: u32,
    #[serde(default)]
    star_timer2: u32,
    #[serde(default)]
    star_timer3: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Challenge {
    pub id: u32,
    /// The field it is run in (none: a challenge no field has).
    pub scene: Option<u32>,
    /// The times (ms) within which a run earns one, two and three stars.
    pub star_ms: [u32; 3],
}

impl Challenge {
    /// The stars a run of `ms` earns: one for each limit it is within.
    pub fn stars(&self, ms: u32) -> u32 {
        self.star_ms.iter().filter(|&&limit| ms <= limit).count() as u32
    }
}

#[derive(Debug, Default)]
pub struct Challenges {
    by_id: HashMap<u32, Challenge>,
    /// How many chests challenges and puzzles drop a day, between them.
    pub chests_a_day: i64,
}

impl Challenges {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let by_id = rows::<ChallengeRow>(dir, "Challenge.json", "Challenge")?
            .into_iter()
            .map(|r| {
                let challenge = Challenge {
                    id: r.id,
                    scene: (r.scene_id != 0).then_some(r.scene_id),
                    star_ms: [r.star_timer1, r.star_timer2, r.star_timer3].map(|s| s * 1000),
                };
                (r.id, challenge)
            })
            .collect();
        Ok(Self {
            by_id,
            chests_a_day: items
                .global_number("RiddleTreasureLimitCountEveryDay")
                .unwrap_or(10),
        })
    }

    pub fn get(&self, id: u32) -> Option<&Challenge> {
        self.by_id.get(&id)
    }

    /// The field a challenge is run in, if it has one.
    pub fn scene_of(&self, id: u32) -> Option<u32> {
        self.get(id).and_then(|c| c.scene)
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}
