//! The game's event banners as the launcher gets them (game::carousel): the dispatch's
//! `/bugfield/launcher` lists those anyone sees (the launcher logged out), the account
//! service's `/account/events` those a logged-in player's game shows.
//!
//!   {"events": [{"id", "name", "picture", "opens", "closes"}]}   in the Event page's order; opens
//!   and closes in unix seconds, null when the event has none
//!
//! An event's picture is its banner as the game draws it (its phone banner), the file
//! `<var>/notices/event-<id>.png` (exported from the client's UIActivity art), at
//! [public] notice_pictures. An event without that file is left out, and with no
//! notice_pictures there are no banners.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::config::Settings;
use crate::game::PlayerState;
use crate::game::carousel;
use crate::gamedata::GameData;

pub struct EventBanners {
    data: Arc<GameData>,
    /// [public] notice_pictures, without a closing `/`; None: not set.
    pictures: Option<String>,
    /// Where the pictures are: `<var>/notices`.
    folder: PathBuf,
}

impl EventBanners {
    pub fn new(settings: &Settings, data: Arc<GameData>) -> Self {
        EventBanners {
            data,
            pictures: (settings.public.get("notice_pictures"))
                .map(|p| p.trim_end_matches('/').to_owned())
                .filter(|p| !p.is_empty()),
            folder: settings.var.join("notices"),
        }
    }

    /// The banners at `now`, for `player` or for anyone.
    pub fn answer(&self, player: Option<&PlayerState>, now: i64) -> Value {
        let Some(base) = &self.pictures else {
            return json!({"events": []});
        };
        let events: Vec<Value> = carousel::banners(&self.data, player, now)
            .into_iter()
            .filter_map(|b| {
                let file = format!("event-{}.png", b.activity);
                self.folder.join(&file).is_file().then(|| {
                    json!({
                        "id": b.activity,
                        "name": b.name,
                        "picture": format!("{base}/{file}"),
                        "opens": b.opens,
                        "closes": b.closes,
                    })
                })
            })
            .collect();
        json!({ "events": events })
    }
}
