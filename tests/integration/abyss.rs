//! The abyss: teams saved per dungeon and tier; season goals need their clears.

use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{CHAR, Client, SECOND, game_data, login, next_named, server, server_with};

/// A stage of the permanent season (9000001) and its goal "clear it".
const STAGE: u32 = 99_030_001;
const CLEAR_GOAL: u32 = 17_010_001;

#[tokio::test]
async fn teams_are_saved_and_goals_wait_for_clears() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let team = pb::Team {
        char1: CHAR,
        char2: SECOND,
        char3: 0,
    };
    for (dungeon, index, status) in [
        (STAGE, 0, Status::Ok),
        (STAGE, 1, Status::BadReq), // A one-team stage
        (1, 0, Status::BadReq),     // No abyss dungeon
    ] {
        c.send(&pb::AbyssTeamUpdateReq {
            abyss_team: Some(team),
            dungeon_id: dungeon,
            team_index: index,
            ..Default::default()
        })
        .await;
        let r = next_named(&mut c, "AbyssTeamUpdateRsp")
            .await
            .msg::<pb::AbyssTeamUpdateRsp>();
        assert_eq!(r.status, status as i32, "dungeon {dungeon} team {index}");
    }
    c.send(&pb::AbyssInfoReq {}).await;
    let info = next_named(&mut c, "AbyssInfoRsp")
        .await
        .msg::<pb::AbyssInfoRsp>();
    let season = &info.abyss_info.unwrap().season_info[&9_000_001];
    assert_eq!(season.dungeon_info[&STAGE].abyss_teams, [team]);

    c.send(&pb::AbyssQuestRewardReq {
        season_id: 9_000_001,
        condition_id: CLEAR_GOAL,
    })
    .await;
    let r = next_named(&mut c, "AbyssQuestRewardRsp")
        .await
        .msg::<pb::AbyssQuestRewardRsp>();
    assert_eq!(r.status, Status::QuestNotFinish as i32, "not cleared yet");
}

