//! Intimacy.json: what the intimacy between two friends opens.
//!
//!   IntimacyStage   each level and the intimacy it takes (IntimacyConditionValue; none: 0)
//!   IntimacyLabel   the friend tags: ID and the level that opens it (IntimacyLevel). One with a
//!                   picture (IconID) is also a background of the friend's card.
//!
//! GlobalConfig IntimacyLevelUnLockTag: the level that opens tags and backgrounds at all (2).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::items::Items;
use super::rows;

/// The shipped level that opens tags, if GlobalConfig lacks it.
const TAG_LEVEL: u32 = 2;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StageRow {
    intimacy_level: u32,
    #[serde(default)]
    intimacy_condition_value: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LabelRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    intimacy_level: u32,
    #[serde(rename = "IconID", default)]
    icon_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    /// The intimacy it takes.
    pub needs: u32,
    /// Whether it is a card background too.
    pub background: bool,
}

#[derive(Debug, Default)]
pub struct Intimacy {
    pub tags: HashMap<u32, Tag>,
}

impl Intimacy {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let stages = rows::<StageRow>(dir, "Intimacy.json", "IntimacyStage")?;
        let opens = (items.global_number("IntimacyLevelUnLockTag"))
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(TAG_LEVEL);
        let tags = rows::<LabelRow>(dir, "Intimacy.json", "IntimacyLabel")?
            .into_iter()
            .map(|r| {
                let level = r.intimacy_level.max(opens);
                let needs = (stages.iter())
                    .find(|s| s.intimacy_level == level)
                    .map_or(u32::MAX, |s| s.intimacy_condition_value);
                let background = r.icon_id != 0;
                (r.id, Tag { needs, background })
            })
            .collect();
        Ok(Self { tags })
    }
}
