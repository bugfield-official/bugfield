//! What the player has found and recorded: every item ever collected (the "new" marks),
//! explorations (the handbook: game::handbook).
//!
//!   GetCollectItemIdsReq      -> every item id the player ever collected
//!   ExploreInitReq            -> the player's explorations (no activity explorations)
//!   CollectingReq{itemId}     -> a field collectible picked up (a document, collectible, book,
//!                                crystal...: CollectionItem) is recorded in the player's current
//!                                scene, in that scene's collection of its type (SceneData
//!                                collections), reward not yet taken;
//!                                {collections: that collection's type, level and exp, with only
//!                                this item}: the client handles each item listed as a pickup
//!                                (toast, counter), so the whole map showed every earlier one
//!                                again. A crystal found also gives a Stein Crystal (items; the
//!                                Laplace tree's currency, game::ability). Picking one up again
//!                                changes nothing. A book whose photo the player holds also
//!                                completes that photo (see below).
//!   CollectionRewardReq{itemId} -> a collected item's reward (RewardID of its type's sheet;
//!                                none for some, crystals too) is paid once; {its record, now
//!                                Reward, items (none without a reward)}. Only in the item's
//!                                own scene: elsewhere BAD_REQ, collected or not (an item's
//!                                scene: where it was collected, else its area's). Refused: no
//!                                such item BAD_REQ, not collected NOT_COLLECTED, its reward
//!                                taken BAD_REQ.
//! A collection's level and exp come from how many items it holds (gamedata::collections::
//! Levels, Level.json's curve for its type and scene); they are set on every pickup and again
//! whenever the scene's data is sent (collections saved before that rule had 0/0).
//!
//! Photos are not picked up: a scenic spot gives its four to the bag (game::missions), and each
//! shows where its book lies. A photo counts in its field's photo collection once the player
//! holds it and its book is found there, whichever comes second. That is the client's own
//! count (ScenicSpotsSystem.GetSceneCollectionPhotoProgress: photos held whose book
//! IsSceneCollectionItemCollected), and picking up the book of a held photo is when it shows
//! its "photo cleared" tip (OnCollectedItemCheckPhoto). The photo is not listed in the
//! CollectingRsp: the client takes each item listed there as a pickup of its own.

use super::{Ctx, HandlerResult, PlayerState, Refused, inventory, quests, refuse, rolls, scene};
use crate::ensure;
use crate::gamedata::abilities::STEIN_CRYSTAL;
use crate::log;
use crate::proto::pb::RewardStatus;
use crate::proto::{Status, pb};
use crate::store::System;

/// Records CollectedItems of this kind: every item the player ever had (id = the item).
const EVER: i64 = 0;

/// Whether the player ever had an item (holds it, or it is among the items ever collected).
pub fn ever_had(p: &PlayerState, item: u32) -> bool {
    p.count(item) > 0
        || p.record::<()>(System::CollectedItems, EVER, item.into())
            .is_some()
}

/// Items gained are collected, for good (GetCollectItemIds; recipes they open).
pub fn remember(ctx: &mut Ctx, gains: &[(u32, i64)]) {
    for &(item, _) in gains {
        if ctx
            .player
            .record::<()>(System::CollectedItems, EVER, item.into())
            .is_none()
        {
            ctx.player
                .put_record(System::CollectedItems, EVER, item.into(), &(), &mut ctx.uow);
        }
    }
}

pub fn collected_items(ctx: &mut Ctx, _req: pb::GetCollectItemIdsReq) -> HandlerResult {
    let item_ids = ctx
        .player
        .record_ids(System::CollectedItems, EVER)
        .into_iter()
        .map(|i| i as u32)
        .collect();
    ctx.reply(&pb::GetCollectItemIdsRsp {
        status: Status::Ok as i32,
        item_ids,
    });
    Ok(())
}

pub fn explores(ctx: &mut Ctx, _req: pb::ExploreInitReq) -> HandlerResult {
    let explore = ctx.player.records(System::Explores, 0);
    ctx.reply(&pb::ExploreInitRsp {
        status: Status::Ok as i32,
        explore,
        activity_explore: vec![],
    });
    Ok(())
}

pub fn collecting(ctx: &mut Ctx, req: pb::CollectingReq) -> HandlerResult {
    let (collection, new) = find(ctx, req.item_id)?;
    if collection.r#type == pb::ECollectionType::CollectBook as u32
        && let Some(photo) = ctx.data().collectables[&req.item_id].pair
    {
        photo_cleared(ctx, photo)?;
    }
    let items = if new && collection.r#type == pb::ECollectionType::CollectCrystal as u32 {
        inventory::grant(ctx, &[(STEIN_CRYSTAL, 1)])?
    } else {
        Vec::new()
    };
    ctx.reply(&pb::CollectingRsp {
        status: Status::Ok as i32,
        collections: vec![collection],
        items,
    });
    Ok(())
}

