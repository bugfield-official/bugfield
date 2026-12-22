//! The game's event carousel (game::carousel):
//!   Activity        every event in the order of its Index (the order the game's Event page
//!                   lists them in; those with the same one in the table's order), with its
//!                   NewActivityType and its OpeningTime / ClosingTime (server time), none: no
//!                   start or no end
//!   EventNames.json each event's English name (from the client's string tables); an event
//!                   without one has no name

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::rows;
use super::shop::parse_time;

/// An event the carousel may show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarouselEvent {
    /// The activity id the client knows it by.
    pub activity: u32,
    /// Activity.NewActivityType (EActivityType)
    pub kind: u32,
    /// Its English name; empty when the game has none.
    pub name: String,
    /// Its times in the table, unix seconds; None: no start or no end.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
}

impl CarouselEvent {
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|t| t <= now) && self.closes.is_none_or(|t| now <= t)
    }
}

#[derive(Debug, Default)]
pub struct Carousel {
    /// In the order of their Index, then the Activity table's.
    pub events: Vec<CarouselEvent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ActivityRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_activity_type: u32,
    #[serde(default)]
    index: i32,
    opening_time: Option<String>,
    closing_time: Option<String>,
}

#[derive(Deserialize)]
struct EventNames {
    names: HashMap<u32, String>,
}

impl Carousel {
    /// `tz`: the server time zone the table's times are in (seconds east of UTC).
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let time = |text: Option<String>| text.and_then(|s| parse_time(&s, tz));
        let path = dir.join("EventNames.json");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("{} (game data in data/cfg, see README)", path.display()))?;
        let mut names = serde_json::from_str::<EventNames>(&text)
            .with_context(|| path.display().to_string())?
            .names;
        let mut table = rows::<ActivityRow>(dir, "Activity.json", "Activity")?;
        table.sort_by_key(|r| r.index);
        let events = (table.into_iter())
            .map(|r| CarouselEvent {
                activity: r.id,
                kind: r.new_activity_type,
                name: names.remove(&r.id).unwrap_or_default(),
                opens: time(r.opening_time),
                closes: time(r.closing_time),
            })
            .collect();
        Ok(Self { events })
    }
}
