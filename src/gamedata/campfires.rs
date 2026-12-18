//! Campfires: the Campfire emote's three grades (Expression 1050: actions 1050-1052, each using
//! up one of items 2050-2052, game::actions' need item). GlobalConfig BonfireTime
//! "action:seconds" is how long each burns (1050:180, 1051:300, 1052:480); no fire within CampsiteDetectionRadius (6 m) of
//! another; cooking counts as near a fire within Life_Cooking_Fire_Radius (5 m). Positions are
//! the protocol's centimetres.

use std::collections::HashMap;

use super::items::Items;

/// Centimetres to a metre of the tables' radii.
const CM: i64 = 100;

#[derive(Debug, Default)]
pub struct Campfires {
    /// Campfire action -> seconds it burns.
    burn_s: HashMap<u32, i64>,
    /// No fire closer than this to another (cm).
    pub spacing: i64,
    /// Cooking within this of a fire is near it (cm).
    pub cooking_reach: i64,
}

impl Campfires {
    pub fn load(items: &Items) -> Self {
        let burn_s = (items.globals.get("BonfireTime").into_iter().flatten())
            .filter_map(|v| {
                let (action, s) = v.split_once(':')?;
                Some((action.trim().parse().ok()?, s.trim().parse().ok()?))
            })
            .collect();
        let metres = |key: &str, default: i64| {
            CM * items
                .global_numbers(key)
                .and_then(|v| v.first().copied())
                .unwrap_or(default)
        };
        Self {
            burn_s,
            spacing: metres("CampsiteDetectionRadius", 6),
            cooking_reach: metres("Life_Cooking_Fire_Radius", 5),
        }
    }

    /// How long a campfire lit with this action burns; None for an action that lights none.
    pub fn burn_s(&self, action: u32) -> Option<i64> {
        self.burn_s.get(&action).copied()
    }
}
