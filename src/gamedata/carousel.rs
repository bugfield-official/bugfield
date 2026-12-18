//! The game's event carousel (game::carousel):
//!   Activity        every event in the table's order (the order the game's banner shows them
//!                   in), with its NewActivityType
//!   EventNames.json each event's English name (from the client's string tables); an event
//!                   without one has no name

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::rows;

/// An event the carousel may show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarouselEvent {
    /// The activity id the client knows it by.
    pub activity: u32,
    /// Activity.NewActivityType (EActivityType)
    pub kind: u32,
    /// Its English name; empty when the game has none.
    pub name: String,
}

#[derive(Debug, Default)]
pub struct Carousel {
    /// In the Activity table's order.
    pub events: Vec<CarouselEvent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ActivityRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_activity_type: u32,
}

#[derive(Deserialize)]
struct EventNames {
    names: HashMap<u32, String>,
}

impl Carousel {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("EventNames.json");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("{} (game data in data/cfg, see README)", path.display()))?;
        let mut names = serde_json::from_str::<EventNames>(&text)
            .with_context(|| path.display().to_string())?
            .names;
        let events = rows::<ActivityRow>(dir, "Activity.json", "Activity")?
            .into_iter()
            .map(|r| CarouselEvent {
                activity: r.id,
                kind: r.new_activity_type,
                name: names.remove(&r.id).unwrap_or_default(),
            })
            .collect();
        Ok(Self { events })
    }
}
