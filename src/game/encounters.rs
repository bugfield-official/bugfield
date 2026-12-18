//! Field encounters: battles that appear in the fields (BattleEncounter table), each ready
//! again its CD seconds after the player cleared it.
//!
//! Each time an encounter appears it carries a dropped chest or not: [battle]
//! encounter_chest_percent times in 100, decided when the client first asks about it (or at its
//! start) and kept until it is cleared; the client shows the chest on the encounter (boxId).
//!
//!   BattleEncounterInfoReq{encounter_ids} -> per id: state Close while it cools down, else
//!     no state (Start: it may appear) and the chest it carries (boxId: the dropped chest, or 0).
//!   BattleEncounterStateUpdateReq{encounter_id, battleState}, answered with the encounter's
//!   state:
//!     Start  -> {battleId, boxId}
//!     Finish -> {battleId, state Finish} and, if it carries one, a dropped chest
//!               (game::chests); the clear is saved (its cooldown starts, its next appearance
//!               decides its chest anew), gives the team its EXP (game::growth; the same as a
//!               field mission) and is counted for quests
//!     Fail / Close (lost, or walked out of its area) / Reset -> {battleId, state Close},
//!               nothing saved: it may appear again at once, with the same chest

use std::collections::HashMap;

use super::{Ctx, HandlerResult, chests, growth, quests, refuse};
use crate::gamedata::chests::DROP_BOX;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, BattleState};
use crate::store::EncounterRow;

/// Whether each encounter that appeared this session carries a chest, by encounter id.
#[derive(Debug, Default)]
pub struct Chests(HashMap<u32, bool>);

fn cooling(ctx: &Ctx, id: u32, now: i64) -> bool {
    let cd = i64::from(ctx.data().encounters.get(&id).copied().unwrap_or(0));
    ctx.player
        .encounters
        .get(&id)
        .is_some_and(|e| e.finished_at > 0 && now < e.finished_at + cd)
}

/// The chest an encounter carries this appearance (decided now if not yet): DROP_BOX or 0.
fn chest(ctx: &mut Ctx, id: u32) -> u32 {
    let percent = ctx.shared.settings.battle.encounter_chest_percent;
    let carries = *(ctx.session.encounter_chests.0)
        .entry(id)
        .or_insert_with(|| rand::random_range(0..100) < percent);
    if carries { DROP_BOX } else { 0 }
}

pub fn info(ctx: &mut Ctx, req: pb::BattleEncounterInfoReq) -> HandlerResult {
    let now = unix_now();
    let mut encounters = Vec::new();
    for &id in &req.encounter_ids {
        if !ctx.data().encounters.contains_key(&id) {
            continue;
        }
        let (state, box_id) = match cooling(ctx, id, now) {
            true => (BattleState::Close, 0),
            false => (BattleState::Start, chest(ctx, id)),
        };
        encounters.push(pb::BattleEncounterData {
            battle_id: id,
            state: state as i32,
            box_id,
        });
    }
    ctx.reply(&pb::BattleEncounterInfoRsp {
        status: Status::Ok as i32,
        encounters,
    });
    Ok(())
}

pub fn update(ctx: &mut Ctx, req: pb::BattleEncounterStateUpdateReq) -> HandlerResult {
    let id = req.encounter_id;
    if !ctx.data().encounters.contains_key(&id) {
        return refuse(Status::CfgNotFound, format!("no encounter {id}"));
    }
    let state = BattleState::try_from(req.battle_state).unwrap_or(BattleState::Start);
    let now = unix_now();
    if state == BattleState::Start && cooling(ctx, id, now) {
        return refuse(Status::BadReq, format!("encounter {id} is cooling down"));
    }
    let (shown, box_id, chest) = match state {
        BattleState::Start => (BattleState::Start, chest(ctx, id), None),
        BattleState::Finish => {
            let carried = chest(ctx, id) != 0;
            ctx.session.encounter_chests.0.remove(&id);
            ctx.player.put_encounter(
                EncounterRow {
                    encounter_id: id,
                    state: BattleState::Finish as i32,
                    finished_at: now,
                },
                &mut ctx.uow,
            );
            growth::battle_exp(ctx);
            let chest = match carried {
                true => Some(chests::drop_chest(ctx, chests::Holds::FieldDrop)?),
                false => None,
            };
            (BattleState::Finish, 0, chest)
        }
        _ => (BattleState::Close, 0, None),
    };
    ctx.reply(&pb::BattleEncounterStateUpdateRsp {
        status: Status::Ok as i32,
        encounter: Some(pb::BattleEncounterData {
            battle_id: id,
            state: shown as i32,
            box_id,
        }),
        dynamic_treasure_box_base_info: chest,
    });
    if state == BattleState::Finish {
        let scene = ctx.player.row.scene_id;
        quests::on(ctx, quests::Event::Encounter { id, scene });
    }
    Ok(())
}
