//! The Monthly Pass (game::month_card, the client's MoonCard), from GlobalConfig:
//! MoonCard_Rveryday_Currency (each day's pay, "102:90") and MoonCard_MaxRemainingDay (the most
//! days a pass may have left).

use anyhow::{Context, Result};

use super::items::Items;

/// Days the Monthly Pass Activation Card (bag tag MonthlyCard) adds: its text, "Adds 30 days to
/// Monthly Pass activation time" (the table gives no number).
pub const ACTIVATION_DAYS: i64 = 30;

#[derive(Debug, Default, Clone, Copy)]
pub struct MonthCard {
    /// What each day of a running pass pays.
    pub daily: (u32, i64),
    /// The most days a pass may have left.
    pub max_days: i64,
}

impl MonthCard {
    pub fn load(items: &Items) -> Result<Self> {
        Ok(Self {
            daily: items
                .global_cost("MoonCard_Rveryday_Currency")
                .context("GlobalConfig MoonCard_Rveryday_Currency")?,
            max_days: items
                .global_number("MoonCard_MaxRemainingDay")
                .context("GlobalConfig MoonCard_MaxRemainingDay")?,
        })
    }
}