/// A photo held whose book is found counts in the book's field (see the module notes); a
/// photo not held, a book not yet found, or an item that is no photo changes nothing.
pub fn photo_cleared(ctx: &mut Ctx, photo: u32) -> Result<(), Refused> {
    let Some(c) = ctx.data().collectables.get(&photo).copied() else {
        return Ok(());
    };
    let Some(book) = c
        .pair
        .filter(|_| c.kind == pb::ECollectionType::CollectPhoto as u32)
    else {
        return Ok(());
    };
    if ctx.player.count(photo) <= 0 {
        return Ok(());
    }
    if let Some((scene_id, _)) = ctx.player.collected_in(book) {
        find_in(ctx, scene_id, photo)?;
    }
    Ok(())
}

/// A collectible found in the player's current field (see find_in).
pub fn find(ctx: &mut Ctx, id: u32) -> Result<(pb::CollectionData, bool), Refused> {
    let scene_id = ctx.player.row.scene_id;
    find_in(ctx, scene_id, id)
}

/// A collectible found in a field: recorded in that scene's collection of its type (reward not
/// yet taken) and counted for quests and the Atlas the first time. The collection with this
/// item only (its type, level and exp), and whether it was new.
fn find_in(ctx: &mut Ctx, scene_id: u32, id: u32) -> Result<(pb::CollectionData, bool), Refused> {
    let Some(c) = ctx.data().collectables.get(&id).copied() else {
        return refuse(Status::CfgNotFound, format!("no collection item {id}"));
    };
    let mut collection = pb::CollectionData::default();
    let mut new = false;
    let data = ctx.shared.data.clone();
    scene::update_data(ctx, scene_id, |d| {
        let i = match d.collections.iter().position(|x| x.r#type == c.kind) {
            Some(i) => i,
            None => {
                d.collections.push(pb::CollectionData {
                    r#type: c.kind,
                    ..Default::default()
                });
                d.collections.len() - 1
            }
        };
        let col = &mut d.collections[i];
        col.item_map.entry(id).or_insert_with(|| {
            new = true;
            pb::PbCollectionRewardData {
                item_id: id,
                status: RewardStatus::NotReward as i32,
            }
        });
        data.collection_levels
            .dress(scene_id, std::slice::from_mut(col));
        // The client takes every item of the reply's map as just picked up (its toast, voice
        // and counters: SceneCollectionsSystem.OnCollectedItemCallback), so only this one.
        collection = pb::CollectionData {
            item_map: [(id, col.item_map[&id])].into(),
            ..col.clone()
        };
    });
    if new {
        log!(
            ctx.shared.log,
            "collected",
            player = ctx.player.id(),
            scene = scene_id,
            item = id,
            collection = c.kind
        );
        quests::on(ctx, quests::Event::Collect(c.kind));
    }
    Ok((collection, new))
}

pub fn collection_reward(ctx: &mut Ctx, req: pb::CollectionRewardReq) -> HandlerResult {
    let id = req.item_id;
    let Some(c) = ctx.data().collectables.get(&id).copied() else {
        return refuse(Status::BadReq, format!("no collection item {id}"));
    };
    let here = ctx.player.row.scene_id;
    let Some((scene_id, status)) = ctx.player.collected_in(id) else {
        if let Some(scene) = scene_of(ctx, id) {
            ensure!(
                scene == here,
                Status::BadReq,
                "collection item {id} is in scene {scene}, the player in {here}"
            );
        }
        return refuse(
            Status::NotCollected,
            format!("collection item {id} was not collected"),
        );
    };
    ensure!(
        scene_id == here,
        Status::BadReq,
        "collection item {id} was collected in scene {scene_id}, the player is in {here}"
    );
    ensure!(
        status != RewardStatus::Reward as i32,
        Status::BadReq,
        "collection item {id}: reward already taken"
    );
    let items = match c.reward {
        Some(reward) => {
            let gains = rolls::reward(ctx, reward);
            inventory::grant(ctx, &gains)?
        }
        None => vec![],
    };
    let record = pb::PbCollectionRewardData {
        item_id: id,
        status: RewardStatus::Reward as i32,
    };
    scene::update_data(ctx, scene_id, |d| {
        for col in &mut d.collections {
            if let Some(r) = col.item_map.get_mut(&id) {
                *r = record;
            }
        }
    });
    ctx.reply(&pb::CollectionRewardRsp {
        status: Status::Ok as i32,
        collection_reward_data: Some(record),
        items,
    });
    Ok(())
}

/// The scene of the area holding a collectible, if one does.
fn scene_of(ctx: &Ctx, item_id: u32) -> Option<u32> {
    let area = ctx.data().area_missions.area_of_collectible(item_id)?;
    super::areas::scene_of(ctx, area)
}
