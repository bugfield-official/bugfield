//! Raising a poster's stars (the game's "Imprint Star Up") with other copies of it.
//!
//!   PosterStarUpReq{posterInstanceId, costPosterInstanceId} -> {posterInstanceId,
//!     costPosterInstanceId, star, character}: the copies are used up and each adds its own
//!     stars, up to the poster's most (gamedata::posters); stars beyond that are lost (the
//!     client asks first). A copy may be worn: it goes from every preset, and `character` lists
//!     the characters that had it in one.
//!   BAD_REQ: a poster the player lacks, no copy, the poster itself or one copy twice, a copy
//!     of another poster. POSTER_MAX_STAR: it has its most stars already.
//!
//! Each star-up counts for the quests ("Raise an Imprint's stars").

use std::collections::BTreeSet;

use super::gear::{Piece, pieces, take_off};
use super::state::PlayerState;
use super::{Ctx, HandlerResult, quests, refuse, scene};
use crate::ensure;
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, SceneActionType, item_info::Item as Kind};

/// A poster of the player's: its bag row and the poster.
fn held(player: &PlayerState, instance_id: u32) -> Option<(i64, pb::PosterInstance)> {
    let it = player.instance(Tag::Poster, instance_id)?;
    match it.kind()? {
        Kind::Poster(x) => Some((it.row_id, *x)),
        _ => None,
    }
}

/// A poster's stars (one stored without any has its first).
fn stars(x: &pb::PosterInstance) -> u32 {
    x.star.max(1)
}

pub fn star_up(ctx: &mut Ctx, req: pb::PosterStarUpReq) -> HandlerResult {
    let id = req.poster_instance_id;
    let Some((row, mut poster)) = held(ctx.player, id) else {
        return refuse(Status::BadReq, format!("no poster {id}"));
    };
    let most = ctx.data().posters.max_star(poster.poster_id);
    ensure!(
        stars(&poster) < most,
        Status::PosterMaxStar,
        "poster {id} has {} of {most} stars",
        stars(&poster)
    );
    let copies: BTreeSet<u32> = req.cost_poster_instance_id.iter().copied().collect();
    ensure!(
        !copies.is_empty()
            && copies.len() == req.cost_poster_instance_id.len()
            && !copies.contains(&id),
        Status::BadReq,
        "poster {id} with copies {:?}",
        req.cost_poster_instance_id
    );
    let mut used = Vec::with_capacity(copies.len());
    let mut star = stars(&poster);
    for &copy in &copies {
        match held(ctx.player, copy) {
            Some((row, x)) if x.poster_id == poster.poster_id => {
                used.push(row);
                star += stars(&x);
            }
            _ => {
                return refuse(
                    Status::BadReq,
                    format!("{copy} is no copy of poster {}", poster.poster_id),
                );
            }
        }
    }
    poster.star = star.min(most);
    let character = unequip(ctx, &copies);
    ctx.player.remove_items(&used, &mut ctx.uow);
    let info = pb::ItemInfo {
        item_id: poster.poster_id,
        item_tag: Tag::Poster as i32,
        item: Some(Kind::Poster(poster)),
        ..Default::default()
    };
    ctx.player.set_item_info(row, info, &mut ctx.uow);
    log!(
        ctx.shared.log,
        "poster-star-up",
        player = ctx.player.id(),
        poster = poster.poster_id,
        instance = id,
        star = poster.star,
        used = copies
    );
    if poster.wearer_id != 0 || !character.is_empty() {
        scene::announce(ctx, SceneActionType::UpdateEquip, None); // For those who arrive later
    }
    ctx.reply(&pb::PosterStarUpRsp {
        status: Status::Ok as i32,
        poster_instance_id: id,
        cost_poster_instance_id: req.cost_poster_instance_id,
        star: poster.star,
        character,
    });
    quests::on(ctx, quests::Event::PosterStarUp);
    Ok(())
}

/// Takes these posters out of every preset; the characters that had one, as they are now.
fn unequip(ctx: &mut Ctx, posters: &BTreeSet<u32>) -> Vec<pb::Character> {
    let gone = |&(tag, id): &Piece| tag == Tag::Poster && posters.contains(&id);
    let mut changed = Vec::new();
    for ch in &ctx.player.characters {
        let worn: Vec<Piece> = (ch.equipment_presets.iter())
            .flat_map(pieces)
            .filter(gone)
            .collect();
        if worn.is_empty() {
            continue;
        }
        let mut ch = ch.clone();
        for preset in &mut ch.equipment_presets {
            worn.iter().for_each(|&piece| take_off(preset, piece));
        }
        changed.push(ch);
    }
    for ch in &changed {
        ctx.player.put_character(ch.clone(), &mut ctx.uow);
    }
    changed
}
