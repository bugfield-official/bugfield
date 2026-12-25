//! Pots and leaves (CollectionItem's CollectEmotionMoon rows): the spots of a map that free a
//! group of its moons when clicked. A spot's id names its map and its kind: 111mmnnn stands
//! there on each of the map's days, 112mmnnn only when drawn for the day (game::pots). The maps
//! mm are the fields 1 to 5, and from 50 on the maps from 1000 on.

use std::collections::{BTreeMap, HashMap};

use super::collections::Collectable;
use crate::proto::pb::ECollectionType;

/// A map's spots, by id.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Spots {
    pub fixed: Vec<u32>,
    pub drawn: Vec<u32>,
}

/// Map (scene id) -> its spots.
pub type Pots = BTreeMap<u32, Spots>;

pub fn load(collectables: &HashMap<u32, Collectable>) -> Pots {
    let mut pots = Pots::new();
    for (&id, item) in collectables {
        if item.kind != ECollectionType::CollectEmotionMoon as u32 {
            continue;
        }
        let spots = pots.entry(map_of(id)).or_default();
        match id / 100_000 {
            111 => spots.fixed.push(id),
            _ => spots.drawn.push(id),
        }
    }
    for spots in pots.values_mut() {
        spots.fixed.sort_unstable();
        spots.drawn.sort_unstable();
    }
    pots
}

fn map_of(id: u32) -> u32 {
    match id / 1000 % 100 {
        n @ 0..50 => n,
        n => 1000 + n - 50,
    }
}
