//! Where a player stands on entering a scene without a spot of their own, and where a team
//! stands when it enters a dungeon level.
//!
//! Units are the protocol's: centimetres, and rotation in hundredths of a degree around y.
//!
//! Scenes (a field from the map, the plaza, an event map): the scene's own spawn point,
//! SceneSpawns.json (the leader point of each scene file's 角色/出生点), sent as the player's
//! team.char1 Pos/Rot. The plaza's point is set by hand, because the file's puts the player in
//! the wrong place. Logins that are not a quick return start there too (game::player). A
//! player's first entry into a scene with a first arrival (FirstArrivals, same tool: the plaza,
//! on the street north of the café where the initial quest's guide path begins) puts them
//! there instead.
//!
//! Dungeon levels: the leader at the level's spawn point (DungeonSpawns, the same tool: each
//! level file's 角色/出生点), the two supports behind it, in DungeonEnterRsp (SceneTeam Pos/Rot).
//! That is also where the client's Unstuck puts a player inside a dungeon (levels have no
//! teleport points, so it falls back to the scene's 出生点). The formation is the levels' own
//! BornManager (队长 / 队员1 / 队员2: supports 200 behind and 175 to either side of the leader).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;
use crate::store::Vec3;

/// A place to stand: position and rotation.
pub type Spot = (Vec3, Vec3);

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SceneSpawnRow {
    #[serde(rename = "SceneID")]
    scene_id: u32,
    x: i32,
    y: i32,
    z: i32,
    yaw: i32,
}

/// Each scene's spawn point, by scene id: a dungeon level's is its team leader's.
pub fn scene_spawns(dir: &Path) -> Result<HashMap<u32, Spot>> {
    let mut all = spots(dir, "SceneSpawns")?;
    all.extend(spots(dir, "DungeonSpawns")?);
    Ok(all)
}

/// Where a player's first entry into a scene puts them, for the scenes that have such a spot.
pub fn first_arrivals(dir: &Path) -> Result<HashMap<u32, Spot>> {
    spots(dir, "FirstArrivals")
}

fn spots(dir: &Path, table: &str) -> Result<HashMap<u32, Spot>> {
    Ok(rows::<SceneSpawnRow>(dir, "SceneSpawns.json", table)?
        .into_iter()
        .map(|r| (r.scene_id, ((r.x, r.y, r.z), (0, r.yaw, 0))))
        .collect())
}

/// Behind the leader and to either side (cm), in the order of the team's support slots.
const BEHIND: f64 = 200.0;
const SIDE: f64 = 175.0;

/// The position and rotation of each team slot (leader, then the two supports) for a team led
/// from `spot`.
pub fn team_spawn((lead, (_, yaw, _)): Spot) -> [Spot; 3] {
    let rad = (f64::from(yaw) / 100.0).to_radians();
    let (fwd, right) = ((rad.sin(), rad.cos()), (rad.cos(), -rad.sin()));
    let at = |side: f64| {
        let dx = side * right.0 - BEHIND * fwd.0;
        let dz = side * right.1 - BEHIND * fwd.1;
        (
            lead.0 + dx.round() as i32,
            lead.1,
            lead.2 + dz.round() as i32,
        )
    };
    let rot = (0, yaw, 0);
    [(lead, rot), (at(-SIDE), rot), (at(SIDE), rot)]
}
