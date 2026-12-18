//! The Imprint Catalog (PosterIllustration): an entry opens the first time the player gets a
//! poster that opens it, from anywhere (a pull, a mail, a chest), and pays its reward once.
//!
//!   PosterIllustrationListReq -> every open entry: NotReward until its reward is taken, then
//!                                Reward.
//!   PosterIllustrationRewardReq{posterIllustrationId} -> {the entry, now Reward, items: 10
//!                                Starstones}.  Refused: no such entry (or none named) BAD_REQ,
//!                                an entry not open (hidden ones never open)
//!                                POSTER_ILLUSTRATION_NOT_ACTIVE, its reward taken
//!                                POSTER_ILLUSTRATION_REWARDED.
//!
//! No notice tells of a new entry: the client asks for the list again after every pull.
//! Posters a player had before the server kept the catalog open their entries at login (`owed`).

use super::{Ctx, HandlerResult, collection, inventory, refuse};
use crate::ensure;
use crate::gamedata::shop::STARSTONE;
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, RewardStatus};
use crate::store::System;

/// Records PosterBook of this kind: the open entries (id = the entry).
const OPEN: i64 = 0;
/// What every entry's reward is.
const REWARD: (u32, i64) = (STARSTONE, 10);

fn entry(ctx: &Ctx, id: u32) -> Option<pb::PosterIllustration> {
    ctx.player.record(System::PosterBook, OPEN, id.into())
}

fn put(ctx: &mut Ctx, e: &pb::PosterIllustration) {
    let id = e.poster_illustration_id.into();
    ctx.player
        .put_record(System::PosterBook, OPEN, id, e, &mut ctx.uow);
}

/// Whether the player's catalog has this entry open.
fn is_open(ctx: &Ctx, id: u32) -> bool {
    entry(ctx, id).is_some()
}

/// A poster came into the bag: its entry opens, if it has one not yet open.
pub fn got(ctx: &mut Ctx, item_id: u32) {
    let Some(id) = ctx.data().posters.opens(item_id) else {
        return;
    };
    if is_open(ctx, id) {
        return;
    }
    put(
        ctx,
        &pb::PosterIllustration {
            poster_illustration_id: id,
            status: RewardStatus::NotReward as i32,
        },
    );
    log!(
        ctx.shared.log,
        "imprint-entry-opened",
        player = ctx.player.id(),
        entry = id,
        poster = item_id
    );
}

/// At login: opens the entries of posters the player has had (the catalog was not kept
/// before).
pub fn owed(ctx: &mut Ctx) {
    let data = ctx.shared.data.clone();
    for (item, _) in data.posters.openers() {
        if collection::ever_had(ctx.player, item) {
            got(ctx, item);
        }
    }
}

pub fn list(ctx: &mut Ctx, _req: pb::PosterIllustrationListReq) -> HandlerResult {
    let poster_illustrations = ctx.player.records(System::PosterBook, OPEN);
    ctx.reply(&pb::PosterIllustrationListRsp {
        status: Status::Ok as i32,
        poster_illustrations,
    });
    Ok(())
}

pub fn reward(ctx: &mut Ctx, req: pb::PosterIllustrationRewardReq) -> HandlerResult {
    let id = req.poster_illustration_id;
    ensure!(
        ctx.data().posters.is_entry(id),
        Status::BadReq,
        "no catalog entry {id}"
    );
    let Some(mut e) = entry(ctx, id) else {
        return refuse(
            Status::PosterIllustrationNotActive,
            format!("catalog entry {id} not open"),
        );
    };
    ensure!(
        e.status != RewardStatus::Reward as i32,
        Status::PosterIllustrationRewarded,
        "catalog entry {id}: reward already taken"
    );
    let items = inventory::grant(ctx, &[REWARD])?;
    e.status = RewardStatus::Reward as i32;
    put(ctx, &e);
    ctx.reply(&pb::PosterIllustrationRewardRsp {
        status: Status::Ok as i32,
        poster_illustration: Some(e),
        items,
    });
    Ok(())
}
