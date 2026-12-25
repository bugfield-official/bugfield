//! World puzzles: the client plays them and tells the server how they went; the player's won
//! ones are kept. The tables call them riddles.
//!
//!   RiddleStateUpdateReq{riddle_id} (Start) -> {riddleData: the puzzle, isWin if it was won
//!     before}: it starts, or starts over. It ends as the client says, or when the player leaves
//!     the field.
//!   RiddleStateUpdateReq{riddle_id, Finish, is_win} -> {riddleData: isWin, state Finish,
//!     dynamicTreasureBoxBaseInfo: the chest, as a challenge's (game::challenge): a first win's
//!     reward; a repeat's the field's gold, none past the day's chests}.
//!   RiddleStateUpdateReq{riddle_id, Finish} without a win, or {riddle_id, Fail | Reset |
//!     Close} -> {riddleData: isWin if it was won before, the state asked}: it ends, nothing is
//!     kept.
//!   Refused: a puzzle no field's area holds CFG_NOT_FOUND; one of another field BAD_REQ; a
//!   start while another puzzle runs RiddleNotEnd; an end of a puzzle not started (or another
//!   one's) RiddleNotStart.
//!
//! Every won puzzle is in every scene's data (SceneData.riddles). A won puzzle counts for its
//! field's exploration (game::explore) and its area's missions (game::areas): a first win moves
//! them. Every win, repeats too, counts for the goals of puzzles won (game::atlas,
//! game::achieve) and the event quest asking for one.
//!
//! Records: Challenges, kind WON, id = the puzzle, data = RiddleData. An imported account's came
//! in its scenes' data: `owed` moves them here at login.

use std::collections::BTreeSet;

use super::{Ctx, HandlerResult, PlayerState, areas, challenge, quests, refuse, scene};
use crate::ensure;
use crate::gamedata::GameData;
use crate::log;
use crate::proto::pb::{self, BattleState};
use crate::proto::{Message, Status};
use crate::store::System;

/// Challenges record kind of a won puzzle.
const WON: i64 = 1;

/// The puzzles the player has won.
pub fn won(p: &PlayerState) -> Vec<u32> {
    (p.record_ids(System::Challenges, WON).into_iter())
        .map(|id| id as u32)
        .collect()
}

/// Whether the player has won the puzzle.
pub fn has(p: &PlayerState, id: u32) -> bool {
    p.record::<pb::RiddleData>(System::Challenges, WON, id.into())
        .is_some()
}

/// The field a puzzle is in: its area's.
fn field_of(data: &GameData, id: u32) -> Option<u32> {
    areas::scene_of(data, data.area_missions.area_of_puzzle(id)?)
}

/// How many of these puzzles are in the field.
pub fn in_field(data: &GameData, puzzles: &[u32], scene: u32) -> usize {
    (puzzles.iter())
        .filter(|id| field_of(data, **id) == Some(scene))
        .count()
}

/// Every won puzzle, as a scene's data lists them.
pub fn scene_list(p: &PlayerState) -> Vec<pb::RiddleData> {
    p.records(System::Challenges, WON)
}

fn keep(ctx: &mut Ctx, id: u32) {
    let won = pb::RiddleData {
        riddle_id: id,
        is_win: true,
        ..Default::default()
    };
    ctx.player
        .put_record(System::Challenges, WON, id.into(), &won, &mut ctx.uow);
}

fn reply(
    ctx: &mut Ctx,
    id: u32,
    state: BattleState,
    chest: Option<pb::DynamicTreasureBoxBaseData>,
) {
    ctx.reply(&pb::RiddleStateUpdateRsp {
        status: Status::Ok as i32,
        riddle_data: Some(pb::RiddleData {
            riddle_id: id,
            is_win: has(ctx.player, id),
            state: state as i32,
        }),
        dynamic_treasure_box_base_info: chest,
    });
}

pub fn state_update(ctx: &mut Ctx, req: pb::RiddleStateUpdateReq) -> HandlerResult {
    let id = req.riddle_id;
    let Some(field) = field_of(ctx.data(), id) else {
        return refuse(Status::CfgNotFound, format!("no puzzle {id}"));
    };
    let here = ctx.player.row.scene_id;
    ensure!(
        field == here,
        Status::BadReq,
        "puzzle {id} is in field {field}, the player in {here}"
    );
    let state = BattleState::try_from(req.battle_state).unwrap_or(BattleState::Close);
    if state == BattleState::Start {
        let running = ctx.session.puzzle;
        ensure!(
            running.is_none_or(|r| r == id),
            Status::RiddleNotEnd,
            "puzzle {id} started, {running:?} running"
        );
        ctx.session.puzzle = Some(id);
        reply(ctx, id, state, None);
        return Ok(());
    }
    ensure!(
        ctx.session.puzzle == Some(id),
        Status::RiddleNotStart,
        "puzzle {id} ended, {:?} running",
        ctx.session.puzzle
    );
    ctx.session.puzzle = None;
    if state == BattleState::Finish && req.is_win {
        return win(ctx, id, field);
    }
    reply(ctx, id, state, None);
    Ok(())
}

/// A won puzzle: kept, its chest dropped, and what counts it moved.
fn win(ctx: &mut Ctx, id: u32, field: u32) -> HandlerResult {
    let first = !has(ctx.player, id);
    let chest = challenge::chest(ctx, first)?;
    if first {
        keep(ctx, id);
    }
    reply(ctx, id, BattleState::Finish, chest);
    log!(
        ctx.shared.log,
        "puzzle-won",
        player = ctx.player.id(),
        puzzle = id,
        first = first,
        chest = chest.is_some()
    );
    if first {
        // The field's exploration count.
        scene::update_data(ctx, field, |_| {});
    }
    quests::on(ctx, quests::Event::Puzzle);
    Ok(())
}

/// Puzzles won before they were recorded on their own: an imported account's, in its scenes'
/// data. Moved into the records and taken out of the scenes.
pub fn owed(ctx: &mut Ctx) {
    let mut found = BTreeSet::new();
    let mut rows = Vec::new();
    for row in ctx.player.scenes.values() {
        let Ok(mut d) = pb::SceneData::decode(row.data.as_slice()) else {
            continue;
        };
        if d.riddles.is_empty() {
            continue;
        }
        found.extend(
            d.riddles
                .drain(..)
                .filter(|r| r.is_win)
                .map(|r| r.riddle_id),
        );
        let mut row = row.clone();
        row.data = d.encode_to_vec();
        rows.push(row);
    }
    for row in rows {
        ctx.player.put_scene(row, &mut ctx.uow);
    }
    for id in found {
        if !has(ctx.player, id) {
            keep(ctx, id);
        }
    }
}
