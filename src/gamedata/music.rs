//! Instruments and tunes: which furniture items are instruments (HomeItem MusicaItem) and the
//! parts of each tune (MusicNote: one row per part, GroupID = the tune). Both carry a
//! NewMusicCategory (none: guitar, 1 keyboard, 2 bass, 3 drums, 4 vocals); a part is played
//! on an instrument of its kind. Each part is also a bag item (tag MusicNote, same id), the
//! player's copy of it.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InstrumentRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_music_category: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NoteRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "GroupID", default)]
    group_id: u32,
    #[serde(default)]
    new_music_category: u32,
}

/// A part of a tune.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub tune: u32,
    pub category: u32,
}

#[derive(Debug, Default)]
pub struct Music {
    /// Instrument item -> its kind.
    instruments: HashMap<u32, u32>,
    /// Part (MusicNote id) -> its tune and kind.
    parts: HashMap<u32, Part>,
}

impl Music {
    pub fn load(dir: &Path) -> Result<Self> {
        let instruments = rows::<InstrumentRow>(dir, "HomeItem.json", "MusicaItem")?
            .into_iter()
            .map(|r| (r.id, r.new_music_category))
            .collect();
        let parts = rows::<NoteRow>(dir, "MusicNote.json", "MusicNote")?
            .into_iter()
            .map(|r| {
                let part = Part {
                    tune: r.group_id,
                    category: r.new_music_category,
                };
                (r.id, part)
            })
            .collect();
        Ok(Self { instruments, parts })
    }

    /// The kind of an instrument item, None if it is no instrument.
    pub fn instrument(&self, item_id: u32) -> Option<u32> {
        self.instruments.get(&item_id).copied()
    }

    pub fn part(&self, note_id: u32) -> Option<Part> {
        self.parts.get(&note_id).copied()
    }
}
