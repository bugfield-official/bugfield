//! What eating a food gives (Cooking.json CookAffect): its buff (BuffID, the food's own id) for
//! FoodEffectTypeParam seconds (900 for most, 60 for one).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FoodRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "BuffID", default)]
    buff_id: u32,
    #[serde(default)]
    food_effect_type_param: i64,
}

/// A food's buff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoodBuff {
    pub buff_id: u32,
    pub seconds: i64,
}

#[derive(Debug, Default)]
pub struct Foods(HashMap<u32, FoodBuff>);

impl Foods {
    pub fn load(dir: &Path) -> Result<Self> {
        let foods = rows::<FoodRow>(dir, "Cooking.json", "CookAffect")?
            .into_iter()
            .filter(|r| r.buff_id != 0 && r.food_effect_type_param > 0)
            .map(|r| {
                let buff = FoodBuff {
                    buff_id: r.buff_id,
                    seconds: r.food_effect_type_param,
                };
                (r.id, buff)
            })
            .collect();
        Ok(Self(foods))
    }

    /// The buff eating this item gives, if it is a food.
    pub fn buff(&self, item_id: u32) -> Option<FoodBuff> {
        self.0.get(&item_id).copied()
    }
}
