//! The abyss: teams saved per dungeon and tier; season goals need their clears.

use std::collections::BTreeMap;

use bugfield::proto::pb::{self, AbyssRankType as Tier};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, PlayerRow, System};

use crate::common::{
    CHAR, Client, Frame, SECOND, TestServer, auto_join, befriend, game_data, login, login_main,
    next_named, server, server_with, try_named,
};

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
    let (srv, players) =
        server_with(&["a"], |db, p| cleared(db, p[0].player_id, &all_stages())).await;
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
pub fn cleared(db: &Db, player_id: u32, runs: &[(u32, u32, u32, u32)]) {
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
/// The permanent season's last stage: cleared, the dated seasons open.
const LAST: u32 = 99_030_012;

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

/// The permanent season's star goals (17020001-012: 3, 6 ... 36 stars): a stage's stars come from
/// its best time against its star timers, each limit still counting; every stage adds its own.
#[tokio::test]
async fn star_goals_count_the_stars_of_the_best_times() {
    let stages = &game_data().abyss.seasons[&PERMANENT].stages;
    let limit = |stage: usize, stars: usize| {
        let timers = &game_data().dungeons[&stages[stage].dungeon].star_timers;
        timers[stars - 1] * 1000
    };
    // The times of the first stages, one a stage, and the stars they make.
    let all_three: Vec<u32> = (0..12).map(|i| limit(i, 3)).collect();
    let mut one_short = all_three.clone();
    one_short[11] += 1;
    let cases: Vec<(Vec<u32>, u32)> = vec![
        (vec![], 0),
        (vec![limit(0, 1) + 1, limit(1, 2)], 2),
        (vec![limit(0, 1), limit(1, 2)], 3),
        (vec![limit(0, 2) + 1, limit(1, 3) + 1], 3),
        (vec![limit(0, 3), limit(1, 3)], 6),
        (one_short, 35),
        (all_three, 36),
    ];
    let names = ["a", "b", "c", "d", "e", "f", "g"];
    let (srv, players) = server_with(&names, |db, p| {
        for ((times, _), p) in cases.iter().zip(p) {
            let runs: Vec<_> = (stages.iter().zip(times))
                .map(|(stage, ms)| (PERMANENT, 100, stage.dungeon, *ms))
                .collect();
            cleared(db, p.player_id, &runs);
        }
    })
    .await;
    for ((_, stars), (player, token)) in cases.iter().zip(&players) {
        let (mut c, _) = login(srv.gate, player, token).await;
        for goal in 1..=12 {
            let r = claim(&mut c, PERMANENT, 17_020_000 + goal).await;
            let met = goal * 3 <= *stars;
            let status = if met {
                Status::Ok
            } else {
                Status::QuestNotFinish
            };
            assert_eq!(r.status, status as i32, "{} stars of {stars}", goal * 3);
            assert_eq!(r.rewards.is_empty(), !met, "{} stars of {stars}", goal * 3);
        }
    }
    let (mut c, _) = login(srv.gate, &players[6].0, &players[6].1).await;
    let again = claim(&mut c, PERMANENT, 17_020_012).await;
    assert_eq!(again.status, Status::BadReq as i32, "paid once");
}

/// The abyss goals among quests: by condition, how far and which status. Each is there once, by
/// itself, and says the same as its one condition.
fn goals(quests: &[pb::Quest]) -> BTreeMap<u32, (u32, i32)> {
    let mut all = BTreeMap::new();
    for q in quests {
        let [c] = &q.conditions[..] else { continue };
        if q.quest_id != 0 || !(17_000_000..17_300_000).contains(&c.condition_id) {
            continue;
        }
        let claimed = u32::from(q.status == FINISH);
        assert_eq!((c.status, q.complete_count), (q.status, claimed));
        let twice = all.insert(c.condition_id, (c.progress, q.status));
        assert_eq!(twice, None, "goal {}", c.condition_id);
    }
    all
}

/// The goals a player is shown at login.
async fn goals_at_login(
    srv: &TestServer,
    player: &(PlayerRow, String),
) -> BTreeMap<u32, (u32, i32)> {
    let (_, main, _) = login_main(srv.gate, &player.0, &player.1).await;
    goals(&main.quest_detail.unwrap().quests)
}

const OPEN: i32 = pb::QuestStatus::InProgress as i32;
const READY: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

/// Everyone is shown each goal of the permanent season (24) and of the dated one open now (9): how
/// far it is, whether it can be claimed, and once claimed that it was, also after a new login.
#[tokio::test]
async fn goals_are_shown_open_ready_and_claimed() {
    let (season, [one, two, _], _) = ranked_season();
    let (srv, players) = server_with(&["new", "some"], |db, p| {
        let runs = [
            (PERMANENT, 100, STAGE, 90_000),
            (season, 0, one, 1),
            (season, 50, two, 1),
        ];
        cleared(db, p[1].player_id, &runs);
    })
    .await;
    let new = goals_at_login(&srv, &players[0]).await;
    assert_eq!(new.len(), 24 + 9);
    assert!(new.values().all(|goal| *goal == (0, OPEN)));
    assert!(
        new.contains_key(&(17_200_001 + season * 100)),
        "this season's challenge"
    );

    let mut some = new.clone();
    some.extend([
        (CLEAR_GOAL, (1, READY)),
        (17_020_001, (3, READY)), // 3 stars of 3
        (17_100_101, (1, READY)), // 1 stage of 1
        (17_100_102, (2, READY)),
        (17_100_103, (2, OPEN)),
    ]);
    // Every other star goal has the 3 stars too.
    some.extend((17_020_002..=17_020_012).map(|goal| (goal, (3, OPEN))));
    assert_eq!(goals_at_login(&srv, &players[1]).await, some);

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for (of, goal) in [
        (PERMANENT, CLEAR_GOAL),
        (PERMANENT, 17_020_001),
        (season, 17_100_102),
    ] {
        assert_eq!(claim(&mut c, of, goal).await.status, Status::Ok as i32);
        some.get_mut(&goal).unwrap().1 = FINISH;
    }
    assert_eq!(goals_at_login(&srv, &players[1]).await, some, "claimed");
}

/// The dated seasons share their goals, and each starts anew: claims of an earlier season, made
/// here or before an import, count for that one only. The permanent season's stay claimed.
#[tokio::test]
async fn a_new_season_starts_with_no_goal_claimed() {
    let (season, [one, ..], _) = ranked_season();
    let (srv, players) = server_with(&["a"], |db, p| {
        let me = p[0].player_id;
        let runs = [
            (PERMANENT, 100, STAGE, 90_000),
            (SEASON_1, 100, 99_030_101, 1),
            (season, 100, one, 1),
        ];
        cleared(db, me, &runs);
        // As an import keeps them; the last is of a season that is over.
        for goal in [CLEAR_GOAL, 17_100_101, 17_100_103, 17_200_101] {
            let entry = pb::Quest {
                conditions: vec![pb::Condition {
                    condition_id: goal,
                    progress: 3,
                    status: FINISH,
                }],
                status: FINISH,
                complete_count: 1,
                ..Default::default()
            };
            db.put_record(me, System::Quests, 1, goal.into(), &entry.encode_to_vec())
                .unwrap();
        }
    })
    .await;
    let shown = goals_at_login(&srv, &players[0]).await;
    assert_eq!(shown.len(), 24 + 9, "none of a season that is over");
    assert_eq!(
        shown[&CLEAR_GOAL],
        (1, FINISH),
        "the permanent season's stays"
    );
    assert_eq!(shown[&17_100_101], (1, READY), "cleared again");
    assert_eq!(shown[&17_100_103], (1, OPEN));

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (of, goal, status) in [
        (PERMANENT, CLEAR_GOAL, Status::BadReq),
        (SEASON_1, 17_100_101, Status::Ok),
        (season, 17_100_101, Status::Ok),
        (SEASON_1, 17_100_101, Status::BadReq),
        (season, 17_100_101, Status::BadReq),
        (season, 17_100_103, Status::QuestNotFinish),
    ] {
        let r = claim(&mut c, of, goal).await;
        assert_eq!(r.status, status as i32, "season {of}, goal {goal}");
    }
}

/// A clear tells the player of the goals it moves, and of nothing when it moves none.
#[tokio::test]
async fn a_clear_tells_of_the_goals_it_moves() {
    let (_, [one, two, _], _) = ranked_season();
    let (srv, players) = server_with(&["a"], |db, p| {
        cleared(db, p[0].player_id, &[(PERMANENT, 100, LAST, 1)])
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    run(&mut c, one, Tier::Bonus100).await;
    let first = [
        (17_100_101, (1, READY)),
        (17_100_102, (1, OPEN)),
        (17_100_103, (1, OPEN)),
    ];
    assert_eq!(moved_goals(&mut c).await, BTreeMap::from(first));
    run(&mut c, one, Tier::Bonus0).await;
    assert_eq!(
        moved_goals(&mut c).await,
        BTreeMap::new(),
        "the same stage again"
    );
    run(&mut c, two, Tier::Bonus100).await;
    let second = [(17_100_102, (2, READY)), (17_100_103, (2, OPEN))];
    assert_eq!(moved_goals(&mut c).await, BTreeMap::from(second));
}

/// The abyss goals told of until nothing more comes for a while.
async fn moved_goals(c: &mut Client) -> BTreeMap<u32, (u32, i32)> {
    let mut all = BTreeMap::new();
    while let Some(f) = try_named(c, "QuestNotice", 200).await {
        all.extend(goals(&f.msg::<pb::QuestNotice>().quests));
    }
    all
}

/// The season ranked now, its three stages and its challenge.
fn ranked_season() -> (u32, [u32; 3], u32) {
    let season = (game_data().abyss.ranked(bugfield::log::unix_now())).unwrap();
    let of = |challenge| {
        (season.stages.iter())
            .filter(move |s| s.challenge == challenge)
            .map(|s| s.dungeon)
    };
    let stages: Vec<u32> = of(false).collect();
    (
        season.id,
        stages.try_into().unwrap(),
        of(true).next().unwrap(),
    )
}

/// Runs that open every stage of the permanent season and the one ranked now.
fn all_stages() -> Vec<(u32, u32, u32, u32)> {
    let (season, stages, _) = ranked_season();
    let permanent = game_data().abyss.seasons[&PERMANENT].stages.iter();
    (permanent.map(|stage| (PERMANENT, 100, stage.dungeon, 1)))
        .chain(stages.map(|stage| (season, 100, stage, 1)))
        .collect()
}

/// Each stage opens once the one before it is cleared, in any difficulty; a dated season's take
/// the permanent season's last one too, and a season that is over has none.
#[tokio::test]
async fn abyss_stages_open_one_after_another() {
    let (season, [one, two, three], challenge) = ranked_season();
    let second = game_data().abyss.seasons[&PERMANENT].stages[1].dungeon;
    let (last, over) = ((PERMANENT, 100, LAST, 1), 99_030_101);
    // The runs a player has, the stages open to them and those closed.
    let cases = [
        (vec![], vec![STAGE], vec![second, one, two, challenge, over]),
        (
            vec![(PERMANENT, 100, STAGE, 1), (season, 100, one, 1)],
            vec![second],
            vec![LAST, one, two],
        ),
        (vec![last], vec![one], vec![two, three, challenge]),
        (
            vec![last, (season, 0, one, 1)],
            vec![one, two],
            vec![three, challenge],
        ),
        (all_stages(), vec![one, two, three, challenge], vec![over]),
    ];
    let (srv, players) = server_with(&["a", "b", "c", "d", "e"], |db, p| {
        for ((runs, ..), p) in cases.iter().zip(p) {
            cleared(db, p.player_id, runs);
        }
    })
    .await;
    for (i, ((_, open, closed), (player, token))) in cases.iter().zip(&players).enumerate() {
        let (mut c, _) = login(srv.gate, player, token).await;
        for (stages, status) in [(closed, Status::DungeonUnlock), (open, Status::Ok)] {
            for &dungeon_id in stages {
                c.send(&pb::DungeonEnterReq {
                    dungeon_id,
                    char1: CHAR,
                    ..Default::default()
                })
                .await;
                let r: pb::DungeonEnterRsp = next_named(&mut c, "DungeonEnterRsp").await.msg();
                assert_eq!(r.status, status as i32, "player {i}, stage {dungeon_id}");
                assert_eq!(r.team.is_some(), status == Status::Ok);
            }
        }
    }
}

/// The ranking of a difficulty: each player and their total time.
async fn ranking(c: &mut Client, season_id: u32, tier: Tier) -> Vec<(u32, u32)> {
    c.send(&pb::AbyssAllServerRankReq {
        season_id,
        bonus_type: tier as i32,
    })
    .await;
    let r: pb::AbyssAllServerRankRsp = next_named(c, "AbyssAllServerRankRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    (r.rank_list.iter())
        .map(|r| (r.player_info.as_ref().unwrap().player_id, r.total_time))
        .collect()
}

/// Each difficulty has a ranking of its own, the fastest first: the sum of the three stages once
/// all are cleared, the challenge by itself. Players are listed online or not, as they are now;
/// the season asked for does not matter, and another season's times do not count.
#[tokio::test]
async fn rankings_sum_the_stages_of_each_difficulty() {
    let (season, [one, two, three], challenge) = ranked_season();
    let (srv, players) = server_with(&["a", "b", "c", "d"], |db, p| {
        let all = |tier, ms: [u32; 3]| {
            [one, two, three]
                .into_iter()
                .zip(ms)
                .map(move |(stage, ms)| (season, tier, stage, ms))
        };
        let runs: Vec<_> = (all(100, [30_000, 20_000, 10_000]))
            .chain(all(0, [50_000, 50_000, 50_000]))
            .chain([
                (season, 100, challenge, 9_000),
                (season, 0, challenge, 7_000),
            ])
            .collect();
        cleared(db, p[0].player_id, &runs);
        let runs: Vec<_> = (all(100, [10_000, 10_000, 10_000]))
            .chain(all(50, [40_000, 1, 1]))
            .collect();
        cleared(db, p[1].player_id, &runs);
        // Two stages of three, the challenge, and the third stage in another difficulty.
        let runs = [
            (season, 100, one, 1),
            (season, 100, two, 1),
            (season, 50, three, 1),
            (season, 100, challenge, 8_000),
        ];
        cleared(db, p[2].player_id, &runs);
        let old = [99_030_101, 99_030_102, 99_030_103, 99_030_104];
        cleared(
            db,
            p[3].player_id,
            &old.map(|stage| (SEASON_1, 100, stage, 1)),
        );
    })
    .await;
    let [a, b, c, _] = [0, 1, 2, 3].map(|i| players[i].0.player_id);
    let (mut client, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for asked in [season, SEASON_1, 0] {
        let normal = ranking(&mut client, asked, Tier::Bonus100).await;
        assert_eq!(normal, [(b, 30_000), (a, 60_000)], "season {asked}");
    }
    assert_eq!(
        ranking(&mut client, season, Tier::Bonus50).await,
        [(b, 40_002)]
    );
    assert_eq!(
        ranking(&mut client, season, Tier::Bonus0).await,
        [(a, 150_000)]
    );
    let fastest = ranking(&mut client, season, Tier::Challenge).await;
    assert_eq!(
        fastest,
        [(a, 7_000), (c, 8_000)],
        "the best over the difficulties"
    );
    client
        .send(&pb::AbyssAllServerRankReq {
            season_id: season,
            bonus_type: 4,
        })
        .await;
    let r: pb::AbyssAllServerRankRsp = next_named(&mut client, "AbyssAllServerRankRsp").await.msg();
    assert_eq!(r.status, Status::BadReq as i32, "no such ranking");
}

/// The friend ranking shows the season asked for: the player and each friend, online or not, with
/// a stage cleared in it, and their times. No strangers are in it.
#[tokio::test]
async fn the_friend_ranking_shows_friends_who_cleared_a_stage() {
    let (season, [one, ..], _) = ranked_season();
    let names = ["me", "online", "offline", "idle", "stranger"];
    let (srv, players) = server_with(&names, |db, p| {
        let id = |i: usize| p[i].player_id;
        for friend in 1..4 {
            befriend(db, id(0), id(friend), 0);
        }
        for i in [0, 1, 2, 4] {
            cleared(db, id(i), &[(season, 0, one, 1_000 + i as u32)]);
        }
        // A team saved without a clear, and a clear of another season.
        cleared(
            db,
            id(3),
            &[(season, 0, one, 0), (SEASON_1, 100, 99_030_101, 5_000)],
        );
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (_online, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let id = |i: usize| players[i].0.player_id;
    for (season_id, stage, expected) in [
        (
            season,
            one,
            vec![
                (id(0), true, 1_000),
                (id(1), true, 1_001),
                (id(2), false, 1_002),
            ],
        ),
        (SEASON_1, 99_030_101, vec![(id(3), false, 5_000)]),
        (99, one, vec![]),
        (0, one, vec![]),
    ] {
        c.send(&pb::AbyssFriendRankReq { season_id }).await;
        let r: pb::AbyssFriendRankRsp = next_named(&mut c, "AbyssFriendRankRsp").await.msg();
        assert_eq!(r.status, Status::Ok as i32);
        let shown: Vec<_> = (r.rank_list.iter())
            .map(|r| {
                let (card, s) = (
                    r.player_info.as_ref().unwrap(),
                    r.abyss_info.as_ref().unwrap(),
                );
                assert_eq!(s.season_id, season_id);
                let runs = if season_id == season {
                    &s.dungeon_info_0
                } else {
                    &s.dungeon_info
                };
                (card.player_id, card.is_online, runs[&stage].finish_time)
            })
            .collect();
        assert_eq!(shown, expected, "season {season_id}");
    }
}

/// Clears a stage in this difficulty.
async fn run(c: &mut Client, dungeon_id: u32, tier: Tier) {
    use pb::dungeon_operate_req::DungeonOperateType as Op;
    c.send(&pb::DungeonEnterReq {
        dungeon_id,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    let entered: pb::DungeonEnterRsp = next_named(c, "DungeonEnterRsp").await.msg();
    assert_eq!(entered.status, Status::Ok as i32);
    for op in [Op::Start, Op::End] {
        c.send(&pb::DungeonOperateReq {
            operate_type: op as i32,
            bonus_type: tier as i32,
        })
        .await;
        next_named(c, "DungeonOperateRsp").await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    c.send(&pb::DungeonFinishReq::default()).await;
    let finished: pb::DungeonFinishRsp = next_named(c, "DungeonFinishRsp").await.msg();
    assert_eq!(finished.status, Status::Ok as i32);
}

/// Hard and Extreme open stage by stage, with the stage cleared on Normal: before that no team is
/// saved for them and a run in them does not count. The challenge has no such tiers.
#[tokio::test]
async fn hard_and_extreme_open_with_normal() {
    let (season, [one, two, _], challenge) = ranked_season();
    let (srv, players) = server_with(&["a", "b"], |db, p| {
        cleared(db, p[0].player_id, &[(PERMANENT, 100, LAST, 1)]);
        cleared(db, p[1].player_id, &all_stages());
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let locked = Status::DungeonUnlock;
    for tier in [Tier::Bonus50, Tier::Bonus0] {
        assert_eq!(save_team(&mut c, one, tier).await, locked as i32);
        run(&mut c, one, tier).await;
        assert_eq!(
            times(&mut c, season, one).await,
            [0; 3],
            "{tier:?} does not count"
        );
    }
    assert_eq!(
        save_team(&mut c, one, Tier::Bonus100).await,
        Status::Ok as i32
    );
    run(&mut c, one, Tier::Bonus100).await;
    for tier in [Tier::Bonus50, Tier::Bonus0] {
        assert_eq!(save_team(&mut c, one, tier).await, Status::Ok as i32);
        assert_eq!(
            save_team(&mut c, two, tier).await,
            locked as i32,
            "the next stage"
        );
        run(&mut c, one, tier).await;
    }
    assert!(times(&mut c, season, one).await.iter().all(|ms| *ms > 0));

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for tier in [Tier::Bonus100, Tier::Bonus0, Tier::Challenge] {
        assert_eq!(
            save_team(&mut c, challenge, tier).await,
            Status::Ok as i32,
            "{tier:?}"
        );
    }
}

async fn save_team(c: &mut Client, dungeon_id: u32, tier: Tier) -> i32 {
    c.send(&pb::AbyssTeamUpdateReq {
        abyss_team: Some(pb::Team {
            char1: CHAR,
            ..Default::default()
        }),
        dungeon_id,
        bonus_type: tier as i32,
        ..Default::default()
    })
    .await;
    let r: pb::AbyssTeamUpdateRsp = next_named(c, "AbyssTeamUpdateRsp").await.msg();
    r.status
}

/// A stage's times on Normal, Hard and Extreme, 0 for not cleared.
async fn times(c: &mut Client, season: u32, stage: u32) -> [u32; 3] {
    c.send(&pb::AbyssInfoReq {}).await;
    let r: pb::AbyssInfoRsp = next_named(c, "AbyssInfoRsp").await.msg();
    let info = r.abyss_info.unwrap();
    let s = info.season_info.get(&season).cloned().unwrap_or_default();
    [&s.dungeon_info, &s.dungeon_info_50, &s.dungeon_info_0]
        .map(|tier| tier.get(&stage).map_or(0, |d| d.finish_time))
}

/// The rank a player is told as their title.
async fn title(c: &mut Client) -> u32 {
    let told = next_named(c, "AbyssServerRankNotice").await;
    told.msg::<pb::AbyssServerRankNotice>().rank
}

/// The title in the frames of a login.
fn title_at_login(frames: &[Frame]) -> u32 {
    let told = frames.iter().find(|f| f.name == "AbyssServerRankNotice");
    told.unwrap().msg::<pb::AbyssServerRankNotice>().rank
}

/// Extreme's best carry their rank as a title: told at login, on the card others are shown, and
/// told anew to everyone whose rank a clear changes and to those who see them. A run counts for
/// the difficulty it was started in; one in another difficulty changes no title.
#[tokio::test]
async fn titles_follow_the_extreme_ranking() {
    let (season, [one, two, three], _) = ranked_season();
    let (srv, players) = server_with(&["a", "b", "c", "d"], |db, p| {
        let runs = [
            (PERMANENT, 100, LAST, 1),
            (season, 100, three, 1),
            (season, 0, one, 1),
            (season, 0, two, 1),
        ];
        cleared(db, p[0].player_id, &runs);
        for (i, ms) in [(1, 60_000), (2, 70_000)] {
            let runs = [one, two, three].map(|stage| (season, 0, stage, ms));
            cleared(db, p[i].player_id, &runs);
        }
    })
    .await;
    let (mut a, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(title_at_login(&frames), 0, "a stage is missing");
    let (mut b, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(title_at_login(&frames), 1);
    enter(&mut b).await;
    let (mut d, frames) = login(srv.gate, &players[3].0, &players[3].1).await;
    assert_eq!(title_at_login(&frames), 0);
    let ids = [0, 1, 2].map(|i| players[i].0.player_id);
    let shown = enter(&mut d).await;
    let card = shown.iter().find(|p| p.player_id == ids[1]).unwrap();
    assert_eq!(card.abyss_rank, 1, "on b's card");

    run(&mut a, three, Tier::Bonus50).await;
    assert!(
        try_named(&mut b, "AbyssServerRankNotice", 200)
            .await
            .is_none()
    );
    run(&mut a, three, Tier::Bonus0).await;
    assert_eq!(title(&mut a).await, 1);
    assert_eq!(title(&mut b).await, 2);
    assert_eq!(title_change(&mut d).await, (ids[1], 2), "seen by d");
    let extreme = ranking(&mut d, season, Tier::Bonus0).await;
    let order: Vec<u32> = extreme.iter().map(|(player, _)| *player).collect();
    assert_eq!(order, ids);
    let (_, frames) = login(srv.gate, &players[2].0, &players[2].1).await;
    assert_eq!(title_at_login(&frames), 3, "c was offline");
}

/// A hidden title is gone for others, for those who come later too, while its owner still has
/// it; a rank won meanwhile stays hidden until the title is shown again.
#[tokio::test]
async fn a_hidden_title_is_not_shown() {
    let (season, [one, two, three], _) = ranked_season();
    let (srv, players) = server_with(&["best", "watcher", "later"], |db, p| {
        cleared(db, p[0].player_id, &[(PERMANENT, 100, LAST, 1)]);
        cleared(
            db,
            p[0].player_id,
            &[one, two, three].map(|s| (season, 0, s, 60_000)),
        );
    })
    .await;
    let best = players[0].0.player_id;
    let (mut a, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(title_at_login(&frames), 1);
    enter(&mut a).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let rank_of = |shown: Vec<pb::ScenePlayer>| {
        let card = shown.into_iter().find(|p| p.player_id == best);
        card.unwrap().abyss_rank
    };
    assert_eq!(rank_of(enter(&mut b).await), 1);

    let hide_type = pb::HideType::AbyssRankType as i32;
    a.send(&pb::ChangeHideTypeReq { hide_type }).await;
    assert_eq!(title_change(&mut b).await, (best, 0));
    let (mut c, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    assert_eq!(rank_of(enter(&mut c).await), 0);
    a.send(&pb::ChangeHideTypeReq { hide_type }).await;
    assert_eq!(title_change(&mut b).await, (best, 1));

    a.send(&pb::ChangeHideTypeReq { hide_type }).await;
    assert_eq!(title_change(&mut b).await, (best, 0));
    drop(a);
    let (_a, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(title_at_login(&frames), 1, "the owner is still told");
}

/// Enters the field's public channel: the players shown there.
async fn enter(c: &mut Client) -> Vec<pb::ScenePlayer> {
    auto_join(c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let told = next_named(c, "SceneDataNotice").await;
    told.msg::<pb::SceneDataNotice>().data.unwrap().players
}

/// The next change of a title a player sees: whose, and the new rank.
async fn title_change(c: &mut Client) -> (u32, u32) {
    loop {
        let notice = next_named(c, "ServerSceneSyncDataNotice").await;
        for d in notice.msg::<pb::ServerSceneSyncDataNotice>().data {
            for s in d.server_data {
                if s.action_type == pb::SceneActionType::UpdateAbyssRank as i32 {
                    return (d.player_id, s.player.unwrap().abyss_rank);
                }
            }
        }
    }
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
    let (srv, players) =
        server_with(&["a"], |db, p| cleared(db, p[0].player_id, &all_stages())).await;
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
