//! Wish Fragments for play (game::play_rewards), tested with the client's own requests: a
//! Stamina spend (quick obtaining, a resource stage's final box or sweep) and a fishing cast,
//! each told by MoonQuestGamePlayRewardNotice. [fragments] sets the chances (common::settings:
//! off).

use bugfield::config::{FragmentSettings, Settings};
use bugfield::game::life::BASE;
use bugfield::game::periods::Period;
use bugfield::log::unix_now;
use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    CHAR, Client, Frame, give, give_weapon, held_in, login, login_pack, next_named, reply_named,
    server_on_settings, settings, try_named,
};

const FRAGMENT: u32 = 124;
const STAMINA: u32 = 10;
const ENERGY: u32 = 11;
const STAMINA_PLAY: u32 = 1103;
const FISHING_PLAY: u32 = 1111;
/// Quick obtaining 30 of these EXP books costs 15 Stamina (2 a Stamina at level 10).
const EXP_BOOK: u32 = 190;
/// Drills for New Records stage 1: its final box and sweep cost 30 Stamina.
const DRILLS_1: u32 = 120_101;
/// Fishing: Lv.1 bait, Fishing Pole, a Garden pond.
const BAIT: u32 = 5_021_001;
const ROD: u32 = 1_006_001;
const POND: u32 = 1_001;

fn with(stamina_percent: u32, fishing_percent: u32) -> Settings {
    Settings {
        fragments: FragmentSettings {
            stamina_percent,
            fishing_percent,
        },
        ..settings()
    }
}

/// A server with player "a", who has `stamina` Stamina.
async fn stamina_server(
    s: Settings,
    stamina: i64,
) -> (crate::common::TestServer, Client, Vec<Frame>) {
    let (srv, players) = server_on_settings(Db::open_in_memory().unwrap(), &["a"], s, |db, p| {
        give(db, p[0].player_id, STAMINA, stamina)
    })
    .await;
    let (c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    (srv, c, frames)
}

/// Quick obtaining `count` EXP books: its status, and the frames up to and including its reply.
async fn quick_obtain(c: &mut Client, count: u32) -> (i32, Vec<Frame>) {
    c.send(&pb::ItemSweepReq {
        item_id: EXP_BOOK,
        count,
        is_sweep: true,
    })
    .await;
    let frames = until_reply(c, "ItemSweepRsp").await;
    let status = frames.last().unwrap().msg::<pb::ItemSweepRsp>().status;
    (status, frames)
}

/// The frames up to and including the reply of this name.
async fn until_reply(c: &mut Client, name: &str) -> Vec<Frame> {
    let mut frames = Vec::new();
    loop {
        let f = c.recv_one().await;
        let done = f.name == name && f.head.packet_id.is_some();
        frames.push(f);
        if done {
            return frames;
        }
    }
}

/// The play rewards among these frames: (id, the fragments each gave).
fn rewards(frames: &[Frame]) -> Vec<(u32, i64)> {
    frames
        .iter()
        .filter(|f| f.name == "MoonQuestGamePlayRewardNotice")
        .map(|f| {
            let n = f.msg::<pb::MoonQuestGamePlayRewardNotice>();
            let pack = pb::PackNotice {
                items: n.rewards.clone(),
                ..Default::default()
            };
            assert_eq!(n.rewards.len(), 1, "fragments only");
            (n.id, held_in(&pack, FRAGMENT))
        })
        .collect()
}

#[tokio::test]
async fn a_stamina_spend_pays_20_before_the_reply() {
    let (_srv, mut c, frames) = stamina_server(with(100, 0), 100).await;
    let before = held_in(&login_pack(&frames), FRAGMENT);
    let (status, got) = quick_obtain(&mut c, 30).await;
    assert_eq!(status, Status::Ok as i32);
    assert_eq!(rewards(&got), vec![(STAMINA_PLAY, 20)], "15 Stamina spent");
    let names: Vec<&str> = got.iter().map(|f| f.name).collect();
    assert_eq!(
        &names[names.len() - 2..],
        &["MoonQuestGamePlayRewardNotice", "ItemSweepRsp"],
        "told before the reply"
    );
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(
        (held_in(&pack, STAMINA), held_in(&pack, FRAGMENT)),
        (85, before + 20),
        "the bag's notice carries both"
    );
}

#[tokio::test]
async fn one_reward_per_spend_however_small_or_large() {
    let (_srv, mut c, _) = stamina_server(with(100, 0), 200).await;
    // 180 books = 90 Stamina: still one reward.
    let (status, got) = quick_obtain(&mut c, 180).await;
    assert_eq!(status, Status::Ok as i32);
    assert_eq!(rewards(&got), vec![(STAMINA_PLAY, 20)]);
    // 2 books = 1 Stamina: the same reward.
    let (status, got) = quick_obtain(&mut c, 2).await;
    assert_eq!(status, Status::Ok as i32);
    assert_eq!(rewards(&got), vec![(STAMINA_PLAY, 20)], "1 Stamina spent");
    // And each spend its own.
    for _ in 0..3 {
        assert_eq!(
            rewards(&quick_obtain(&mut c, 30).await.1),
            vec![(STAMINA_PLAY, 20)]
        );
    }
}

#[tokio::test]
async fn a_refused_spend_or_none_set_pays_nothing() {
    // Refused: too little Stamina, a wrong request.
    let (_srv, mut c, _) = stamina_server(with(100, 0), 10).await;
    let (status, got) = quick_obtain(&mut c, 30).await;
    assert_eq!(status, Status::ItemNotEnough as i32);
    assert!(rewards(&got).is_empty());
    let (status, got) = quick_obtain(&mut c, 0).await;
    assert_eq!(status, Status::BadReq as i32);
    assert!(rewards(&got).is_empty());
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "nothing spent, nothing given"
    );

    // [fragments] stamina_percent 0: spends pay nothing.
    let (_srv, mut c, _) = stamina_server(with(0, 0), 100).await;
    for _ in 0..5 {
        let (status, got) = quick_obtain(&mut c, 30).await;
        assert_eq!(status, Status::Ok as i32);
        assert!(rewards(&got).is_empty());
    }
}

