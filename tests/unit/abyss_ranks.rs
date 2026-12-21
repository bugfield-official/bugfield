//! The abyss rankings (game::abyss_ranks): how many are shown, equal times, and the titles that
//! change.

use bugfield::game::abyss_ranks::{Rankings, SHOWN};
use bugfield::gamedata::abyss::{Abyss, Season, Stage};
use bugfield::proto::pb::{self, AbyssRankType as Tier};

/// A season of two stages and a challenge, their ids following the season's.
fn season(id: u32, start: i64) -> Season {
    let stage = |n, challenge| Stage {
        dungeon: id * 10 + n,
        double_team: false,
        challenge,
    };
    Season {
        id,
        start: Some(start),
        end: Some(start + 50),
        unlock: None,
        stages: vec![stage(1, false), stage(2, false), stage(3, true)],
        goals: vec![],
    }
}

/// A season's record with Extreme cleared in this total time, the second stage in 1 ms.
fn extreme(season: &Season, total: u32) -> pb::AbyssSeasonInfo {
    let mut s = pb::AbyssSeasonInfo::default();
    for (stage, finish_time) in season.stages.iter().zip([total - 1, 1]) {
        let run = pb::AbyssDungeonInfo {
            finish_time,
            ..Default::default()
        };
        s.dungeon_info_0.insert(stage.dungeon, run);
    }
    s
}

#[test]
fn a_ranking_shows_the_first_fifty_and_equal_times_by_player() {
    let (season, mut all) = (season(1, 0), Rankings::default());
    for player in (1..=60).rev() {
        all.enter(&season, player, &extreme(&season, 1_000 + player / 2));
    }
    let top = all.top(1, Tier::Bonus0);
    assert_eq!(top.len(), SHOWN);
    assert!(top.iter().map(|(player, _)| *player).eq(1..=50));
    assert_eq!(top[..3], [(1, 1_000), (2, 1_001), (3, 1_001)]);
    assert_eq!(all.retitle(1).len(), SHOWN);
    assert_eq!([1, 50, 51].map(|player| all.title(1, player)), [1, 50, 0]);
    for (id, tier) in [(1, Tier::Bonus100), (1, Tier::Challenge), (2, Tier::Bonus0)] {
        assert_eq!(all.top(id, tier), [], "season {id} {tier:?}");
    }

    // One more ahead: everyone moves down, the last loses the title.
    all.enter(&season, 60, &extreme(&season, 10));
    let changed = all.retitle(1);
    assert_eq!(changed.len(), SHOWN + 1);
    for expected in [(60, 1), (1, 2), (49, 50), (50, 0)] {
        assert!(changed.contains(&expected), "{expected:?}");
    }
    assert_eq!(all.retitle(1), [], "nothing new");
    // A better time that passes nobody.
    all.enter(&season, 60, &extreme(&season, 9));
    assert_eq!(all.retitle(1), []);
}

/// Titles are those of the season that started last, also after it ended; the next one starts
/// without any, and its first title takes the old ones away.
#[test]
fn titles_belong_to_the_season_that_started_last() {
    let (old, new) = (season(1, 100), season(2, 200));
    let abyss = Abyss {
        seasons: [old.clone(), new.clone()].map(|s| (s.id, s)).into(),
        ..Default::default()
    };
    let ranked = |now| abyss.ranked(now).map(|s| s.id);
    assert_eq!(
        [99, 100, 199, 200, 999].map(ranked),
        [None, Some(1), Some(1), Some(2), Some(2)]
    );
    let info = pb::AbyssInfo {
        season_info: [(1, extreme(&old, 500)), (77, extreme(&old, 1_000))].into(),
        ..Default::default()
    };
    let mut all = Rankings::new(&abyss, 160, [(7, info)]);
    assert_eq!((all.title(1, 7), all.title(2, 7)), (1, 0));
    all.enter(&new, 8, &extreme(&new, 900));
    assert_eq!(all.retitle(2), [(7, 0), (8, 1)]);
    assert_eq!((all.title(2, 7), all.title(2, 8)), (0, 1));
    assert_eq!(all.top(1, Tier::Bonus0), [(7, 500)], "still on record");
}
