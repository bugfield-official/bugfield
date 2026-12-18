//! Posters (Poster.json, the game's "Imprints"): which Imprint Catalog entry each poster item
//! opens (Poster.IllustrationID). Only entries the catalog shows (PosterIllustration.IsShow)
//! ever open; the hidden ones are still entries, never open.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Debug, Default)]
pub struct Posters {
    /// Poster item -> the shown entry it opens.
    opens: BTreeMap<u32, u32>,
    /// Every entry, shown or not.
    entries: HashSet<u32>,
}

impl Posters {
    pub fn load(dir: &Path) -> Result<Self> {
        let illustrations = rows::<Illustration>(dir, "Poster.json", "PosterIllustration")?;
        let shown: HashSet<u32> = (illustrations.iter())
            .filter(|r| r.is_show)
            .map(|r| r.id)
            .collect();
        let opens = rows::<Row>(dir, "Poster.json", "Poster")?
            .into_iter()
            .filter(|r| shown.contains(&r.illustration_id))
            .map(|r| (r.item_id, r.illustration_id))
            .collect();
        Ok(Self {
            opens,
            entries: illustrations.iter().map(|r| r.id).collect(),
        })
    }

    /// The entry a poster item opens, if the catalog shows one.
    pub fn opens(&self, item_id: u32) -> Option<u32> {
        self.opens.get(&item_id).copied()
    }

    /// Every poster item that opens an entry, with the entry.
    pub fn openers(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.opens.iter().map(|(&item, &entry)| (item, entry))
    }

    /// Whether the catalog has this entry, shown or not.
    pub fn is_entry(&self, entry: u32) -> bool {
        self.entries.contains(&entry)
    }
}

#[derive(Deserialize)]
struct Row {
    #[serde(rename = "ItemID")]
    item_id: u32,
    #[serde(rename = "IllustrationID")]
    illustration_id: u32,
}

#[derive(Deserialize)]
struct Illustration {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "IsShow", default)]
    is_show: bool,
}
