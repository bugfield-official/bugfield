//! What a scene's exploration counts (Scene.json SceneProgress, through Scene.ProgressID): per
//! kind (EUISceneProgressType) how many there are to find. A kind listed without a Total counts
//! nothing (scene 1's battles). The map shows done / the sum of the totals (game::explore).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

/// The kinds (EUISceneProgressType), as the client numbers them.
pub mod kind {
    pub const SCENIC_SPOT: u32 = 0;
    pub const COLLECT_ITEM: u32 = 1;
    pub const NORMAL_BATTLE: u32 = 2;
    pub const COLLECT_CRYSTAL: u32 = 3;
    pub const COLLECT_PHOTO: u32 = 4;
    pub const COLLECT_DATA: u32 = 5;
    pub const COLLECT_FILE: u32 = 6;
    pub const COLLECT_BOOK: u32 = 7;
    pub const COLLECT_TAPE: u32 = 8;
    pub const COLLECT_PORTAL: u32 = 9;
    pub const WEAPON_BATTLE: u32 = 10;
    pub const GUIDE_BATTLE: u32 = 11;
    pub const AREA_SETTING: u32 = 12;
    pub const COLLECTION_PHOTO_ITEM: u32 = 13;
    pub const CHALLENGE: u32 = 14;
    pub const RIDDLE: u32 = 15;
}

/// Per scene: (kind, total) for every kind with a total.
#[derive(Debug, Default, Clone)]
pub struct SceneProgress {
    pub totals: HashMap<u32, Vec<(u32, u32)>>,
}

impl SceneProgress {
    /// The scene's kinds and totals; empty for a scene that counts nothing.
    pub fn of(&self, scene: u32) -> &[(u32, u32)] {
        self.totals.get(&scene).map_or(&[], Vec::as_slice)
    }

    /// Everything there is to find in the scene.
    pub fn total(&self, scene: u32) -> u32 {
        self.of(scene).iter().map(|(_, t)| t).sum()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SceneRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ProgressID", default)]
    progress_id: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProgressRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    scene_progress_info: Vec<InfoRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InfoRow {
    #[serde(default)]
    new_progress_type: u32,
    #[serde(default)]
    total: u32,
}

pub fn load(dir: &Path) -> Result<SceneProgress> {
    let progress: HashMap<u32, Vec<(u32, u32)>> =
        rows::<ProgressRow>(dir, "Scene.json", "SceneProgress")?
            .into_iter()
            .map(|r| {
                let kinds = (r.scene_progress_info.into_iter())
                    .filter(|i| i.total > 0)
                    .map(|i| (i.new_progress_type, i.total))
                    .collect();
                (r.id, kinds)
            })
            .collect();
    let totals = rows::<SceneRow>(dir, "Scene.json", "Scene")?
        .into_iter()
        .filter_map(|s| Some((s.id, progress.get(&s.progress_id?)?.clone())))
        .collect();
    Ok(SceneProgress { totals })
}
