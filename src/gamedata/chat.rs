//! How fast and how repetitively a player may chat (Chat.json's Chat sheet, one row per channel
//! type): the client checks the same before it sends (UIChatSystem.IsChatSendTime, its own
//! "you're messaging too fast" and "repeated" tips), so only a changed client ever goes past it.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

/// One channel type's pace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// The least time between two messages (ms).
    pub interval_ms: i64,
    /// The same text at most this many times in `window_ms`, if the channel checks repeats.
    pub repeats: Option<Repeats>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repeats {
    pub times: u32,
    pub window_ms: i64,
}

#[derive(Debug, Default)]
pub struct ChatRules {
    /// Channel type (ChatChannelType) -> its pace.
    pace: HashMap<i32, Pace>,
}

impl ChatRules {
    pub fn load(dir: &Path) -> Result<Self> {
        let pace = rows::<Row>(dir, "Chat.json", "Chat")?
            .into_iter()
            .map(|r| {
                let repeats = r.enabled_repeating.then_some(Repeats {
                    times: r.repeated_times,
                    window_ms: i64::from(r.repeated_time) * 1000,
                });
                let interval_ms = i64::from(r.interval_seconds) * 1000;
                (
                    r.channel_type,
                    Pace {
                        interval_ms,
                        repeats,
                    },
                )
            })
            .collect();
        Ok(Self { pace })
    }

    /// A channel type's pace, if the table has one.
    pub fn pace(&self, channel_type: i32) -> Option<Pace> {
        self.pace.get(&channel_type).copied()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Row {
    #[serde(rename = "NewChannelType", default)]
    channel_type: i32,
    #[serde(default)]
    interval_seconds: u32,
    #[serde(rename = "EnabledRepeatting", default)]
    enabled_repeating: bool,
    #[serde(default)]
    repeated_times: u32,
    #[serde(default)]
    repeated_time: u32,
}
