//! Weapon attachments (the protocol's Inscription; game::attachments):
//!   Inscription         per attachment its weapon kind (NewWeaponSystemType; none: any battle
//!                       weapon) and its levels 1-10, each with the gold (NeedGoldCount) and
//!                       items (InscriptionNeedItem) it takes to install it at that level (the
//!                       client shows the cost of the attachment's current level:
//!                       InscriptionData.UpdateConfig)
//!   GlobalConfig InlayUnLockNeedStar  the weapon strengthening level the slot opens at (3;
//!                       the client's text: "Reach 3 Stars to unlock Accessory installation")
//!   Quest Reward / FirstReward  the quests whose rewards give one (118 field quests the first
//!                       time, 17 commissions; 34 of the 50 attachments): each gives one level

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::items::Items;
use super::quests::Quests;
use super::rows;

/// The slot's strengthening level if GlobalConfig lacks it.
const UNLOCK_LEVEL: u32 = 3;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AttachmentRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_weapon_system_type: u32,
    #[serde(default)]
    inscription_group_info: Vec<LevelRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    level: u32,
    #[serde(default)]
    need_gold_count: i64,
    #[serde(default)]
    inscription_need_item: Vec<NeedRow>,
}

#[derive(Deserialize)]
struct NeedRow {
    #[serde(rename = "NeedItemID")]
    item: u32,
    #[serde(rename = "ItemCount")]
    count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The weapon kind (EWeaponSystemType) it fits; 0: any battle weapon.
    pub weapon_system: u32,
    /// What installing it takes at each level, from level 1: (item, count), gold included.
    pub costs: Vec<Vec<(u32, i64)>>,
}

impl Attachment {
    pub fn max_level(&self) -> u32 {
        self.costs.len() as u32
    }

    /// What installing it at `level` takes.
    pub fn cost(&self, level: u32) -> Option<&[(u32, i64)]> {
        let i = usize::try_from(level.checked_sub(1)?).ok()?;
        self.costs.get(i).map(Vec::as_slice)
    }

    /// Whether it fits a weapon of this EWeaponSystemType.
    pub fn fits(&self, weapon_system: u32) -> bool {
        self.weapon_system == 0 || self.weapon_system == weapon_system
    }
}

/// A quest reward that gives an attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub quest: u32,
    pub attachment: u32,
    /// Given at the first finish only (FirstReward), else at every finish (Reward).
    pub first_only: bool,
}

#[derive(Debug, Default)]
pub struct Attachments {
    by_id: HashMap<u32, Attachment>,
    /// The weapon strengthening level the slot opens at.
    pub unlock_level: u32,
    /// Every quest reward giving one, by quest id.
    pub sources: Vec<Source>,
}

impl Attachments {
    pub fn load(dir: &Path, items: &Items, quests: &Quests, gold: u32) -> Result<Self> {
        let mut by_id = HashMap::new();
        for r in rows::<AttachmentRow>(dir, "Inscription.json", "Inscription")? {
            let mut levels = r.inscription_group_info;
            levels.sort_by_key(|l| l.level);
            let in_order = (levels.iter().enumerate()).all(|(i, l)| l.level == i as u32 + 1);
            if levels.is_empty() || !in_order {
                bail!("attachment {}: levels not 1, 2, 3 ...", r.id);
            }
            let costs = (levels.into_iter())
                .map(|l| {
                    let gold = (l.need_gold_count > 0).then_some((gold, l.need_gold_count));
                    (gold.into_iter())
                        .chain(l.inscription_need_item.iter().map(|n| (n.item, n.count)))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            for (item, _) in costs.iter().flatten() {
                if items.item(*item).is_none() {
                    bail!("attachment {}: no item {item}", r.id);
                }
            }
            let a = Attachment {
                weapon_system: r.new_weapon_system_type,
                costs,
            };
            by_id.insert(r.id, a);
        }
        let unlock_level = (items.global_number("InlayUnLockNeedStar"))
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(UNLOCK_LEVEL);
        let mut sources = Vec::new();
        for q in quests.quests.values() {
            let rewards = [(q.reward, false), (q.first_reward, true)];
            for (reward, first_only) in rewards.into_iter().filter_map(|(r, f)| Some((r?, f))) {
                let given =
                    (items.reward_item_ids(reward).into_iter()).filter(|i| by_id.contains_key(i));
                sources.extend(given.map(|attachment| Source {
                    quest: q.id,
                    attachment,
                    first_only,
                }));
            }
        }
        sources.sort_by_key(|s| (s.quest, s.attachment, s.first_only));
        Ok(Self {
            by_id,
            unlock_level,
            sources,
        })
    }

    pub fn get(&self, id: u32) -> Option<&Attachment> {
        self.by_id.get(&id)
    }
}