/// Under 100 in 100 a spend pays by chance: at 50, about half the time.
#[tokio::test]
async fn a_spend_pays_by_its_percent() {
    let (_srv, mut c, _) = stamina_server(with(50, 0), 1_000).await;
    let mut paid = 0;
    for _ in 0..40 {
        // 30 books = 15 Stamina.
        let (status, got) = quick_obtain(&mut c, 30).await;
        assert_eq!(status, Status::Ok as i32);
        paid += rewards(&got).len();
    }
    // None or all of 40 fair coin flips: about 2 in a trillion.
    assert!((1..40).contains(&paid), "{paid} of 40 paid");
}

#[tokio::test]
async fn a_resource_stages_final_box_and_sweep_pay_too() {
    let (_srv, mut c, _) = stamina_server(with(100, 0), 100).await;
    c.send(&pb::DungeonEnterReq {
        dungeon_id: DRILLS_1,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    reply_named(&mut c, "DungeonEnterRsp").await;
    c.send(&pb::DungeonFinishReq::default()).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    c.send(&pb::TreasureBoxOpenReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        ..Default::default()
    })
    .await;
    let opened = until_reply(&mut c, "TreasureBoxOpenRsp").await;
    assert_eq!(rewards(&opened), vec![(STAMINA_PLAY, 20)], "the box's 30");
    c.send(&pb::TreasureBoxOpenReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        ..Default::default()
    })
    .await;
    let again = until_reply(&mut c, "TreasureBoxOpenRsp").await;
    assert!(rewards(&again).is_empty(), "opening again spends nothing");
    c.send(&pb::DungeonExitReq::default()).await;
    reply_named(&mut c, "DungeonExitRsp").await;

    c.send(&pb::DungeonSweepReq {
        dungeon_id: DRILLS_1,
    })
    .await;
    let swept = until_reply(&mut c, "DungeonSweepRsp").await;
    assert_eq!(rewards(&swept), vec![(STAMINA_PLAY, 20)], "the sweep's 30");
}

