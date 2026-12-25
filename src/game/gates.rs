//! What a quest keeps shut from a player (gamedata::gates): fields, event maps and the entrances
//! of dungeons their quests lead to.
//!
//!   ChangeSceneChannelReq into a shut field, by the map or to a player who is there:
//!     SCENE_NOT_UNLOCK (game::scene).
//!   SceneData.flagIds lists a quest's entrance once the quest shows it (game::quests); before
//!     that it cannot be found for the handbook (BAD_REQ), and DungeonEnterReq for its dungeon is
//!     DUNGEON_UNLOCK.

use super::{Ctx, HandlerResult, PlayerState, quests};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::gates::Gate;
use crate::proto::Status;
use crate::proto::pb::QuestStatus;

/// Whether a gate is open for the player; what has none always is.
fn open(p: &PlayerState, gate: Option<&Gate>) -> bool {
    gate.is_none_or(|g| {
        let state = quests::quest(p, g.quest).map(|q| q.status());
        g.is_open(state.unwrap_or(QuestStatus::Locked))
    })
}

pub fn field_open(p: &PlayerState, data: &GameData, scene: u32) -> bool {
    open(p, data.gates.fields.get(&scene))
}

pub fn entrance_open(p: &PlayerState, data: &GameData, flag: u32) -> bool {
    open(p, data.gates.entrances.get(&flag))
}

pub fn check_dungeon(ctx: &Ctx, dungeon: u32) -> HandlerResult {
    let gate = ctx.data().gates.dungeons.get(&dungeon);
    ensure!(
        open(ctx.player, gate),
        Status::DungeonUnlock,
        "dungeon {dungeon} is not shown at this state of quest {}",
        gate.map_or(0, |g| g.quest)
    );
    Ok(())
}
