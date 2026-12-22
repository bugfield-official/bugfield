//! Aberrant Field objectives: kills (each spawn once), chests in the open and sealed, Yellow
//! Stars, each counted up to its target and told to the client (AchieveNotice); their progress
//! in DungeonView; the field's RewardID for completing them all, once (and not for finishing).

use bugfield::proto::{Status, pb};

use crate::aberrant_fields::{
    BOSS, FIELD, HIDDEN, SEALED, STARS, collect, enter, exit, open, view,
};
use crate::common::{Client, login, reply_named, server, try_named};

/// Field 11101's objectives (DungeonQuest 101) and their targets.
const BOSS_OBJECTIVE: u32 = 20_101_011; // 1 boss
const CHESTS_OBJECTIVE: u32 = 20_101_012; // 5 chests in the open or sealed
const PUFFER_OBJECTIVE: u32 = 20_101_013; // 4 SpikedPufferfish
const STARS_OBJECTIVE: u32 = 20_101_014; // 4 Yellow Stars
/// Monsters: the one that objective 20101013 counts, a boss, and another normal monster.
const PUFFERFISH: u32 = 1014;
const A_BOSS: u32 = 1010;
const ANOTHER: u32 = 1005;
/// What completing 11101's objectives pays (RewardID 3010141).
const PLAYER_EXP: u32 = 1;
const STARSTONES: u32 = 102;
const GOLD: u32 = 101;

/// The objective counts the AchieveNotices of the next moments carry, in order.
async fn counted(c: &mut Client) -> Vec<(u32, u64)> {
    let mut out = vec![];
    while let Some(f) = try_named(c, "AchieveNotice", 300).await {
        let n = f.msg::<pb::AchieveNotice>();
        out.extend(
            (n.achieves.iter())
                .filter(|a| a.achieve_id / 10 == BOSS_OBJECTIVE / 10)
                .map(|a| (a.achieve_id, a.count)),
        );
    }
    out
}

async fn kill(c: &mut Client, monster_id: u32, monster_index: u32) -> Vec<(u32, u64)> {
    c.send(&pb::MonsterDeadReq {
        monster_id,
        monster_index,
    })
    .await;
    let rsp = reply_named(c, "MonsterDeadRsp")
        .await
        .msg::<pb::MonsterDeadRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    counted(c).await
}

async fn claim(c: &mut Client, dungeon_id: u32) -> pb::DungeonTaskFinishRewardRsp {
    c.send(&pb::DungeonTaskFinishRewardReq { dungeon_id }).await;
    reply_named(c, "DungeonTaskFinishRewardRsp").await.msg()
}

async fn finish(c: &mut Client) -> pb::DungeonFinishRsp {
    c.send(&pb::DungeonFinishReq::default()).await;
    reply_named(c, "DungeonFinishRsp").await.msg()
}

/// The objectives a view lists, by id.
fn tasks(v: &pb::DungeonViewRsp) -> Vec<(u32, u64)> {
    let mut t: Vec<_> = (v.task_data_lst.iter())
        .map(|a| (a.achieve_id, a.count))
        .collect();
    t.sort_unstable();
    t
}

/// Every objective of 11101 but the Yellow Stars, done in one run.
async fn all_but_the_stars(c: &mut Client) {
    kill(c, A_BOSS, 0).await;
    for index in 1..=4 {
        kill(c, PUFFERFISH, index).await;
    }
    for chest in [0, 1, 2, 3, SEALED] {
        open(c, chest).await;
    }
    counted(c).await;
}

async fn all_stars(c: &mut Client) {
    for coin in 0..STARS {
        collect(c, coin).await;
    }
}

/// (item, count) of base items granted.
fn got(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let mut g: Vec<_> = (items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .filter_map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some((b.item_id, b.num)),
            _ => None,
        })
        .collect();
    g.sort_unstable();
    g
}

