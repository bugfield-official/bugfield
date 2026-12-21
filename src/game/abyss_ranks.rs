//! The abyss rankings: every player's total time per season and difficulty, kept in memory. They
//! are read from the players' abyss records at start (records Abyss 0/0) and follow each clear.
//!
//! Normal, Hard and Extreme (BONUS_100, BONUS_50, BONUS_0) rank the sum of the best times of the
//! season's stages, once all of them are cleared; CHALLENGE ranks the challenge stage's best
//! time. The fastest comes first, of equal ones the lower player id.
//!
//! The first SHOWN of Extreme carry their rank as a title over their head. Rankings and titles
//! are those of the season that started last, until the next one starts.

use std::collections::{BTreeMap, HashMap};

use crate::gamedata::abyss::{Abyss, Season};
use crate::proto::pb::{self, AbyssRankType as Tier};

/// How many players a ranking shows.
pub const SHOWN: usize = 50;

const TIERS: [Tier; 4] = [Tier::Bonus100, Tier::Bonus50, Tier::Bonus0, Tier::Challenge];

type Stages = HashMap<u32, pb::AbyssDungeonInfo>;

#[derive(Debug, Default)]
pub struct Rankings {
    /// Total time (ms) by player, per season and difficulty.
    totals: HashMap<(u32, Tier), HashMap<u32, u32>>,
    /// The season the titles are of, and the rank by player.
    titled: u32,
    titles: BTreeMap<u32, u32>,
}

/// A stage's best time, if it was cleared.
fn time(stages: &Stages, dungeon: u32) -> Option<u32> {
    stages
        .get(&dungeon)
        .map(|d| d.finish_time)
        .filter(|t| *t > 0)
}

/// What a player is ranked by in a difficulty, if they are.
fn total(season: &Season, s: &pb::AbyssSeasonInfo, tier: Tier) -> Option<u32> {
    let stages = match tier {
        Tier::Bonus100 => &s.dungeon_info,
        Tier::Bonus50 => &s.dungeon_info_50,
        Tier::Bonus0 => &s.dungeon_info_0,
        Tier::Challenge => {
            let challenge = season.stages.iter().find(|st| st.challenge)?.dungeon;
            return [&s.dungeon_info, &s.dungeon_info_50, &s.dungeon_info_0]
                .into_iter()
                .filter_map(|stages| time(stages, challenge))
                .min();
        }
    };
    let mut ranked = season.stages.iter().filter(|st| !st.challenge).peekable();
    ranked.peek()?;
    ranked.try_fold(0u32, |sum, st| {
        Some(sum.saturating_add(time(stages, st.dungeon)?))
    })
}

impl Rankings {
    pub fn new(
        abyss: &Abyss,
        now: i64,
        players: impl IntoIterator<Item = (u32, pb::AbyssInfo)>,
    ) -> Self {
        let mut all = Self::default();
        for (player, info) in players {
            for (id, s) in &info.season_info {
                if let Some(season) = abyss.seasons.get(id) {
                    all.enter(season, player, s);
                }
            }
        }
        if let Some(season) = abyss.ranked(now) {
            all.retitle(season.id);
        }
        all
    }

    /// Takes a player's times of a season as they are now.
    pub fn enter(&mut self, season: &Season, player: u32, s: &pb::AbyssSeasonInfo) {
        for tier in TIERS {
            if let Some(total) = total(season, s, tier) {
                let ranking = self.totals.entry((season.id, tier)).or_default();
                ranking.insert(player, total);
            }
        }
    }

    /// The first SHOWN players of a ranking and their total times.
    pub fn top(&self, season: u32, tier: Tier) -> Vec<(u32, u32)> {
        let ranking = self.totals.get(&(season, tier));
        let mut all: Vec<(u32, u32)> = (ranking.into_iter().flatten())
            .map(|(player, total)| (*player, *total))
            .collect();
        all.sort_unstable_by_key(|(player, total)| (*total, *player));
        all.truncate(SHOWN);
        all
    }

    /// Gives the titles out anew; the players whose rank changed, with the new one (0: none).
    pub fn retitle(&mut self, season: u32) -> Vec<(u32, u32)> {
        let new: BTreeMap<u32, u32> = (self.top(season, Tier::Bonus0).into_iter())
            .zip(1..)
            .map(|((player, _), rank)| (player, rank))
            .collect();
        let old = std::mem::replace(&mut self.titles, new);
        self.titled = season;
        let lost = (old.keys())
            .filter(|p| !self.titles.contains_key(p))
            .map(|p| (*p, 0));
        let changed = (self.titles.iter())
            .filter(|(p, rank)| old.get(p) != Some(rank))
            .map(|(p, rank)| (*p, *rank));
        lost.chain(changed).collect()
    }

    /// The rank a player carries as a title in this season, 0 for none.
    pub fn title(&self, season: u32, player: u32) -> u32 {
        if self.titled != season {
            return 0;
        }
        self.titles.get(&player).copied().unwrap_or(0)
    }
}