/// The second team of a two-team stage starts where the first did: AbyssTeamSwitchRsp places
/// it at the level's spawn point in the same formation as DungeonEnterRsp.
#[tokio::test]
async fn the_second_team_starts_at_the_spawn_point() {
    let now = bugfield::log::unix_now();
    let data = game_data();
    let dungeon = data
        .abyss
        .seasons
        .values()
        .filter(|s| s.open_at(now))
        .flat_map(|s| &s.stages)
        .filter(|st| st.double_team)
        .map(|st| st.dungeon)
        .find(|d| {
            data.dungeons
                .get(d)
                .is_some_and(|d| data.team_spawn(d.scene_id).is_some())
        })
        .expect("an open two-team stage in a level with a known spawn point");
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (index, char1) in [(0, CHAR), (1, SECOND)] {
        c.send(&pb::AbyssTeamUpdateReq {
            abyss_team: Some(pb::Team {
                char1,
                char2: 0,
                char3: 0,
            }),
            dungeon_id: dungeon,
            team_index: index,
            ..Default::default()
        })
        .await;
        let r = next_named(&mut c, "AbyssTeamUpdateRsp")
            .await
            .msg::<pb::AbyssTeamUpdateRsp>();
        assert_eq!(r.status, Status::Ok as i32, "team {index}");
    }
    c.send(&pb::DungeonEnterReq {
        dungeon_id: dungeon,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    let enter = next_named(&mut c, "DungeonEnterRsp")
        .await
        .msg::<pb::DungeonEnterRsp>();
    let first = enter.team.unwrap().char1.unwrap();
    c.send(&pb::AbyssTeamSwitchReq::default()).await;
    let switch = next_named(&mut c, "AbyssTeamSwitchRsp")
        .await
        .msg::<pb::AbyssTeamSwitchRsp>();
    assert_eq!(switch.status, Status::Ok as i32);
    let second = switch.team.unwrap().char1.unwrap();
    assert_eq!(second.char_id, SECOND);
    assert!(first.pos.is_some(), "the entry has a spawn point");
    assert_eq!((second.pos, second.rot), (first.pos, first.rot));
}

/// A player's abyss record with these best times (ms): (season, tier 100/50/0, dungeon, time).
fn cleared(db: &Db, player_id: u32, runs: &[(u32, u32, u32, u32)]) {
    let mut info = pb::AbyssInfo {
        player_id,
        ..Default::default()
    };
    for &(season, tier, dungeon, ms) in runs {
        let s = info
            .season_info
            .entry(season)
            .or_insert_with(|| pb::AbyssSeasonInfo {
                season_id: season,
                ..Default::default()
            });
        let map = match tier {
            100 => &mut s.dungeon_info,
            50 => &mut s.dungeon_info_50,
            _ => &mut s.dungeon_info_0,
        };
        map.insert(
            dungeon,
            pb::AbyssDungeonInfo {
                dungeon_id: dungeon,
                finish_time: ms,
                ..Default::default()
            },
        );
    }
    db.put_record(player_id, System::Abyss, 0, 0, &info.encode_to_vec())
        .unwrap();
}

async fn claim(c: &mut Client, season_id: u32, condition_id: u32) -> pb::AbyssQuestRewardRsp {
    c.send(&pb::AbyssQuestRewardReq {
        season_id,
        condition_id,
    })
    .await;
    next_named(c, "AbyssQuestRewardRsp").await.msg()
}

/// Season 1 (dated, closed now: claims still count): stages 99030101-103 and the challenge
/// 99030104. Goals: 17100101-103 clear 1/2/3 stages (AbyssStageClear); 17100104-108 all three
/// stages within 900/800/700/600/500 s in total (AbyssTime), best time per stage over the tiers.
const SEASON_1: u32 = 1;
const PERMANENT: u32 = 9_000_001;

/// Each goal kind built: met or not by the record, the best time over the tiers, the challenge
/// stage not counted, exactly at a time limit and one ms over; a goal pays once (also after a
/// new login); no such season or goal: CFG_NOT_FOUND; nothing paid on any refusal.
#[tokio::test]
async fn season_goals_pay_once_when_met() {
    let (srv, players) = server_with(&["two", "all", "over"], |db, p| {
        // Two stages, the second's best in tier 50; the challenge does not count.
        cleared(
            db,
            p[0].player_id,
            &[
                (SEASON_1, 100, 99_030_101, 200_000),
                (SEASON_1, 100, 99_030_102, 250_000),
                (SEASON_1, 50, 99_030_102, 160_000),
                (SEASON_1, 0, 99_030_104, 100_000),
                (PERMANENT, 100, STAGE, 120_000),
            ],
        );
        // All three, 500 s in total exactly.
        cleared(
            db,
            p[1].player_id,
            &[
                (SEASON_1, 100, 99_030_101, 200_000),
                (SEASON_1, 50, 99_030_102, 160_000),
                (SEASON_1, 0, 99_030_103, 140_000),
            ],
        );
        // All three, one ms over 500 s.
        cleared(
            db,
            p[2].player_id,
            &[
                (SEASON_1, 100, 99_030_101, 200_000),
                (SEASON_1, 100, 99_030_102, 160_000),
                (SEASON_1, 100, 99_030_103, 140_001),
            ],
        );
    })
    .await;
    let cases: [&[(u32, u32, Status)]; 3] = [
        &[
            (SEASON_1, 17_100_101, Status::Ok),
            (SEASON_1, 17_100_102, Status::Ok),
            (SEASON_1, 17_100_103, Status::QuestNotFinish), // The challenge is no stage
            (SEASON_1, 17_100_104, Status::QuestNotFinish), // Not all stages: no total
            (PERMANENT, CLEAR_GOAL, Status::Ok),            // DungeonPass
            (PERMANENT, 17_010_002, Status::QuestNotFinish),
            (SEASON_1, 17_100_101, Status::BadReq), // Paid already
            (99, 17_100_101, Status::CfgNotFound),  // No such season
            (PERMANENT, 17_100_101, Status::CfgNotFound), // Another season's goal
            (SEASON_1, 0, Status::CfgNotFound),
        ],
        &[
            (SEASON_1, 17_100_103, Status::Ok),
            (SEASON_1, 17_100_104, Status::Ok),
            (SEASON_1, 17_100_108, Status::Ok), // 500 s: at the limit
        ],
        &[
            (SEASON_1, 17_100_103, Status::Ok),
            (SEASON_1, 17_100_107, Status::Ok), // 600 s
            (SEASON_1, 17_100_108, Status::QuestNotFinish), // 500.001 s
        ],
    ];
    for (i, cases) in cases.iter().enumerate() {
        let (mut c, _) = login(srv.gate, &players[i].0, &players[i].1).await;
        for &(season, goal, status) in *cases {
            let r = claim(&mut c, season, goal).await;
            assert_eq!(
                r.status, status as i32,
                "player {i}: season {season} goal {goal}"
            );
            assert_eq!(
                r.rewards.is_empty(),
                status != Status::Ok,
                "player {i}: goal {goal} pays only when met"
            );
        }
    }
    // Paid goals stay paid over a new login.
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for goal in [17_100_103, 17_100_104, 17_100_108] {
        assert_eq!(
            claim(&mut c, SEASON_1, goal).await.status,
            Status::BadReq as i32,
            "goal {goal} again"
        );
    }
}

/// The permanent season's star goals (AbyssStar, 17020001-012: 3, 6 ... 36 stars): a stage's
/// stars come from its best time against the stage's star timers (99030001: 200/150/100 s), as
/// for dungeon runs. Not built yet: the server refuses them MODULE_CLOSE today.
/// TODO: This test fails until the star goals are built.
#[tokio::test]
async fn star_goals_count_the_stars_of_the_best_times() {
    let (srv, players) = server_with(&["a"], |db, p| {
        cleared(db, p[0].player_id, &[(PERMANENT, 100, STAGE, 90_000)]); // 3 stars
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        claim(&mut c, PERMANENT, 17_020_002).await.status,
        Status::QuestNotFinish as i32,
        "6 stars: only 3"
    );
    let r = claim(&mut c, PERMANENT, 17_020_001).await;
    assert_eq!(
        (r.status, r.rewards.is_empty()),
        (Status::Ok as i32, false),
        "3 stars"
    );
}

/// Switching to the second team outside an abyss dungeon, or in one without a second team
/// saved, is refused BAD_REQ.
#[tokio::test]
async fn the_second_team_needs_an_abyss_run_and_a_saved_team() {
    let now = bugfield::log::unix_now();
    let data = game_data();
    let dungeon = data
        .abyss
        .seasons
        .values()
        .filter(|s| s.open_at(now))
        .flat_map(|s| &s.stages)
        .find(|st| st.double_team)
        .map(|st| st.dungeon)
        .expect("an open two-team stage");
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let switch = async |c: &mut Client| {
        c.send(&pb::AbyssTeamSwitchReq::default()).await;
        let r = next_named(c, "AbyssTeamSwitchRsp")
            .await
            .msg::<pb::AbyssTeamSwitchRsp>();
        (r.status, r.team.is_some())
    };
    assert_eq!(
        switch(&mut c).await,
        (Status::BadReq as i32, false),
        "in no dungeon"
    );
    c.send(&pb::AbyssTeamUpdateReq {
        abyss_team: Some(pb::Team {
            char1: CHAR,
            char2: 0,
            char3: 0,
        }),
        dungeon_id: dungeon,
        team_index: 0,
        ..Default::default()
    })
    .await;
    next_named(&mut c, "AbyssTeamUpdateRsp").await;
    c.send(&pb::DungeonEnterReq {
        dungeon_id: dungeon,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    let enter = next_named(&mut c, "DungeonEnterRsp")
        .await
        .msg::<pb::DungeonEnterRsp>();
    assert_eq!(enter.status, Status::Ok as i32);
    assert_eq!(
        switch(&mut c).await,
        (Status::BadReq as i32, false),
        "no second team saved"
    );
}