#[tokio::test]
async fn a_spawn_counts_once_and_a_count_stops_at_its_target() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    assert_eq!(kill(&mut c, PUFFERFISH, 3).await, [(PUFFER_OBJECTIVE, 1)]);
    assert!(
        kill(&mut c, PUFFERFISH, 3).await.is_empty(),
        "the same spawn"
    );
    for (index, n) in [(4, 2), (5, 3), (6, 4)] {
        assert_eq!(
            kill(&mut c, PUFFERFISH, index).await,
            [(PUFFER_OBJECTIVE, n)]
        );
    }
    assert!(kill(&mut c, PUFFERFISH, 7).await.is_empty(), "4 of 4");
    assert!(
        kill(&mut c, ANOTHER, 8).await.is_empty(),
        "no objective on it"
    );
    assert_eq!(kill(&mut c, A_BOSS, 0).await, [(BOSS_OBJECTIVE, 1)]);
    let v = view(&mut c, FIELD).await;
    assert_eq!(tasks(&v), [(BOSS_OBJECTIVE, 1), (PUFFER_OBJECTIVE, 4)]);
    let data = v.dungeon_data.unwrap();
    assert_eq!(data.monsters, [3, 4, 5, 6, 7, 8, 0], "every spawn killed");
    assert!(!data.all_task_finished);
}

#[tokio::test]
async fn a_spawn_killed_before_never_counts_again() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    kill(&mut c, PUFFERFISH, 3).await;
    exit(&mut c).await;
    let again = enter(&mut c, FIELD).await;
    assert_eq!(again.dungeon_data.unwrap().monsters, [3], "told on entry");
    assert!(kill(&mut c, PUFFERFISH, 3).await.is_empty());
    assert_eq!(kill(&mut c, PUFFERFISH, 4).await, [(PUFFER_OBJECTIVE, 2)]);
    exit(&mut c).await;
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        tasks(&view(&mut c, FIELD).await),
        [(PUFFER_OBJECTIVE, 2)],
        "kept"
    );
}

/// The boss and a sealed chest's guards have no number of their own (0): beaten after a guard,
/// or on a later visit, the boss still counts. The record holds the 0 once.
#[tokio::test]
async fn a_boss_counts_after_a_chests_guard() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    assert!(kill(&mut c, ANOTHER, 0).await.is_empty(), "a guard");
    assert!(kill(&mut c, ANOTHER, 0).await.is_empty(), "the other");
    exit(&mut c).await;
    enter(&mut c, FIELD).await;
    assert_eq!(kill(&mut c, A_BOSS, 0).await, [(BOSS_OBJECTIVE, 1)]);
    assert!(kill(&mut c, A_BOSS, 0).await.is_empty(), "at its target");
    assert_eq!(kill(&mut c, PUFFERFISH, 1).await, [(PUFFER_OBJECTIVE, 1)]);
    let data = view(&mut c, FIELD).await.dungeon_data.unwrap();
    assert_eq!(data.monsters, [0, 1]);
}

#[tokio::test]
async fn kills_count_only_in_their_own_field() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert!(
        kill(&mut c, PUFFERFISH, 3).await.is_empty(),
        "outside any dungeon"
    );
    enter(&mut c, 120_101).await; // A Sequence Field stage: no objectives
    assert!(kill(&mut c, PUFFERFISH, 3).await.is_empty());
    exit(&mut c).await;
    enter(&mut c, 11_102).await;
    kill(&mut c, PUFFERFISH, 3).await;
    kill(&mut c, A_BOSS, 0).await;
    exit(&mut c).await;
    assert!(
        view(&mut c, FIELD).await.task_data_lst.is_empty(),
        "nothing counted for 11101"
    );
}

#[tokio::test]
async fn chests_in_the_open_and_sealed_count_but_not_the_boss_or_hidden_one() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    open(&mut c, 0).await;
    assert_eq!(counted(&mut c).await, [(CHESTS_OBJECTIVE, 1)]);
    open(&mut c, 0).await;
    assert!(counted(&mut c).await.is_empty(), "shown again, not opened");
    for (chest, n) in [(1, 2), (2, 3), (3, 4), (SEALED, 5)] {
        open(&mut c, chest).await;
        assert_eq!(
            counted(&mut c).await,
            [(CHESTS_OBJECTIVE, n)],
            "chest {chest}"
        );
    }
    open(&mut c, HIDDEN).await;
    assert!(counted(&mut c).await.is_empty(), "the hidden chest");
    finish(&mut c).await;
    counted(&mut c).await;
    assert_eq!(open(&mut c, BOSS).await.status, Status::Ok as i32);
    assert!(counted(&mut c).await.is_empty(), "the boss chest");
    assert_eq!(tasks(&view(&mut c, FIELD).await), [(CHESTS_OBJECTIVE, 5)]);
}

