//! The wishing trees' boxes (祈愿树; gamedata::bless_trees): Wish Stones (or an event's
//! currency) open a tree's boxes one by one, each giving its reward.
//!
//!   BlessTreeReq{defId}  -> {defId, tress: the boxes the player opened in that tree} (an empty
//!     request OK; a tree the player never opened a box in: none).
//!   BlessTreeUnlockReq{defId, treeId: a box} -> {defId, treeId, rewards}: the box's cost spent,
//!     its reward given (PackNotice after). Refused, nothing changed:
//!       no such tree or box                 CFG_NOT_FOUND
//!       the box opened already               PLAYER_BLESS_TREE_EXIST
//!       the box it needs not opened yet      PLAYER_BLESS_NEED_NODE
//!       not enough of its cost               ITEM_NOT_ENOUGH
//!       the tree not running now             CFG_NOT_FOUND
//!   Login: BlessTreeNotice{tress: every tree the player opened boxes in, closed ones too} after
//!     the event notices (between ActivityQuestData and the gift count).
//!
//! Records BlessTrees, kind 0, id = the tree: PlayerBlessTreeInfo, boxes in opening order.

use std::collections::HashMap;

use super::{Ctx, HandlerResult, inventory, refuse};
use crate::ensure;
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::System;

const OPENED: i64 = 0;

fn opened(ctx: &Ctx, tree: u32) -> pb::PlayerBlessTreeInfo {
    ctx.player
        .record(System::BlessTrees, OPENED, tree.into())
        .unwrap_or_default()
}

pub fn get(ctx: &mut Ctx, req: pb::BlessTreeReq) -> HandlerResult {
    let tress = Some(opened(ctx, req.def_id)).filter(|t| !t.tree_ids.is_empty());
    ctx.reply(&pb::BlessTreeRsp {
        status: Status::Ok as i32,
        def_id: req.def_id,
        tress,
    });
    Ok(())
}

pub fn unlock(ctx: &mut Ctx, req: pb::BlessTreeUnlockReq) -> HandlerResult {
    let (tree_id, box_id) = (req.def_id, req.tree_id);
    let Some(tree) = ctx.data().bless_trees.trees.get(&tree_id) else {
        return refuse(Status::CfgNotFound, format!("no wishing tree {tree_id}"));
    };
    let Some(b) = tree.boxes.get(&box_id).copied() else {
        return refuse(
            Status::CfgNotFound,
            format!("wishing tree {tree_id} has no box {box_id}"),
        );
    };
    ensure!(
        tree.open_at(unix_now()),
        Status::CfgNotFound,
        "wishing tree {tree_id} is not running"
    );
    let mut have = opened(ctx, tree_id);
    ensure!(
        !have.tree_ids.contains(&box_id),
        Status::PlayerBlessTreeExist,
        "box {box_id} of tree {tree_id} is open already"
    );
    if let Some(needs) = b.needs {
        ensure!(
            have.tree_ids.contains(&needs),
            Status::PlayerBlessNeedNode,
            "box {box_id} of tree {tree_id} needs box {needs}"
        );
    }
    let (item, cost) = b.cost;
    ensure!(
        inventory::count(ctx, item) >= cost,
        Status::ItemNotEnough,
        "box {box_id} of tree {tree_id} costs {cost} x {item}"
    );
    inventory::can_grant(ctx.data(), &[b.reward])?;
    inventory::spend(ctx, &[b.cost])?;
    let rewards = inventory::grant(ctx, &[b.reward])?;
    have.tree_ids.push(box_id);
    ctx.player.put_record(
        System::BlessTrees,
        OPENED,
        tree_id.into(),
        &have,
        &mut ctx.uow,
    );
    log!(
        ctx.shared.log,
        "bless-tree-box",
        player = ctx.player.id(),
        tree = tree_id,
        r#box = box_id
    );
    ctx.reply(&pb::BlessTreeUnlockRsp {
        status: Status::Ok as i32,
        def_id: tree_id,
        tree_id: box_id,
        rewards,
    });
    Ok(())
}

/// Every tree the player opened boxes in, for the login.
pub fn notice(ctx: &Ctx) -> pb::BlessTreeNotice {
    let tress: HashMap<u32, pb::PlayerBlessTreeInfo> = (ctx.player)
        .record_ids(System::BlessTrees, OPENED)
        .into_iter()
        .filter_map(|id| {
            let tree = u32::try_from(id).ok()?;
            Some((tree, opened(ctx, tree)))
        })
        .collect();
    pb::BlessTreeNotice {
        status: Status::Ok as i32,
        tress,
    }
}
