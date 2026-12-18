//! Wish Fragments for play: the server's own rewards for playing, each told as
//! MoonQuestGamePlayRewardNotice{id: the kind of play, rewards} when it happens; the new total
//! goes with the request's PackNotice.
//!
//!   STAMINA (1103): a Stamina spend, whatever paid it (a final box, a sweep, quick obtaining),
//!     gives 20 [fragments] stamina_percent times in 100, once per spend however large.  A
//!     resource stage's run counting ×2 / ×3 pays as that many spends (each its own chance,
//!     the fragments together in one notice).  The notice goes before the request's reply.
//!   FISHING (1111): a fishing cast, with a catch or without, gives 5 [fragments]
//!     fishing_percent times in 100 as its result comes, before FishingResultNotice (which
//!     doesn't list them).  A cancelled or unpaid cast gives none.
//!   LIKE (1119): an online plaza owner gets 5 for each like (game::likes).
//!
//! Energy spent elsewhere (gathering, crafting) gives none.

use super::{Ctx, inventory};
use crate::log;
use crate::proto::{Status, pb};

pub const WISH_FRAGMENT: u32 = 124;
/// MoonQuestGamePlayRewardNotice ids: the kind of play rewarded.
pub const STAMINA: u32 = 1103;
pub const FISHING: u32 = 1111;
pub const LIKE: u32 = 1119;

const STAMINA_REWARD: i64 = 20;
const FISHING_REWARD: i64 = 5;
const LIKE_REWARD: i64 = 5;

/// Stamina was just spent, for `runs` plays at once: the fragments it may give, each run its
/// own chance, told together in one notice.
pub fn stamina_spent(ctx: &mut Ctx, runs: u32) {
    let percent = ctx.shared.settings.fragments.stamina_percent;
    let won = (0..runs)
        .filter(|_| rand::random_range(0..100) < percent)
        .count();
    if won > 0 {
        pay(ctx, STAMINA, STAMINA_REWARD * won as i64);
    }
}

/// A paid fishing cast's result is coming: the fragments it may give.
pub fn fished(ctx: &mut Ctx) {
    if rand::random_range(0..100) < ctx.shared.settings.fragments.fishing_percent {
        pay(ctx, FISHING, FISHING_REWARD);
    }
}

/// A like in the plaza of the online owner that `ctx` is for; false when it couldn't be paid.
pub fn liked(ctx: &mut Ctx) -> bool {
    pay(ctx, LIKE, LIKE_REWARD)
}

/// `n` Wish Fragments for this kind of play, told now; false (logged) when they couldn't be
/// given.
fn pay(ctx: &mut Ctx, id: u32, n: i64) -> bool {
    match inventory::grant(ctx, &[(WISH_FRAGMENT, n)]) {
        Ok(rewards) => {
            ctx.notify(&pb::MoonQuestGamePlayRewardNotice {
                status: Status::Ok as i32,
                id,
                rewards,
            });
            true
        }
        Err(r) => {
            log!(
                ctx.shared.log,
                "play-reward-unpaid",
                player = ctx.player.id(),
                play = id,
                why = r.why,
                at = r.place()
            );
            false
        }
    }
}
