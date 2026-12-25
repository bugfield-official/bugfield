//! Pots and leaves: spots on the day's maps that free a group of moons, once a day each.
//!
//!   GenericGameBReq{6}            -> params: the day's maps (asked at login, and again after a
//!                                    CollectMoonInfoUpdateNotice); they get the moon icon
//!   GetCollectMoonInfoRsp         -> emotion_moons: a map's pots today, the used ones marked
//!   EmotionMoonInteractReq{pot}   -> {pot, interacted}. The pot itself pays nothing: the client
//!                                    frees its moons, picked up like any other (game::moons).
//!                                    COLLECT_MOON_NOT_MATCH for a pot that is used, or not
//!                                    among those of the player's map today
//!   CollectMoonInfoUpdateNotice   -> to a player online as the game day turns (04:00): every
//!                                    moon and pot is there again
//!
//! The maps go by the weekday (`WEEK`). A map has its fixed pots and `DRAWN` of its others,
//! picked from the day's number, so every player and every restart agree.
//!
//! Records CollectedItems, kind USED_KIND + the game day, id = the pot.

use super::{Ctx, HandlerResult, periods, weather};
use crate::ensure;
use crate::gamedata::pots::Pots;
use crate::proto::{Status, pb};
use crate::store::System;

const USED_KIND: i64 = 200_000;
/// How many of a map's other pots stand there a day.
const DRAWN: usize = 3;
/// The maps with pots, from Monday on.
const WEEK: [&[u32]; 7] = [
    &[1003],
    &[1],
    &[3],
    &[2, 5],
    &[1, 3],
    &[1001, 1002],
    &[1001, 1002],
];

/// The maps with pots on a game day (days since 1970-01-01, a Thursday).
pub fn maps(day: i64) -> &'static [u32] {
    WEEK[(day + 3).rem_euclid(7) as usize]
}

/// The pots of a map on a game day, none when it is not one of the day's maps.
pub fn of_map(pots: &Pots, map: u32, day: i64) -> Vec<u32> {
    let Some(spots) = pots.get(&map).filter(|_| maps(day).contains(&map)) else {
        return vec![];
    };
    let mut drawn = spots.drawn.clone();
    drawn.sort_by_key(|&id| weather::mix((day << 32) + i64::from(id)));
    drawn.truncate(DRAWN);
    [spots.fixed.clone(), drawn].concat()
}

fn used(ctx: &Ctx, day: i64, pot: u32) -> bool {
    ctx.player
        .record::<()>(System::CollectedItems, USED_KIND + day, pot.into())
        .is_some()
}

/// A map's pots today as the client lists them.
pub fn listed(ctx: &Ctx, map: u32) -> Vec<pb::EmotionMoonInfo> {
    let day = periods::today(ctx);
    of_map(&ctx.data().pots, map, day)
        .into_iter()
        .map(|moon_id| pb::EmotionMoonInfo {
            moon_id,
            interacted: used(ctx, day, moon_id),
        })
        .collect()
}

pub fn interact(ctx: &mut Ctx, req: pb::EmotionMoonInteractReq) -> HandlerResult {
    let pot = req.emotion_moon_id;
    let day = periods::today(ctx);
    let map = (ctx.world.location(ctx.player.id())).map_or(0, |(scene, _)| scene);
    ensure!(
        of_map(&ctx.data().pots, map, day).contains(&pot),
        Status::CollectMoonNotMatch,
        "no pot {pot} on map {map} today"
    );
    ensure!(
        !used(ctx, day, pot),
        Status::CollectMoonNotMatch,
        "pot {pot} was used today"
    );
    ctx.player.put_record(
        System::CollectedItems,
        USED_KIND + day,
        pot.into(),
        &(),
        &mut ctx.uow,
    );
    ctx.reply(&pb::EmotionMoonInteractRsp {
        status: Status::Ok as i32,
        info: Some(pb::EmotionMoonInfo {
            moon_id: pot,
            interacted: true,
        }),
    });
    Ok(())
}

/// Whether the game day turned since it was last looked at; the first look only remembers it.
pub fn turned(seen: &mut Option<i64>, today: i64) -> bool {
    seen.replace(today).is_some_and(|day| day != today)
}

/// Tells a player online as the day turns that the moons and pots are there again.
pub fn new_day(ctx: &mut Ctx) {
    let today = periods::today(ctx);
    if turned(&mut ctx.session.moon_day, today) {
        ctx.notify(&pb::CollectMoonInfoUpdateNotice {
            status: Status::Ok as i32,
        });
    }
}
