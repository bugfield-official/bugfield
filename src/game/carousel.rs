//! The game's event carousel, for the launcher: the events a player's own game shows in its
//! main-screen banner (UIMainSystem::InitBanner, ActivityModel::GetActivityBannerDatas).
//!
//! The game builds it from its own Activity table. An event shows while it is open there. The game opens sign-ins, event quests, regular events and
//! turntables only when the server sends them in a data notice at login, so of those the ones
//! this server runs are shown (gamedata's lists); an operating event (a page with a button,
//! such as a Recruitment banner's) it opens by itself, by the table's times. It then keeps:
//!   - events of the banner's types (EActivityType 0, 1, 4, 5, 6, 8), except five it leaves
//!     out by id (EXCLUDED);
//!   - until their end;
//!   - for a player: not once they are done (every sign-in day claimed, every event quest and
//!     progress step claimed, every regular prize claimed), and none at all until the player
//!     has opened the Events feature (EUnlockFunctionType Activity).
//!
//! The banner has them in the table's order; the launcher gets them as the game's Event page
//! lists them, by Index, so that an event can be put first.
//!
//! Without a player (the launcher logged out) the events running are shown, as a new player
//! who has opened the feature would see them.

use std::collections::HashMap;

use super::{PlayerState, activity_quests, regular_events, sign_in};
use crate::gamedata::GameData;
use crate::gamedata::carousel::CarouselEvent;
use crate::proto::pb;

/// The EActivityType values the banner shows.
pub const KINDS: [u32; 6] = [0, 1, 4, 5, 6, 8];
/// Events the banner leaves out though their type is shown.
pub const EXCLUDED: [u32; 5] = [260320388, 260320391, 260320498, 260320499, 260430022];

const EVENT_QUESTS: u32 = 0;
const SIGN_IN: u32 = 1;
const REGULAR: u32 = 4;
const OPERATING: u32 = 5;

/// An event in the banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub activity: u32,
    /// Its English name; empty when the game has none.
    pub name: String,
    /// Unix seconds; None: no start or no end.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
}

/// The events in the banner at `now`, in the Event page's order: for `player`, or for anyone (logged
/// out) when None.
pub fn banners(data: &GameData, player: Option<&PlayerState>, now: i64) -> Vec<Banner> {
    if player.is_some_and(|p| !events_opened(data, p)) {
        return Vec::new();
    }
    let running = running(data, now);
    (data.carousel.events.iter())
        .filter(|e| KINDS.contains(&e.kind) && !EXCLUDED.contains(&e.activity))
        .filter_map(|e| {
            running
                .get(&e.activity)
                .map(|&(opens, closes)| (e, opens, closes))
        })
        .filter(|(e, ..)| player.is_none_or(|p| !done(data, p, e)))
        .map(|(e, opens, closes)| Banner {
            activity: e.activity,
            name: e.name.clone(),
            opens,
            closes,
        })
        .collect()
}

/// The events open in the game at `now`, with their start and end: those this server sends it,
/// and the operating ones.
fn running(data: &GameData, now: i64) -> HashMap<u32, (Option<i64>, Option<i64>)> {
    let sign_ins = (data.sign_ins.open_at(now)).map(|s| (s.activity, (s.opens, s.closes)));
    let quests = (data.activity_quests.open_at(now)).map(|e| (e.activity, (e.opens, e.closes)));
    let regular = (data.regular_events.open_at(now)).map(|e| (e.activity, (e.opens, e.closes)));
    let turntables =
        (data.turntables.open(now)).map(|t| (t.activity, (Some(t.opens), Some(t.closes))));
    let operating = (data.carousel.events.iter())
        .filter(|e| e.kind == OPERATING && e.open_at(now))
        .map(|e| (e.activity, (e.opens, e.closes)));
    sign_ins
        .chain(operating)
        .chain(quests)
        .chain(regular)
        .chain(turntables)
        .collect()
}

/// Whether the player has opened the Events feature (the banner shows nothing before).
fn events_opened(data: &GameData, p: &PlayerState) -> bool {
    (data.items)
        .unlock_item(pb::EUnlockFunctionType::Activity)
        .is_some_and(|item| p.count(item) > 0)
}

/// Whether the player is done with an event, so the game closes it.
fn done(data: &GameData, p: &PlayerState, e: &CarouselEvent) -> bool {
    match e.kind {
        SIGN_IN => sign_in::all_claimed(data, p, e.activity),
        EVENT_QUESTS => activity_quests::all_rewarded(data, p, e.activity),
        REGULAR => regular_events::all_claimed(data, p, e.activity),
        _ => false,
    }
}
