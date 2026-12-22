//! An event's dungeon (the Snow Dome Gingerbread House): entered while the event runs, its chests,
//! the last one paid with a ticket on every visit, its snowmen's drops, its objectives, and
//! everyone starting over when it runs again.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bugfield::gamedata::GameData;
use bugfield::gamedata::dungeons::{Event, GINGERBREAD_HOUSE as HOUSE};
use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, PlayerRow, System};
use prost::Message;

use crate::aberrant_fields::{collect, enter, exit, finish, open, view};
use crate::common::{
    Client, TestServer, data_dir, give, held, held_in, login, next_named, reply_named,
    server_on_data, settings, try_named,
};

/// Its chests by index: 0 and 1 sealed, 2 to 6 in the open, 7 hidden, 8 the ticket's.
const HIDDEN: u32 = 7;
const TICKET_CHEST: u32 = 8;
const STARS: u32 = 7;
/// Its objectives' ids: the boss, seven chests, four Gingerbread Minions, seven stars.
const OBJECTIVES: [(u32, u64); 4] = [
    (20_200_601, 1),
    (20_200_602, 7),
    (20_200_603, 4),
    (20_200_604, 7),
];
const A_BOSS: u32 = 1010;
const MINION: u32 = 1202;

const TICKET: u32 = 6037;
const SANTA_HAT: u32 = 6013;
const SNOWBALL: u32 = 5_054_003;
const BELL: u32 = 5_043_109;
const GOLD: u32 = 101;
const STARSTONES: u32 = 102;

const DAY: i64 = 86_400;
const OK: i32 = Status::Ok as i32;
const GONE: i32 = Status::TreasureBoxNotExist as i32;

/// The game data with the dungeon running from `opens` to `closes`, counted from now.
fn at(opens: i64, closes: i64) -> Arc<GameData> {
    let mut data = GameData::load(&data_dir().join("cfg"), 28_800).unwrap();
    let now = unix_now();
    data.dungeons.get_mut(&HOUSE).unwrap().event = Some(Event {
        opens: now + opens,
        closes: now + closes,
    });
    Arc::new(data)
}

/// The same from a day ago to a day from now, loaded once.
fn open_now() -> Arc<GameData> {
    static DATA: OnceLock<Arc<GameData>> = OnceLock::new();
    DATA.get_or_init(|| at(-DAY, DAY)).clone()
}

/// A server with this game data and one player.
async fn house(
    data: Arc<GameData>,
    prepare: impl FnOnce(&Db, &PlayerRow),
) -> (TestServer, PlayerRow, String) {
    let db = Db::open_in_memory().unwrap();
    let (srv, mut players) = server_on_data(db, &["a"], settings(), data, |db, players| {
        prepare(db, &players[0]);
    })
    .await;
    let (player, token) = players.remove(0);
    (srv, player, token)
}

/// The same while the event runs, with this many tickets, the player logged in.
async fn running(tickets: i64) -> (TestServer, Client) {
    let (srv, p, token) = house(open_now(), |db, p| {
        if tickets > 0 {
            give(db, p.player_id, TICKET, tickets);
        }
    })
    .await;
    let (c, _) = login(srv.gate, &p, &token).await;
    (srv, c)
}

