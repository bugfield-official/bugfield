//! Gathering's tables (Gather.json, Scene.json GatherNumber).
//!
//! - GatherReward: what a gather node's reward id gives: plain entries and Lucky ones (a lucky
//!   gather, which the client rolls itself: 3 instead of 1). The entries carry no weights.
//! - Gather: the node groups, each reward with its EGatherType (NewGatherType; absent = 0,
//!   gloves) and the tool's weapon type (NewWeaponType; All at the seaside: no tool needed).
//! - GatherRule: per gather type how many gathers a layout of a Resource Field gives a visit
//!   (game::field_keys).
//! - Scene GatherRuleID -> GatherNumber: per gather type how many a day the scene allows, and
//!   how many of them may be lucky (the client reads `limit - gatherLimitNum` as what remains:
//!   GatherModel::SetRemainNumber; a scene row without a lucky column allows no lucky gather).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;
use crate::proto::pb::EWeaponType;

/// EGatherType: gloves (flowers), axe (wood), hammer (stone), net (insects), bottle (water),
/// pick (seaside); GatherNumber's columns in that order.
pub const TYPES: usize = 6;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reward {
    /// EGatherType of the nodes giving it.
    pub kind: u32,
    /// Whether those nodes ask for a gathering tool.
    pub needs_tool: bool,
    /// (item, count): one of these for a plain gather, of `lucky` for a lucky one.
    pub plain: Vec<(u32, i64)>,
    pub lucky: Vec<(u32, i64)>,
}

/// A scene's daily allowance per gather type: (gathers, lucky gathers).
pub type Allowance = [(u32, u32); TYPES];

#[derive(Debug, Clone, Default)]
pub struct Gathering {
    pub rewards: HashMap<u32, Reward>,
    /// GatherNumber rows by id (= a scene's GatherRuleID).
    allowances: HashMap<u32, Allowance>,
    /// GatherRule rows by id: a layout's gathers a visit.
    layouts: HashMap<u32, Allowance>,
    /// Scene -> GatherRuleID.
    scene_rules: HashMap<u32, u32>,
}

impl Gathering {
    /// A scene's allowance; None: gathering there has no row (nothing allowed).
    pub fn allowance(&self, scene: u32) -> Option<&Allowance> {
        self.allowances.get(self.scene_rules.get(&scene)?)
    }

    /// What a layout of a Resource Field gives a visit.
    pub fn layout(&self, id: u32) -> Option<&Allowance> {
        self.layouts.get(&id)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        // Reward -> its nodes' EGatherType and whether they ask for a tool.
        let mut nodes: HashMap<u32, (u32, bool)> = HashMap::new();
        for g in rows::<GroupRow>(dir, "Gather.json", "Gather")? {
            for n in g.nodes {
                let needs_tool = n.new_weapon_type != EWeaponType::All as i32;
                (nodes.entry(n.reward)).or_insert((n.new_gather_type, needs_tool));
            }
        }
        let rewards = rows::<RewardRow>(dir, "Gather.json", "GatherReward")?
            .into_iter()
            .map(|r| {
                let (lucky, plain): (Vec<_>, Vec<_>) = r.entries.into_iter().partition(|e| e.lucky);
                let pick = |v: Vec<EntryRow>| v.into_iter().map(|e| (e.item_id, e.count)).collect();
                let (kind, needs_tool) = nodes.get(&r.id).copied().unwrap_or((0, true));
                let reward = Reward {
                    kind,
                    needs_tool,
                    plain: pick(plain),
                    lucky: pick(lucky),
                };
                (r.id, reward)
            })
            .collect();
        let numbers = |file, table| -> Result<HashMap<u32, Allowance>> {
            let rows = rows::<NumberRow>(dir, file, table)?.into_iter();
            Ok(rows.map(|r| (r.id, r.allowance())).collect())
        };
        let allowances = numbers("Scene.json", "GatherNumber")?;
        let layouts = numbers("Gather.json", "GatherRule")?;
        let scene_rules = rows::<SceneRow>(dir, "Scene.json", "Scene")?
            .into_iter()
            .filter(|s| s.gather_rule_id != 0)
            .map(|s| (s.id, s.gather_rule_id))
            .collect();
        Ok(Self {
            rewards,
            allowances,
            layouts,
            scene_rules,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GroupRow {
    #[serde(rename = "GatherGroupInfo", default)]
    nodes: Vec<NodeRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NodeRow {
    reward: u32,
    #[serde(default)]
    new_gather_type: u32,
    #[serde(default)]
    new_weapon_type: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RewardRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "GatherRewardGroupInfo", default)]
    entries: Vec<EntryRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EntryRow {
    #[serde(rename = "ItemID")]
    item_id: u32,
    #[serde(default = "one")]
    count: i64,
    #[serde(default)]
    lucky: bool,
}

fn one() -> i64 {
    1
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SceneRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "GatherRuleID", default)]
    gather_rule_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NumberRow {
    #[serde(rename = "ID", default)]
    id: u32,
    #[serde(default)]
    flower_num: u32,
    #[serde(default)]
    wood_num: u32,
    #[serde(default)]
    stone_num: u32,
    #[serde(default)]
    butterfly_num: u32,
    #[serde(default)]
    water_num: u32,
    #[serde(default)]
    pick_num: u32,
    #[serde(rename = "LuckyFinishflowerNum", default)]
    lucky_flower: u32,
    #[serde(rename = "LuckyFinishwoodNum", default)]
    lucky_wood: u32,
    #[serde(rename = "LuckyFinishstoneNum", default)]
    lucky_stone: u32,
    #[serde(rename = "LuckyFinishbutterflyNum", default)]
    lucky_butterfly: u32,
    #[serde(rename = "LuckyFinishwaterNum", default)]
    lucky_water: u32,
    #[serde(rename = "LuckyFinishpickNum", default)]
    lucky_pick: u32,
}

impl NumberRow {
    fn allowance(&self) -> Allowance {
        [
            (self.flower_num, self.lucky_flower),
            (self.wood_num, self.lucky_wood),
            (self.stone_num, self.lucky_stone),
            (self.butterfly_num, self.lucky_butterfly),
            (self.water_num, self.lucky_water),
            (self.pick_num, self.lucky_pick),
        ]
    }
}
