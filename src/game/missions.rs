//! Field missions (flag battles: fights, scenic spots, defences placed in a field).
//!
//!   FlagBattleStateUpdateReq{battle_id, battle_state, mission_type}
//!     Start  -> FlagBattleStateUpdateRsp{battle_data{battleId}}
//!     Finish -> the mission saved in the scene's data (state Finish, finishTimes + 1, the
//!               type), the team's EXP (game::growth), counted for quests, and a dropped
//!               chest (game::chests): battle_data{battleId, state Finish, type} +
//!               dynamicTreasureBoxBaseInfo.
//!     other  -> the state echoed, nothing saved.
//!
//! A scenic spot (mission type ScenicSpot) is opened with its Start alone: the client pauses its
//! reward tips, sends it and plays the spot (ScenicSpotsSystem.OpenScenicSpot), never a Finish.
//! The first time, it is discovered: saved finished (state Finish, finished once), counted for
//! quests (a mission finished: the waterwheel's story step; a scenic spot: the Atlas and area
//! terminals), and its first reward given (gamedata::scenic: four photos, into the bag; each
//! counts as collected once its book is found, game::collection).
//! The reply echoes the request, as for any Start.

use super::{Ctx, HandlerResult, chests, collection, growth, inventory, quests, rolls, scene};
use crate::log;
use crate::proto::{Status, pb};

pub fn update(ctx: &mut Ctx, req: pb::FlagBattleStateUpdateReq) -> HandlerResult {
    let mut data = pb::FlagBattleData {
        battle_id: req.battle_id,
        state: req.battle_state,
        r#type: req.mission_type,
        ..Default::default()
    };
    if req.mission_type == pb::EMissionType::ScenicSpot as i32 {
        let first = discover(ctx, req.battle_id);
        ctx.reply(&pb::FlagBattleStateUpdateRsp {
            status: Status::Ok as i32,
            battle_data: Some(data),
            dynamic_treasure_box_base_info: None,
        });
        if first {
            reward_scenic(ctx, req.battle_id)?;
            quests::on(ctx, quests::Event::Mission(req.battle_id));
            quests::on(ctx, quests::Event::Scenic);
        }
        return Ok(());
    }
    let finished = req.battle_state == pb::BattleState::Finish as i32;
    let mut chest = None;
    if finished {
        let scene_id = ctx.player.row.scene_id;
        scene::update_data(ctx, scene_id, |s| {
            match s.flags.iter_mut().find(|f| f.battle_id == req.battle_id) {
                Some(f) => {
                    f.state = data.state;
                    f.r#type = data.r#type;
                    f.finish_times += 1;
                }
                None => s.flags.push(pb::FlagBattleData {
                    finish_times: 1,
                    ..data
                }),
            }
        });
        data.finish_times = 0; // The reply carries only id, state and type
        growth::battle_exp(ctx);
        chest = Some(chests::drop_chest(ctx, chests::Holds::FieldDrop)?);
    }
    ctx.reply(&pb::FlagBattleStateUpdateRsp {
        status: Status::Ok as i32,
        battle_data: Some(data),
        dynamic_treasure_box_base_info: chest,
    });
    if finished {
        quests::on(ctx, quests::Event::Mission(req.battle_id));
    }
    Ok(())
}

/// A scenic spot opened: saved as discovered the first time. Returns whether it was the first.
fn discover(ctx: &mut Ctx, id: u32) -> bool {
    let scene_id = ctx.player.row.scene_id;
    let mut first = false;
    scene::update_data(ctx, scene_id, |s| {
        let found = s.flags.iter_mut().find(|f| f.battle_id == id);
        if found.as_ref().is_some_and(|f| f.finish_times > 0) {
            return;
        }
        first = true;
        let discovered = pb::FlagBattleData {
            battle_id: id,
            state: pb::BattleState::Finish as i32,
            r#type: pb::EMissionType::ScenicSpot as i32,
            finish_times: 1,
            ..Default::default()
        };
        match found {
            Some(f) => *f = discovered,
            None => s.flags.push(discovered),
        }
    });
    if first {
        log!(
            ctx.shared.log,
            "scenic-discovered",
            player = ctx.player.id(),
            scene = scene_id,
            scenic = id
        );
    }
    first
}

/// A scenic spot's first reward: its photos, into the bag; one whose book was found already
/// counts as collected at once.
fn reward_scenic(ctx: &mut Ctx, id: u32) -> HandlerResult {
    let Some(reward) = ctx.data().scenic.first_reward(id) else {
        return Ok(());
    };
    let gains = rolls::reward(ctx, reward);
    inventory::grant(ctx, &gains)?;
    for &(item, _) in &gains {
        collection::photo_cleared(ctx, item)?;
    }
    Ok(())
}
