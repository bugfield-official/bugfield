//! The fireworks parties over the plazas: when they start and when players are reminded
//! (GlobalConfig Fireworks_Party_StartRealTime, Fireworks_Party_StartGameTime and
//! Fireworks_Notice_Info "id:from:to:every", hours of the day and seconds).
//!
//! The hours are on a clock of their own, UTC+9. A party begins with the first nightfall in the
//! game (StartGameTime on its clock) at or after its hour: the one StartRealTime names, and one
//! where reminders that come after that one's end. A reminder names the next party's hour.

use anyhow::{Context, Result};

use super::items::Items;

const CLOCK: i64 = 9 * 3600;
const DAY: i64 = 86_400;
/// A game day lasts this many seconds.
const GAME_DAY: i64 = 1800;
/// How long a party lasts, in seconds.
pub const DURATION: i64 = 900;
/// The party shown (FireworksParty.json).
pub const PARTY: u32 = 10_006;

/// Reminders every `every` seconds between two times of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reminders {
    from: i64,
    to: i64,
    every: i64,
}

#[derive(Debug, Default)]
pub struct Fireworks {
    /// The parties' hours, in order.
    hours: Vec<i64>,
    /// Seconds into a game day when night falls.
    nightfall: i64,
    reminders: Vec<Reminders>,
}

impl Fireworks {
    pub fn load(items: &Items) -> Result<Self> {
        let number = |key: &str| {
            let hour = items.global_number(key).filter(|h| (0..24).contains(h));
            hour.with_context(|| format!("GlobalConfig {key}"))
        };
        let first = number("Fireworks_Party_StartRealTime")?;
        let night = number("Fireworks_Party_StartGameTime")?;
        let reminders = items
            .global_texts("Fireworks_Notice_Info")
            .iter()
            .map(|text| {
                reminders(text)
                    .with_context(|| format!("GlobalConfig Fireworks_Notice_Info {text:?}"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut hours = vec![first];
        let later = reminders.iter().map(|r| r.to / 3600).filter(|&h| h > first);
        hours.extend(later);
        hours.sort_unstable();
        hours.dedup();
        Ok(Self {
            hours,
            nightfall: night * GAME_DAY / 24,
            reminders,
        })
    }

    /// The start of the party going on at unix time `now`, if one is.
    pub fn going_on(&self, now: i64) -> Option<i64> {
        self.starts(now)
            .find(|start| (*start..start + DURATION).contains(&now))
    }

    /// The party that began after `since` and by `now`.
    pub fn begun(&self, since: i64, now: i64) -> Option<i64> {
        self.starts(now)
            .find(|&start| since < start && start <= now)
    }

    /// The hour to remind of, when a reminder fell due after `since` and by `now`.
    pub fn reminder(&self, since: i64, now: i64) -> Option<i64> {
        let midnight = midnight(now);
        let due = |r: &&Reminders| {
            let last = (now - midnight).min(r.to - 1) - r.from;
            last >= 0 && since < midnight + r.from + last - last % r.every
        };
        let r = self.reminders.iter().find(due)?;
        self.hours.iter().copied().find(|h| h * 3600 >= r.to)
    }

    /// When the parties of the day `now` is in start.
    fn starts(&self, now: i64) -> impl Iterator<Item = i64> {
        let midnight = midnight(now);
        self.hours.iter().map(move |hour| {
            let at = midnight + hour * 3600;
            at + (self.nightfall - at).rem_euclid(GAME_DAY)
        })
    }
}

/// The start of the day `now` is in, on the parties' clock.
fn midnight(now: i64) -> i64 {
    now - (now + CLOCK).rem_euclid(DAY)
}

fn reminders(text: &str) -> Option<Reminders> {
    let parts: Vec<i64> = (text.split(':'))
        .map(|n| n.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [_, from, to, every] = parts[..] else {
        return None;
    };
    (0 <= from && from < to && to <= 24 && every > 0).then_some(Reminders {
        from: from * 3600,
        to: to * 3600,
        every,
    })
}