/// (item, count) of what a chest shows or hands over, by item.
fn counts(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let mut counts: Vec<(u32, i64)> = (items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (m.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect();
    counts.sort_unstable();
    counts
}

async fn pick_up_all(c: &mut Client, index: u32) -> pb::TreasureBoxPickupRsp {
    c.send(&pb::TreasureBoxPickupReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        box_index: index,
        pick_index: -1,
        ..Default::default()
    })
    .await;
    reply_named(c, "TreasureBoxPickupRsp").await.msg()
}

async fn kill(c: &mut Client, monster_id: u32, monster_index: u32) {
    c.send(&pb::MonsterDeadReq {
        monster_id,
        monster_index,
    })
    .await;
    reply_named(c, "MonsterDeadRsp").await;
}

async fn claim(c: &mut Client) -> pb::DungeonTaskFinishRewardRsp {
    c.send(&pb::DungeonTaskFinishRewardReq { dungeon_id: HOUSE })
        .await;
    reply_named(c, "DungeonTaskFinishRewardRsp").await.msg()
}

/// The indexes an entry lists as open.
fn open_ones(rsp: &pb::DungeonEnterRsp) -> Vec<u32> {
    let open = pb::TreasureBoxState::Open as i32;
    (rsp.treasure_boxes.iter())
        .filter(|b| b.state == open)
        .map(|b| b.index)
        .collect()
}

/// A chest that pays between `least` and `most` of this item alone.
fn assert_pays(items: &[pb::ItemDetail], item: u32, least: i64, most: i64) {
    let got = counts(items);
    let [(paid, n)] = got[..] else {
        panic!("{got:?}");
    };
    assert_eq!(paid, item);
    assert!((least..=most).contains(&n), "{n} of {item}");
}

/// Asks for `num` of one kind of drop, as the client does after a won run.
async fn drops(c: &mut Client, reward_id: u32, num: u32) -> pb::GamePlayRewardRsp {
    c.send(&pb::GamePlayRewardReq { reward_id, num }).await;
    reply_named(c, "GamePlayRewardRsp").await.msg()
}

#[tokio::test]
async fn it_is_entered_only_while_the_event_runs() {
    for (opens, closes, status) in [
        (60, DAY, Status::ActivityClose),
        (-DAY, -60, Status::ActivityClose),
        (-60, 60, Status::Ok),
    ] {
        let (srv, p, token) = house(at(opens, closes), |_, _| {}).await;
        let (mut c, _) = login(srv.gate, &p, &token).await;
        assert_eq!(enter(&mut c, HOUSE).await.status, status as i32, "{opens}");
        let data = view(&mut c, HOUSE).await.dungeon_data.unwrap();
        assert_eq!(data.enter_times, u32::from(status == Status::Ok), "{opens}");
    }
}

#[tokio::test]
async fn entering_lists_its_nine_chests() {
    let (_srv, mut c) = running(0).await;
    let entry = enter(&mut c, HOUSE).await;
    let listed: Vec<_> = (entry.treasure_boxes.iter())
        .map(|b| (b.index, b.box_id))
        .collect();
    let mut want: Vec<_> = (0..8).map(|i| (i, 960_010_601 + i)).collect();
    want.push((TICKET_CHEST, 39_600_106));
    assert_eq!(listed, want);
    assert!(open_ones(&entry).is_empty());
}

#[tokio::test]
async fn each_chest_pays_what_its_kind_holds_once() {
    let (_srv, mut c) = running(0).await;
    enter(&mut c, HOUSE).await;
    for index in 0..=HIDDEN {
        let (item, least, most) = match index {
            0 | 1 => (SANTA_HAT, 10, 10),
            HIDDEN => (BELL, 1, 1),
            _ => (SNOWBALL, 3, 5),
        };
        let chest = open(&mut c, index).await;
        assert_eq!(chest.status, OK, "{index}");
        assert_pays(&chest.items, item, least, most);
        let taken = pick_up_all(&mut c, index).await;
        assert_eq!(taken.status, OK, "{index}");
        let main_pack = pb::item_detail::PackType::Inventory as i32;
        assert!(taken.items.iter().all(|i| i.pack_type == main_pack));
        assert_eq!(open(&mut c, index).await.status, GONE, "{index} again");
    }
    assert_eq!(open(&mut c, 9).await.status, GONE, "no chest 9");
    let data = view(&mut c, HOUSE).await.dungeon_data.unwrap();
    assert!(data.is_open_secret_box);
    exit(&mut c).await;
    let again = enter(&mut c, HOUSE).await;
    assert_eq!(open_ones(&again), (0..=HIDDEN).collect::<Vec<_>>());
}

/// Its last chest shows once the dungeon was finished, costs one ticket, and is back on the
/// next visit.
#[tokio::test]
async fn the_last_chest_takes_a_ticket_on_every_visit() {
    let (_srv, mut c) = running(2).await;
    for left in [1, 0] {
        let entry = enter(&mut c, HOUSE).await;
        assert!(open_ones(&entry).is_empty(), "{left} left");
        let early = open(&mut c, TICKET_CHEST).await;
        assert_eq!(early.status, Status::DungeonCantReward as i32);
        finish(&mut c).await;
        let notice = next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
        let shown: pb::DungeonOpenFinalBoxNotice = notice.msg();
        assert_eq!(shown.dungeon_id, HOUSE);

        let chest = open(&mut c, TICKET_CHEST).await;
        assert_eq!(chest.status, OK);
        assert_pays(&chest.items, SANTA_HAT, 7, 15);
        let pack = next_named(&mut c, "PackNotice").await.msg();
        assert_eq!(held_in(&pack, TICKET), left, "one ticket paid");

        let still = open(&mut c, TICKET_CHEST).await;
        assert_eq!(counts(&still.items), counts(&chest.items), "still shown");
        let taken = pick_up_all(&mut c, TICKET_CHEST).await;
        assert_eq!(taken.status, OK);
        assert_eq!(counts(&taken.items), counts(&chest.items));
        assert_eq!(open(&mut c, TICKET_CHEST).await.status, GONE, "once a run");
        exit(&mut c).await;
    }
    enter(&mut c, HOUSE).await;
    finish(&mut c).await;
    let without = open(&mut c, TICKET_CHEST).await;
    assert_eq!(without.status, Status::ItemNotEnough as i32);
    assert!(without.items.is_empty());
    assert_eq!(pick_up_all(&mut c, TICKET_CHEST).await.status, GONE);
}

/// The last chest's contents reach the bag though the player leaves without picking them up.
#[tokio::test]
async fn what_a_ticket_paid_for_is_never_lost() {
    let (srv, p, token) = house(open_now(), |db, p| give(db, p.player_id, TICKET, 1)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    enter(&mut c, HOUSE).await;
    finish(&mut c).await;
    let chest = open(&mut c, TICKET_CHEST).await;
    exit(&mut c).await; // Not picked up
    drop(c);
    let (_c, frames) = login(srv.gate, &p, &token).await;
    for (item, n) in counts(&chest.items) {
        assert_eq!(held(&frames, item), n, "{item} in the bag");
    }
    assert_eq!(held(&frames, TICKET), 0);
}

#[tokio::test]
async fn a_field_without_a_ticket_chest_tells_of_none() {
    let (_srv, mut c) = running(1).await;
    enter(&mut c, crate::aberrant_fields::FIELD).await;
    finish(&mut c).await;
    let notice = try_named(&mut c, "DungeonOpenFinalBoxNotice", 300).await;
    assert!(notice.is_none());
}

/// The drops of a won run, of any kind, up to the fourteen snowmen; also after leaving.
#[tokio::test]
async fn a_won_runs_snowmen_pay_what_they_dropped() {
    let (_srv, mut c) = running(0).await;
    let refused = Status::DungeonCantReward as i32;
    assert_eq!(drops(&mut c, 1103, 1).await.status, refused, "not entered");
    enter(&mut c, HOUSE).await;
    assert_eq!(drops(&mut c, 1103, 1).await.status, refused, "not won");
    finish(&mut c).await;
    for (kind, num, item, n) in [
        (1102, 3, GOLD, 19_998),
        (1103, 4, SANTA_HAT, 4),
        (1104, 5, SNOWBALL, 5),
    ] {
        let paid = drops(&mut c, kind, num).await;
        assert_eq!((paid.status, counts(&paid.items)), (OK, vec![(item, n)]));
    }
    assert_eq!(drops(&mut c, 1103, 0).await.status, Status::BadReq as i32);
    let limit = Status::GamePlayRewardLimit as i32;
    let more = drops(&mut c, 1103, 3).await;
    assert_eq!((more.status, more.items.len()), (limit, 0), "two are left");
    finish(&mut c).await;
    assert_eq!(drops(&mut c, 1103, 3).await.status, limit, "the same run");
    exit(&mut c).await;
    assert_eq!(
        drops(&mut c, 1103, 2).await.status,
        OK,
        "asked for on leaving"
    );
    assert_eq!(drops(&mut c, 1103, 1).await.status, limit);
}

/// They stand again on every visit, and only here.
#[tokio::test]
async fn the_snowmen_stand_again_on_every_visit() {
    let (_srv, mut c) = running(0).await;
    for visit in 1..=2 {
        enter(&mut c, HOUSE).await;
        finish(&mut c).await;
        assert_eq!(drops(&mut c, 1104, 14).await.status, OK, "visit {visit}");
        exit(&mut c).await;
    }
    enter(&mut c, HOUSE).await;
    finish(&mut c).await;
    exit(&mut c).await;
    enter(&mut c, crate::aberrant_fields::FIELD).await;
    let refused = Status::DungeonCantReward as i32;
    assert_eq!(
        drops(&mut c, 1104, 1).await.status,
        refused,
        "another dungeon"
    );
    finish(&mut c).await;
    assert_eq!(drops(&mut c, 1104, 1).await.status, refused, "has none");
}

/// The hidden chest and the ticket's leave the count of chests alone.
#[tokio::test]
async fn every_objective_done_pays_its_starstones_once() {
    let (_srv, mut c) = running(1).await;
    enter(&mut c, HOUSE).await;
    kill(&mut c, A_BOSS, 0).await;
    finish(&mut c).await;
    for index in 1..=4 {
        kill(&mut c, MINION, index).await;
    }
    for star in 0..STARS {
        assert_eq!(collect(&mut c, star).await.status, OK, "star {star}");
    }
    let beyond = collect(&mut c, STARS).await.status;
    assert_eq!(beyond, Status::CfgNotFound as i32);
    for index in [HIDDEN, TICKET_CHEST, 0, 1, 2, 3, 4, 5] {
        assert_eq!(open(&mut c, index).await.status, OK, "chest {index}");
    }
    let short = claim(&mut c).await.status;
    assert_eq!(
        short,
        Status::NotFinishAllTask as i32,
        "six chests of seven"
    );
    assert_eq!(open(&mut c, 6).await.status, OK);
    let mut done: Vec<_> = (view(&mut c, HOUSE).await.task_data_lst.iter())
        .map(|a| (a.achieve_id, a.count))
        .collect();
    done.sort_unstable();
    assert_eq!(done, OBJECTIVES);
    let paid = claim(&mut c).await;
    assert_eq!(
        (paid.status, counts(&paid.rewards)),
        (OK, vec![(STARSTONES, 30)])
    );
    let again = claim(&mut c).await.status;
    assert_eq!(again, Status::AlreadyGotReward as i32);
}

// --- running again --------------------------------------------------------------------------

/// The dungeon as a player left it who did everything `ago` seconds before now.
fn done(db: &Db, player: &PlayerRow, ago: i64) {
    let data = pb::DungeonData {
        dungeon_id: HOUSE,
        enter_times: 13,
        exit_times: 13,
        finish_times: 11,
        last_enter_time: unix_now() - ago,
        coins: (0..STARS).collect(),
        monsters: (0..5).collect(),
        is_open_secret_box: true,
        all_task_finished: true,
        task_finish_reward: pb::RewardStatus::Reward as i32,
        ..Default::default()
    };
    let (id, kind) = (player.player_id, i64::from(HOUSE));
    db.put_dungeon(id, HOUSE, &data.encode_to_vec()).unwrap();
    for (objective, count) in OBJECTIVES {
        let a = pb::Achieve {
            achieve_id: objective,
            count,
        };
        db.put_record(
            id,
            System::DungeonObjectives,
            kind,
            objective.into(),
            &a.encode_to_vec(),
        )
        .unwrap();
    }
    for index in 0..=HIDDEN {
        db.put_record(id, System::DungeonChests, kind, index.into(), &[])
            .unwrap();
    }
}

/// Whether the player's record is as `done` left it, or empty.
async fn kept(c: &mut Client) -> bool {
    let v = view(c, HOUSE).await;
    let data = v.dungeon_data.unwrap();
    if data.enter_times == 13 {
        assert_eq!((data.coins.len(), v.task_data_lst.len()), (7, 4));
        return true;
    }
    let empty = pb::DungeonData {
        dungeon_id: HOUSE,
        ..Default::default()
    };
    assert_eq!((data, v.task_data_lst.len()), (empty, 0));
    false
}

#[tokio::test]
async fn everyone_starts_over_when_it_runs_again() {
    let year = 365 * DAY;
    let (srv, p, token) = house(open_now(), |db, p| done(db, p, year)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    assert!(!kept(&mut c).await);
    let entry = enter(&mut c, HOUSE).await;
    assert_eq!(entry.dungeon_data.as_ref().unwrap().enter_times, 1);
    assert!(open_ones(&entry).is_empty());
    assert_eq!(open(&mut c, 0).await.status, OK);
    assert_eq!(collect(&mut c, 0).await.status, OK);
    let claimed = claim(&mut c).await.status;
    assert_eq!(claimed, Status::NotFinishAllTask as i32);
    exit(&mut c).await;
    drop(c);

    // Once: what is done in this run stays.
    let (mut c, _) = login(srv.gate, &p, &token).await;
    let again = enter(&mut c, HOUSE).await;
    assert_eq!(open_ones(&again), [0]);
    let data = again.dungeon_data.unwrap();
    assert_eq!((data.enter_times, data.coins), (2, vec![0]));
}

#[tokio::test]
async fn what_was_done_in_this_run_or_before_a_closed_one_stays() {
    for (opens, closes, ago) in [(-DAY, DAY, 60), (-DAY, -60, 9 * DAY), (DAY, 2 * DAY, DAY)] {
        let (srv, p, token) = house(at(opens, closes), |db, p| done(db, p, ago)).await;
        let (mut c, _) = login(srv.gate, &p, &token).await;
        assert!(kept(&mut c).await, "from {opens} to {closes}, {ago} s ago");
    }
}

/// It opens while the player is online: they start over when they look at it.
#[tokio::test]
async fn it_starts_over_for_a_player_already_online() {
    let (srv, p, token) = house(at(20, DAY), |db, p| done(db, p, DAY)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    assert!(kept(&mut c).await, "not open yet");
    let since = Instant::now();
    while kept(&mut c).await {
        assert!(since.elapsed() < Duration::from_secs(40), "open by now");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
