//! Field encounters (BattleEncounter table): each encounter's cooldown after it is cleared.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EncounterRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "CD", default)]
    cd: u32,
}

/// Encounter id -> seconds until a cleared encounter is ready again (CD: 600 for all but one).
pub fn load(dir: &Path) -> Result<HashMap<u32, u32>> {
    Ok(
        rows::<EncounterRow>(dir, "BattleEncounter.json", "BattleEncounter")?
            .into_iter()
            .map(|r| (r.id, r.cd))
            .collect(),
    )
}