/// A run of stage 1 asked to count `times` times (the start screen's ×2 / ×3; 1 asks nothing),
/// cleared and its final box opened: the frames up to and including the box's reply.
async fn box_run(c: &mut Client, times: i64) -> Vec<Frame> {
    if times > 1 {
        c.send(&pb::GenericGameAReq {
            generic_msg_id: 2, // DungeonMulti
            params: [i64::from(DRILLS_1), times]
                .map(|int_value| pb::CommonParam {
                    int_value,
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        })
        .await;
        let status = reply_named(c, "GenericGameARsp")
            .await
            .msg::<pb::GenericGameARsp>()
            .status;
        assert_eq!(status, Status::Ok as i32, "x{times} asked");
    }
    c.send(&pb::DungeonEnterReq {
        dungeon_id: DRILLS_1,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    reply_named(c, "DungeonEnterRsp").await;
    c.send(&pb::DungeonFinishReq::default()).await;
    next_named(c, "DungeonOpenFinalBoxNotice").await;
    c.send(&pb::TreasureBoxOpenReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        ..Default::default()
    })
    .await;
    let opened = until_reply(c, "TreasureBoxOpenRsp").await;
    let status = opened
        .last()
        .unwrap()
        .msg::<pb::TreasureBoxOpenRsp>()
        .status;
    assert_eq!(status, Status::Ok as i32, "x{times} box opened");
    c.send(&pb::DungeonExitReq::default()).await;
    reply_named(c, "DungeonExitRsp").await;
    opened
}

#[tokio::test]
async fn a_run_counting_several_times_pays_as_that_many_spends_in_one_notice() {
    let (_srv, mut c, _) = stamina_server(with(100, 0), 1_000).await;
    for (times, paid) in [(3, 60), (2, 40), (1, 20)] {
        let got = box_run(&mut c, times).await;
        assert_eq!(rewards(&got), vec![(STAMINA_PLAY, paid)], "x{times}");
    }
    // Off: no run pays, however many times it counts.
    let (_srv, mut c, _) = stamina_server(with(0, 0), 1_000).await;
    for times in [3, 2, 1] {
        assert!(
            rewards(&box_run(&mut c, times).await).is_empty(),
            "x{times}"
        );
    }
}

/// Each of a ×3 run's three spends has its own chance: at 50 in 100 some pay 20 or 40, not
/// only none or all 60.
#[tokio::test]
async fn each_counted_run_pays_by_its_own_chance() {
    let (_srv, mut c, _) = stamina_server(with(50, 0), 2_000).await;
    let mut partial = 0;
    for _ in 0..20 {
        let paid: i64 = rewards(&box_run(&mut c, 3).await)
            .iter()
            .map(|(_, n)| n)
            .sum();
        assert!([0, 20, 40, 60].contains(&paid), "{paid}");
        partial += usize::from(paid == 20 || paid == 40);
    }
    // 20 runs each all-or-none (1 in 4 for each): about 1 in a trillion.
    assert!(partial > 0, "every run paid none or all");
}

/// Fragments for play count toward the day's Wish Stones like any others: 40 held + 20 reach
/// the first step (60).
#[tokio::test]
async fn fragments_for_play_reach_the_days_wish_stone() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        with(100, 0),
        |db, p| {
            give(db, p[0].player_id, STAMINA, 100);
            give(db, p[0].player_id, FRAGMENT, 40);
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    quick_obtain(&mut c, 30).await;
    let update = next_named(&mut c, "DailyTaskUpdateNotice")
        .await
        .msg::<pb::DailyTaskUpdateNotice>();
    assert_eq!((update.today_converted, update.exchange_times_left), (1, 1));
}

fn angler(db: &Db, pid: u32, casts: i64) {
    let base = pb::LifeBaseInfo {
        life_type: LifeType::Fishing as i32,
        level: 1,
        proficiency_value: 0,
    };
    db.put_record(
        pid,
        System::Life,
        BASE,
        LifeType::Fishing as i64,
        &base.encode_to_vec(),
    )
    .unwrap();
    give(db, pid, BAIT, casts);
    give(db, pid, ENERGY, casts);
    give_weapon(db, pid, ROD, 22, 1000);
    let today = Period::Day.start_at(unix_now(), settings().time_zone.into());
    db.put_counter(pid, "energy_refilled", today).unwrap();
}

/// A server with an angler ready for `casts` casts.
async fn fishing_server(s: Settings, casts: i64) -> (crate::common::TestServer, Client) {
    let (srv, players) = server_on_settings(Db::open_in_memory().unwrap(), &["a"], s, |db, p| {
        angler(db, p[0].player_id, casts)
    })
    .await;
    let (c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    (srv, c)
}

/// One cast waited out: whether it caught anything, and the frames from its reply to its
/// result.
async fn cast(c: &mut Client) -> (bool, Vec<Frame>) {
    c.send(&pb::FishingReq {
        is_cancel: false,
        fishing_box_id: BAIT,
        fishing_rod_id: ROD,
        fishing_pond_id: POND,
    })
    .await;
    let r = reply_named(c, "FishingRsp").await.msg::<pb::FishingRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    let caught = !r.fishing_event_result.unwrap().fish_infos.is_empty();
    let mut frames = Vec::new();
    loop {
        let f = c.recv_one().await;
        let done = f.name == "FishingResultNotice";
        frames.push(f);
        if done {
            return (caught, frames);
        }
    }
}

#[tokio::test]
async fn every_paid_cast_may_pay_5_caught_or_not_before_its_result() {
    let (_srv, mut c) = fishing_server(with(0, 100), 30).await;
    let (mut catches, mut misses) = (0, 0);
    for _ in 0..30 {
        let (caught, frames) = cast(&mut c).await;
        if caught {
            catches += 1;
        } else {
            misses += 1;
        }
        assert_eq!(
            rewards(&frames),
            vec![(FISHING_PLAY, 5)],
            "caught: {caught}"
        );
        let names: Vec<&str> = frames.iter().map(|f| f.name).collect();
        assert_eq!(
            &names[names.len() - 2..],
            &["MoonQuestGamePlayRewardNotice", "FishingResultNotice"]
        );
        let result = frames.last().unwrap().msg::<pb::FishingResultNotice>();
        let pack = pb::PackNotice {
            items: result.items,
            ..Default::default()
        };
        assert_eq!(held_in(&pack, FRAGMENT), 0, "the result doesn't list them");
        let bag = c.recv_one().await;
        assert_eq!(bag.name, "PackNotice");
        assert!(held_in(&bag.msg(), FRAGMENT) > 0, "the bag's notice does");
    }
    // A cast misses 4 times in 10: none or all of 30 would be rarer than one in a million.
    assert!(
        catches > 0 && misses > 0,
        "{catches} caught, {misses} missed"
    );
}

#[tokio::test]
async fn fishing_pays_nothing_when_off_or_cancelled() {
    let (_srv, mut c) = fishing_server(with(0, 0), 10).await;
    for _ in 0..10 {
        let (_, frames) = cast(&mut c).await;
        assert!(rewards(&frames).is_empty());
    }

    // Real waits, so the cast is still waiting for the cancel.
    let mut slow = with(0, 100);
    slow.world.fishing_ms_per_s = 1000;
    let (_srv, mut c) = fishing_server(slow, 5).await;
    c.send(&pb::FishingReq {
        is_cancel: false,
        fishing_box_id: BAIT,
        fishing_rod_id: ROD,
        fishing_pond_id: POND,
    })
    .await;
    reply_named(&mut c, "FishingRsp").await;
    c.send(&pb::FishingReq {
        is_cancel: true,
        ..Default::default()
    })
    .await;
    let r = reply_named(&mut c, "FishingRsp")
        .await
        .msg::<pb::FishingRsp>();
    assert!(r.is_cancel);
    assert!(
        c.silent(1500).await,
        "a cancelled cast sends nothing, no fragments either"
    );
}

/// Energy spent on a cast gives no Stamina reward (fishing off, Stamina on): only Stamina counts.
#[tokio::test]
async fn energy_spent_is_not_stamina() {
    let (_srv, mut c) = fishing_server(with(100, 0), 5).await;
    for _ in 0..5 {
        let (_, frames) = cast(&mut c).await;
        assert!(rewards(&frames).is_empty());
    }
}
