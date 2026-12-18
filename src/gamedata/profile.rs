//! The profile card's rules: which profile pictures a player has, and the status line's length.
//!
//! Head.json Head: every profile picture (ID, the id ChangeHeadReq sends) and the Achieve row
//! that unlocks it (AchieveConditionID; Achieve NewFunctionOfAchievement UnlockHead). Those
//! rows are of two kinds:
//!   GetItem (2), Param [item]          own the head item (bag tag Head, 9xxx; sold in shops)
//!   CharacterLv (35), Param [char]     that character at level CountParam (20) or higher
//! And one head needs none (41101), the picture every new account has. Owning a character is
//! not enough: below level 20 it unlocks nothing. Nothing is stored; the list follows the bag
//! and the characters, in the table's order.
//!
//! GlobalConfig Player_Sign_Text_Cout: the longest status line (60).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::items::Items;
use super::rows;

/// What unlocks a profile picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    /// Every player has it.
    Free,
    /// Owning this head item.
    Item(u32),
    /// This character at this level or higher.
    CharacterLevel { character: u32, level: u32 },
}

#[derive(Debug, Default)]
pub struct Profile {
    /// Every profile picture and what unlocks it, in the table's order.
    pub heads: Vec<(u32, Unlock)>,
    /// The longest status line, in characters.
    pub sign_max: usize,
}

#[derive(Deserialize)]
struct HeadRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "AchieveConditionID")]
    achieve: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AchieveRow {
    #[serde(rename = "ID", default)]
    id: u32,
    #[serde(default)]
    param: Vec<u32>,
    #[serde(default)]
    count_param: u32,
    #[serde(default)]
    new_achieve_condition: i32,
}

/// Achieve.NewAchieveCondition (EAchieveCondition): own the item Param[0].
const GET_ITEM: i32 = 2;
/// Achieve.NewAchieveCondition (EAchieveCondition): character Param[0] at level CountParam.
const CHARACTER_LV: i32 = 35;
/// The shipped status length, if GlobalConfig lacks it.
const SIGN_MAX: usize = 60;

impl Profile {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let achieve: HashMap<u32, AchieveRow> = rows::<AchieveRow>(dir, "Achieve.json", "Achieve")?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        let mut heads = Vec::new();
        for h in rows::<HeadRow>(dir, "Head.json", "Head")? {
            let unlock = match h.achieve {
                None => Unlock::Free,
                Some(c) => {
                    let Some(a) = achieve.get(&c) else {
                        bail!("head {}: no Achieve row {c}", h.id);
                    };
                    match (a.new_achieve_condition, a.param.first()) {
                        (GET_ITEM, Some(&item)) => Unlock::Item(item),
                        (CHARACTER_LV, Some(&character)) => Unlock::CharacterLevel {
                            character,
                            level: a.count_param,
                        },
                        // A kind the rules above don't know: read it before guessing.
                        (kind, _) => bail!("head {}: unlock condition {c} of kind {kind}", h.id),
                    }
                }
            };
            heads.push((h.id, unlock));
        }
        let sign_max = items
            .global_numbers("Player_Sign_Text_Cout")
            .and_then(|v| v.first().copied())
            .map_or(SIGN_MAX, |n| n as usize);
        Ok(Self { heads, sign_max })
    }

    /// The picture every new account has: the first that needs nothing.
    pub fn free_head(&self) -> Option<u32> {
        self.heads
            .iter()
            .find(|(_, u)| *u == Unlock::Free)
            .map(|(id, _)| *id)
    }

    pub fn unlock(&self, head: u32) -> Option<Unlock> {
        self.heads
            .iter()
            .find(|(id, _)| *id == head)
            .map(|(_, u)| *u)
    }
}
