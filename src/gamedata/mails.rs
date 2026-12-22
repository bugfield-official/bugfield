//! The game's own mails: how long each template is kept (Mail.json Day), and the birthdays some
//! of them are for (Birthdays.json, GlobalConfig Birthday_Email_Item).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::characters::Cost;
use super::items::Items;
use super::rows;

#[derive(Debug, Default)]
pub struct Mails {
    /// Template id -> days kept, 0 until deleted.
    keep: HashMap<u32, u32>,
    /// Characters by birthday (month, day).
    birthdays: HashMap<(u32, u32), Vec<u32>>,
    /// What the player gets for their own birthday.
    pub birthday_gift: Cost,
}

#[derive(Deserialize)]
struct MailRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "Day", default)]
    keep: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BirthdayRow {
    #[serde(rename = "ID")]
    character: u32,
    month: u32,
    day: u32,
}

impl Mails {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let keep = rows::<MailRow>(dir, "Mail.json", "Mail")?;
        let mut birthdays: HashMap<_, Vec<u32>> = HashMap::new();
        for b in rows::<BirthdayRow>(dir, "Birthdays.json", "Birthday")? {
            let on = birthdays.entry((b.month, b.day)).or_default();
            on.push(b.character);
        }
        let gift = items.global_cost("Birthday_Email_Item");
        Ok(Self {
            keep: keep.into_iter().map(|m| (m.id, m.keep)).collect(),
            birthdays,
            birthday_gift: vec![gift.context("GlobalConfig Birthday_Email_Item")?],
        })
    }

    /// The days a template is kept (0: until deleted); None for one the game lacks.
    pub fn days_kept(&self, template: u32) -> Option<u32> {
        self.keep.get(&template).copied()
    }

    /// The characters born on a day.
    pub fn born_on(&self, month: u32, day: u32) -> &[u32] {
        self.birthdays.get(&(month, day)).map_or(&[], Vec::as_slice)
    }
}
