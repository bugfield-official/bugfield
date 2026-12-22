//! Characters that die and are revived. The client fights, lets them fall and revives them (after
//! a lost battle, say); the server tells the others.
//!
//!   CharacterDeadReq{character_id}   -> CharacterDeadRsp
//!   CharacterReviveReq{character_id} -> CharacterReviveRsp
//!     then UPDATE_CHARACTER_DEAD{the team slot, isDead} to the player and everyone who sees
//!     them. A character already so, or not in the team, is OK and no news; one the player
//!     lacks is BAD_REQ.
//!
//! Who is dead shows on every team the others are sent, so players who arrive later see it too.
//! It lasts until the player enters a scene or logs in again.

use std::collections::BTreeSet;

use super::{Ctx, HandlerResult, Refused, quests, scene};
use crate::ensure;
use crate::proto::{Status, pb, pb::SceneActionType};

/// Show who of a team is dead.
pub fn mark(fallen: &BTreeSet<u32>, team: &mut pb::SceneTeam) {
    for character in [&mut team.char1, &mut team.char2, &mut team.char3]
        .into_iter()
        .flatten()
    {
        character.is_dead = fallen.contains(&character.char_id);
    }
}

pub fn dead(ctx: &mut Ctx, req: pb::CharacterDeadReq) -> HandlerResult {
    check_owned(ctx, req.character_id)?;
    ctx.reply(&pb::CharacterDeadRsp {
        status: Status::Ok as i32,
    });
    if ctx.session.fallen.insert(req.character_id) {
        tell(ctx, req.character_id);
        quests::on(ctx, quests::Event::Fell);
    }
    Ok(())
}

pub fn revive(ctx: &mut Ctx, req: pb::CharacterReviveReq) -> HandlerResult {
    check_owned(ctx, req.character_id)?;
    ctx.reply(&pb::CharacterReviveRsp {
        status: Status::Ok as i32,
    });
    if ctx.session.fallen.remove(&req.character_id) {
        tell(ctx, req.character_id);
    }
    Ok(())
}

fn check_owned(ctx: &Ctx, character_id: u32) -> Result<(), Refused> {
    ensure!(
        ctx.player.character(character_id).is_some(),
        Status::BadReq,
        "character {character_id} is not the player's"
    );
    Ok(())
}

/// The character's team slot, if it has one, to everyone who sees the player.
fn tell(ctx: &mut Ctx, character_id: u32) {
    let slot = scene::team_slot(ctx, character_id, |_, _| {});
    if slot.is_some() {
        scene::announce(ctx, SceneActionType::UpdateCharacterDead, slot);
    }
}
