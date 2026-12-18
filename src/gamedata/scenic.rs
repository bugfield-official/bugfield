//! Scenic spots (Scenic.json): what a scenic spot gives the first time it is opened
//! (FirstRewardID: its four photos). A spot's id is its field mission's (Flag.json's
//! RelationID, the battle id the client sends).
//!
//! Each spot has a field flag, open for good whether the spot was opened or not: the client
//! shows a spot only while its flag is in the scene's flagIds. The flag is the spot's
//! number in its scene, scene x 10000 + n (spot 1002 -> 10002, 1001003 -> 10010003).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Debug, Default)]
pub struct ScenicSpots {
    first_reward: HashMap<u32, u32>,
    /// Scene -> its spots' flags.
    flags: HashMap<u32, Vec<u32>>,
}

impl ScenicSpots {
    pub fn load(dir: &Path) -> Result<Self> {
        let rows = rows::<Row>(dir, "Scenic.json", "Scenic")?;
        let first_reward = rows
            .iter()
            .filter(|r| r.first_reward_id != 0)
            .map(|r| (r.id, r.first_reward_id))
            .collect();
        let mut flags: HashMap<u32, Vec<u32>> = HashMap::new();
        for r in &rows {
            let (scene, n) = (r.id / 1000, r.id % 1000);
            flags.entry(scene).or_default().push(scene * 10000 + n);
        }
        for f in flags.values_mut() {
            f.sort_unstable();
        }
        Ok(Self {
            first_reward,
            flags,
        })
    }

    /// The flags of a scene's scenic spots (always open).
    pub fn flags(&self, scene_id: u32) -> &[u32] {
        self.flags.get(&scene_id).map_or(&[], Vec::as_slice)
    }

    /// The reward a scenic spot gives the first time it is opened.
    pub fn first_reward(&self, id: u32) -> Option<u32> {
        self.first_reward.get(&id).copied()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Row {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "FirstRewardID", default)]
    first_reward_id: u32,
}
