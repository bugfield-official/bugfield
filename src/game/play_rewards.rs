//! Wish Fragments for play. Most things a player does have a goal here; each time it is reached
//! it may pay, by its chance in [fragments], and starts again.
//!
//! What is paid is told as MoonQuestGamePlayRewardNotice{id: the kind of play, rewards}; the new
//! total goes with the request's PackNotice.
//!
//!   once each       a monster beaten 5, a side quest claimed 10, a gather 5, a fish caught 5, a
//!                   thing crafted 5, a recruitment pull 5, a chest opened 5, a piece of
//!                   furniture placed 5
//!   30 Stamina      20. A spend adds up with the ones before; one that reaches 30 starts the
//!                   count again from 0 and pays once, however large. A resource stage's run
//!                   counting ×2 / ×3 is that many spends, paid together in one notice, which
//!                   goes before the request's reply
//!   5 likes         25, to a plaza's owner who is online (game::likes)
//!
//! The counts are kept over logins. Energy gives none by itself.

use super::quests::Event;
use super::{Ctx, inventory};
use crate::config::FragmentSettings;
use crate::log;
use crate::proto::pb::{EGatherType as Tool, EQuestType, LifeType};
use crate::proto::{Status, pb};

pub const WISH_FRAGMENT: u32 = 124;

/// A kind of play: its MoonQuestGamePlayRewardNotice id, the fragments it pays and its chance.
struct Play {
    id: u32,
    fragments: i64,
    percent: fn(&FragmentSettings) -> u32,
}

const fn play(id: u32, fragments: i64, percent: fn(&FragmentSettings) -> u32) -> Play {
    Play {
        id,
        fragments,
        percent,
    }
}

const STAMINA: Play = play(1103, 20, |f| f.stamina_percent);
const CHEST: Play = play(1120, 5, |f| f.chest_percent);
const LIKES: Play = play(1121, 25, |f| f.likes_percent);

/// The Stamina and the likes that reach their goal, and the counters keeping what came so far.
const STAMINA_GOAL: i64 = 30;
const STAMINA_SPENT: &str = "fragments_stamina";
const LIKES_GOAL: i64 = 5;
const LIKES_GOT: &str = "fragments_likes";

/// The kind of play an event is, and how many times over.
fn of_event(ev: Event) -> Option<(Play, u32)> {
    let once = |id, fragments, percent| Some((play(id, fragments, percent), 1));
    match ev {
        Event::Kill(_) => once(1101, 5, |f| f.kill_percent),
        Event::Finished { kind, .. } if kind == EQuestType::SideQuest as i32 => {
            once(1102, 10, |f| f.side_quest_percent)
        }
        Event::Gather { tool, .. } => {
            let id = match Tool::try_from(tool as i32).ok()? {
                Tool::Pick => 1104,
                Tool::CollectionGloves => 1105,
                Tool::LoggingAxe => 1106,
                Tool::MiningHammer => 1107,
                Tool::InsectNet => 1108,
                Tool::WaterBottle => 1109,
            };
            once(id, 5, |f| f.gathering_percent)
        }
        Event::Fished(_) => once(1111, 5, |f| f.fishing_percent),
        Event::Made(kind, _) => {
            let id = match kind {
                LifeType::Handicraft => 1112,
                LifeType::Making => 1113,
                LifeType::Sewing => 1117,
                LifeType::Cooking => 1118,
                _ => return None,
            };
            once(id, 5, |f| f.crafting_percent)
        }
        Event::Gacha(pulls) => Some((play(1119, 5, |f| f.recruit_percent), pulls)),
        Event::FurniturePlaced => once(1122, 5, |f| f.furniture_percent),
        _ => None,
    }
}

/// What an event pays when it pays: the notice's id, the fragments, and how many chances it has.
pub fn paid_for(ev: Event) -> Option<(u32, i64, u32)> {
    of_event(ev).map(|(play, times)| (play.id, play.fragments, times))
}

/// Something was just done: the fragments it may give, each time with its own chance and told
/// on its own. (Stamina, chests and likes have functions of their own.)
pub fn count(ctx: &mut Ctx, ev: Event) {
    let Some((play, times)) = of_event(ev) else {
        return;
    };
    for _ in 0..times {
        if lucky(ctx, &play) {
            pay(ctx, &play, 1);
        }
    }
}

/// `n` Stamina was just spent, for `runs` plays at once.
pub fn stamina_spent(ctx: &mut Ctx, n: i64, runs: u32) {
    let runs = runs.max(1);
    let each = n / i64::from(runs);
    let won = (0..runs)
        .filter(|_| reached(ctx, STAMINA_SPENT, each, STAMINA_GOAL) && lucky(ctx, &STAMINA))
        .count();
    if won > 0 {
        pay(ctx, &STAMINA, won as i64);
    }
}

/// A chest was just opened for the first time, in a field, after a battle or in a dungeon.
pub fn chest(ctx: &mut Ctx) {
    if lucky(ctx, &CHEST) {
        pay(ctx, &CHEST, 1);
    }
}

/// A like came for the plaza of the online owner that `ctx` is for.
pub fn liked(ctx: &mut Ctx) {
    if reached(ctx, LIKES_GOT, 1, LIKES_GOAL) && lucky(ctx, &LIKES) {
        pay(ctx, &LIKES, 1);
    }
}

/// Adds to a count; true when it reached its goal, and it starts again from 0.
fn reached(ctx: &mut Ctx, counter: &'static str, n: i64, goal: i64) -> bool {
    let now = ctx.player.counter(counter) + n;
    let full = now >= goal;
    let kept = if full { 0 } else { now };
    ctx.player.set_counter(counter, kept, &mut ctx.uow);
    full
}

fn lucky(ctx: &Ctx, play: &Play) -> bool {
    rand::random_range(0..100) < (play.percent)(&ctx.shared.settings.fragments)
}

/// Gives what a kind of play pays, `times` over, told now; logged when it couldn't be given.
fn pay(ctx: &mut Ctx, play: &Play, times: i64) {
    match inventory::grant(ctx, &[(WISH_FRAGMENT, play.fragments * times)]) {
        Ok(rewards) => ctx.notify(&pb::MoonQuestGamePlayRewardNotice {
            status: Status::Ok as i32,
            id: play.id,
            rewards,
        }),
        Err(r) => log!(
            ctx.shared.log,
            "play-reward-unpaid",
            player = ctx.player.id(),
            play = play.id,
            why = r.why,
            at = r.place()
        ),
    }
}
