//! Monsters (Monster.json MonsterCharacterData): what kind each is (NewTag: EMonsterTag Normal,
//! Elite, Boss, Special), which Aberrant Field objectives count monsters by.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Debug, Default)]
pub struct Monsters(HashMap<u32, u32>);

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MonsterRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_tag: u32,
}

impl Monsters {
    pub fn load(dir: &Path) -> Result<Self> {
        Ok(Self(
            rows::<MonsterRow>(dir, "Monster.json", "MonsterCharacterData")?
                .into_iter()
                .map(|m| (m.id, m.new_tag))
                .collect(),
        ))
    }

    /// A monster's EMonsterTag; None for a monster the table does not hold.
    pub fn tag(&self, monster_id: u32) -> Option<u32> {
        self.0.get(&monster_id).copied()
    }
}