#[tokio::test]
async fn yellow_stars_count_once_each() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    collect(&mut c, 2).await;
    assert_eq!(counted(&mut c).await, [(STARS_OBJECTIVE, 1)]);
    assert_eq!(
        collect(&mut c, 2).await.status,
        Status::AlreadyCollected as i32
    );
    assert!(counted(&mut c).await.is_empty());
    for (coin, n) in [(0, 2), (1, 3), (3, 4)] {
        collect(&mut c, coin).await;
        assert_eq!(counted(&mut c).await, [(STARS_OBJECTIVE, n)]);
    }
}

#[tokio::test]
async fn every_objective_complete_pays_the_fields_reward_once() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        claim(&mut c, FIELD).await.status,
        Status::NotFinishAllTask as i32,
        "never entered"
    );
    enter(&mut c, FIELD).await;
    all_but_the_stars(&mut c).await;
    let refused = claim(&mut c, FIELD).await;
    assert_eq!(
        (refused.status, refused.rewards.len()),
        (Status::NotFinishAllTask as i32, 0),
        "the Yellow Stars count too"
    );
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "nothing paid"
    );
    assert!(
        !view(&mut c, FIELD)
            .await
            .dungeon_data
            .unwrap()
            .all_task_finished
    );
    all_stars(&mut c).await;
    let v = view(&mut c, FIELD).await;
    assert!(v.dungeon_data.as_ref().unwrap().all_task_finished);
    assert_eq!(
        tasks(&v),
        [
            (BOSS_OBJECTIVE, 1),
            (CHESTS_OBJECTIVE, 5),
            (PUFFER_OBJECTIVE, 4),
            (STARS_OBJECTIVE, 4)
        ]
    );
    exit(&mut c).await;
    let paid = claim(&mut c, FIELD).await;
    assert_eq!(paid.status, Status::Ok as i32);
    let g = got(&paid.rewards);
    assert_eq!(g, [(PLAYER_EXP, 225), (GOLD, 1000), (STARSTONES, 60)]);
    assert_eq!(
        claim(&mut c, FIELD).await.status,
        Status::AlreadyGotReward as i32
    );
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    let data = view(&mut c, FIELD).await.dungeon_data.unwrap();
    assert_eq!(
        (data.all_task_finished, data.task_finish_reward),
        (true, pb::RewardStatus::Reward as i32),
        "kept"
    );
    assert_eq!(
        claim(&mut c, FIELD).await.status,
        Status::AlreadyGotReward as i32
    );
}

#[tokio::test]
async fn only_a_field_with_objectives_and_a_reward_can_be_claimed() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    for (dungeon, why) in [
        (12_345_678, "no such dungeon"),
        (120_101, "a Sequence Field stage: no objectives"),
        (99_031_901, "an abyss stage"),
        (531_101, "objectives without a reward"),
    ] {
        assert_eq!(
            claim(&mut c, dungeon).await.status,
            Status::CfgNotFound as i32,
            "{why}"
        );
    }
}

#[tokio::test]
async fn finishing_pays_a_reward_only_where_no_objectives_do() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    kill(&mut c, A_BOSS, 2).await;
    let fin = finish(&mut c).await;
    assert_eq!(fin.status, Status::Ok as i32);
    assert!(
        fin.rewards.is_empty(),
        "the boss chest is the clear's reward"
    );
    let data = fin.dungeon_data.unwrap();
    assert_eq!((data.finish_times, data.monsters), (1, vec![2]));
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "nothing granted"
    );
    exit(&mut c).await;
    // A dungeon without objectives still pays its RewardID on finishing.
    enter(&mut c, 9_600_101).await;
    let event = finish(&mut c).await;
    assert_eq!(event.status, Status::Ok as i32);
    assert!(!event.rewards.is_empty(), "RewardID 5040101");
    assert_eq!(event.dungeon_data.unwrap().monsters, [0]);
}
