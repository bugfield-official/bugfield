//! Side Jobs ("Part-Time Job" in the quest menu): Quest rows of EQuestType DailyQuest
//! (500101-500123), and how they are given out (GlobalConfig):
//!
//!   DayFiveQuestMaxNum        how many a player has open
//!   DayFiveQuestBonus1 to 3   [times, weekly, open]: a job of this bonus pays its reward that
//!                             many times over; how many such jobs a week may be claimed, and
//!                             how many of them are open at once

use anyhow::{Context, Result, ensure};

use super::items::Items;
use super::quests::Quests;
use crate::proto::pb::EQuestType;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Bonus {
    /// How many times over a job pays.
    pub times: u32,
    /// How many of its jobs pay so in a week.
    pub weekly: u32,
    /// How many of its jobs are open at once.
    pub open: u32,
}

#[derive(Debug, Default)]
pub struct SideJobs {
    /// Every job, in id order.
    pub quests: Vec<u32>,
    /// How many a player has open.
    pub open: usize,
    /// The bonuses, the highest first.
    pub bonuses: [Bonus; 3],
}

impl SideJobs {
    pub fn load(quests: &Quests, items: &Items) -> Result<Self> {
        let numbers = |key: &str| -> Result<Vec<u32>> {
            (items.global_numbers(key))
                .with_context(|| format!("GlobalConfig.json: no {key}"))?
                .into_iter()
                .map(|n| u32::try_from(n).with_context(|| format!("{key}: {n}")))
                .collect()
        };
        let bonus = |key: &str| -> Result<Bonus> {
            match numbers(key)?[..] {
                [times, weekly, open] if times > 0 => Ok(Bonus {
                    times,
                    weekly,
                    open,
                }),
                ref other => anyhow::bail!("{key}: {other:?} is no bonus"),
            }
        };
        let mut jobs: Vec<u32> = (quests.quests.values())
            .filter(|q| q.kind == EQuestType::DailyQuest as i32)
            .map(|q| q.id)
            .collect();
        jobs.sort_unstable();
        let open = (numbers("DayFiveQuestMaxNum")?.first().copied()).unwrap_or(0) as usize;
        ensure!(
            jobs.len() > open,
            "Quest.json: {} Side Jobs for {open} places",
            jobs.len()
        );
        Ok(Self {
            quests: jobs,
            open,
            bonuses: [
                bonus("DayFiveQuestBonus1")?,
                bonus("DayFiveQuestBonus2")?,
                bonus("DayFiveQuestBonus3")?,
            ],
        })
    }
}
