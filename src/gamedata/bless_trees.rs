//! The wishing trees (BlessingTree.json): each runs between its opening and closing time
//! (server time) with a layout of boxes (BlessingTreeInfo). A box costs ItemCount of ItemID
//! (Wish Stones, 125, on the regular trees; an event's currency on the event ones), gives
//! RewardItemCount of RewardItemID, and needs the box RelateBoxID opened first (none: the
//! tree's first box). 38 trees, 517 boxes, one first box each.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Result, ensure};
use serde::Deserialize;

use super::rows;
use super::shop::parse_time;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TreeRow {
    #[serde(rename = "ID")]
    id: u32,
    opening_time: Option<String>,
    closing_time: Option<String>,
    #[serde(rename = "BlessingTreeInfoID")]
    info_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LayoutRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "BlessingTreeInfoGroupInfo")]
    boxes: Vec<BoxRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BoxRow {
    #[serde(rename = "BoxID")]
    id: u32,
    #[serde(rename = "RelateBoxID")]
    needs: Option<u32>,
    #[serde(rename = "ItemID")]
    cost_item: u32,
    #[serde(rename = "ItemCount")]
    cost: i64,
    #[serde(rename = "RewardItemID")]
    reward_item: u32,
    #[serde(rename = "RewardItemCount")]
    reward: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeBox {
    pub id: u32,
    /// The box opened before it, None for the tree's first.
    pub needs: Option<u32>,
    pub cost: (u32, i64),
    pub reward: (u32, i64),
}

#[derive(Debug, Clone)]
pub struct Tree {
    pub id: u32,
    /// Unix seconds; None = no bound.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    pub boxes: HashMap<u32, TreeBox>,
}

impl Tree {
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|t| t <= now) && self.closes.is_none_or(|t| now <= t)
    }
}

#[derive(Debug, Default)]
pub struct BlessTrees {
    pub trees: BTreeMap<u32, Tree>,
}

impl BlessTrees {
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let mut layouts: HashMap<u32, Vec<BoxRow>> =
            rows::<LayoutRow>(dir, "BlessingTree.json", "BlessingTreeInfo")?
                .into_iter()
                .map(|l| (l.id, l.boxes))
                .collect();
        let mut trees = BTreeMap::new();
        for r in rows::<TreeRow>(dir, "BlessingTree.json", "BlessingTree")? {
            let Some(rows) = layouts.remove(&r.info_id) else {
                anyhow::bail!("BlessingTree {}: no layout {}", r.id, r.info_id);
            };
            let boxes: HashMap<u32, TreeBox> = rows
                .into_iter()
                .map(|b| {
                    let tb = TreeBox {
                        id: b.id,
                        needs: b.needs,
                        cost: (b.cost_item, b.cost),
                        reward: (b.reward_item, b.reward),
                    };
                    (b.id, tb)
                })
                .collect();
            for b in boxes.values() {
                ensure!(
                    b.needs.is_none_or(|n| boxes.contains_key(&n)),
                    "BlessingTree {}: box {} needs a box it lacks",
                    r.id,
                    b.id
                );
                ensure!(b.cost.1 > 0, "BlessingTree {}: box {} is free", r.id, b.id);
            }
            let when = |s: &Option<String>| s.as_deref().and_then(|s| parse_time(s, tz));
            trees.insert(
                r.id,
                Tree {
                    id: r.id,
                    opens: when(&r.opening_time),
                    closes: when(&r.closing_time),
                    boxes,
                },
            );
        }
        Ok(Self { trees })
    }

    /// The trees running at `now`.
    pub fn open_at(&self, now: i64) -> impl Iterator<Item = &Tree> {
        self.trees.values().filter(move |t| t.open_at(now))
    }
}
