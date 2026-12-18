//! The Agentia potions (bag tag Agentia; game::items): each gives a global buff for a time.
//!
//! No client table holds the buff or the time (the server's own); both come from the items'
//! names (Hide-and-Seek: 10 minutes). A family's sizes share one buff (GlobalBuff 471, 481,
//! 491), and their times add up.

use std::collections::HashMap;

use anyhow::{Result, bail};

use super::items::Items;

/// Soul of Cross-dressing's buff: any character may wear the female pieces, exclusives too.
pub const CROSS_DRESSING: u32 = 481;
/// Roseheart's buff: any character may wear the male pieces, exclusives too.
pub const ROSEHEART: u32 = 491;

const MINUTE: i64 = 60;
const DAY: i64 = 24 * 60 * MINUTE;
/// The bag tag of potions (EBagItemTag Agentia).
const AGENTIA: i32 = 29;

/// Item -> (global buff, seconds).
const POTIONS: [(u32, u32, i64); 11] = [
    (471, 471, 10 * MINUTE),    // Hide-and-Seek Potion (10m)
    (481, CROSS_DRESSING, DAY), // Soul of Cross-dressing (1 Day)
    (482, CROSS_DRESSING, 3 * DAY),
    (483, CROSS_DRESSING, 7 * DAY),
    (484, CROSS_DRESSING, 30 * DAY),
    (485, CROSS_DRESSING, 15 * DAY),
    (491, ROSEHEART, DAY), // Roseheart (1d)
    (492, ROSEHEART, 3 * DAY),
    (493, ROSEHEART, 7 * DAY),
    (494, ROSEHEART, 30 * DAY),
    (495, ROSEHEART, 15 * DAY),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Potion {
    pub buff: u32,
    pub seconds: i64,
}

#[derive(Debug, Default)]
pub struct Potions(HashMap<u32, Potion>);

impl Potions {
    /// The potions, each checked against the item table (an Agentia item).
    pub fn load(items: &Items) -> Result<Self> {
        let mut by_item = HashMap::new();
        for (item, buff, seconds) in POTIONS {
            if items.tag(item) != Some(AGENTIA) {
                bail!("potion {item} is no Agentia item");
            }
            by_item.insert(item, Potion { buff, seconds });
        }
        Ok(Self(by_item))
    }

    pub fn get(&self, item: u32) -> Option<Potion> {
        self.0.get(&item).copied()
    }
}
