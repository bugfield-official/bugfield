//! Wish Fragments for play (game::play_rewards), tested with the client's own requests: Stamina
//! spent (quick obtaining, a resource stage's final box or sweep), fish caught, monsters beaten,
//! chests opened, recruitment and furniture, each told by MoonQuestGamePlayRewardNotice.
//! [fragments] sets the chances (common::settings: off).

use bugfield::config::{FragmentSettings, Settings};
use bugfield::game::life::BASE;
use bugfield::game::periods::Period;
use bugfield::log::unix_now;
use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    CHAR, Client, Frame, enter_field, field_chests, give, give_weapon, held_in, login, login_pack,
    next_named, reply_named, server_on_settings, settings, try_named,
};

const FRAGMENT: u32 = 124;
/// Recruit Ticket, and the regular banner it pays.
const TICKET: u32 = 104;
const REGULAR: u32 = 2000;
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
            ..FragmentSettings::NONE
        },
        ..settings()
    }
}

/// Settings with these chances.
fn paying(fragments: FragmentSettings) -> Settings {
    Settings {
        fragments,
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
async fn thirty_stamina_pay_20_before_the_reply() {
    let (_srv, mut c, frames) = stamina_server(with(100, 0), 100).await;
    let before = held_in(&login_pack(&frames), FRAGMENT);
    let (status, got) = quick_obtain(&mut c, 60).await;
    assert_eq!(status, Status::Ok as i32);
    assert_eq!(rewards(&got), vec![(STAMINA_PLAY, 20)], "30 Stamina spent");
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
        (70, before + 20),
        "the bag's notice carries both"
    );
}

/// Stamina adds up to 30, pays once, and starts again from 0 whatever was over.
#[tokio::test]
async fn stamina_adds_up_and_starts_again() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        with(100, 0),
        |db, p| give(db, p[0].player_id, STAMINA, 400),
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let paid = vec![(STAMINA_PLAY, 20)];
    // (books, 2 a Stamina; whether it pays)
    for (books, pays) in [
        (30, false), // 15
        (30, true),  // 30
        (24, false), // 12
        (30, false), // 27
        (4, false),  // 29
        (2, true),   // 30
        (180, true), // 90 at once: one reward, nothing kept
        (58, false), // 29
    ] {
        let (status, got) = quick_obtain(&mut c, books).await;
        assert_eq!(status, Status::Ok as i32);
        let due = if pays { paid.clone() } else { vec![] };
        assert_eq!(rewards(&got), due, "{books} books");
    }
    // The count is kept over a login.
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(rewards(&quick_obtain(&mut c, 2).await.1), paid, "29 and 1");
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
    for _ in 0..3 {
        let (status, got) = quick_obtain(&mut c, 60).await;
        assert_eq!(status, Status::Ok as i32);
        assert!(rewards(&got).is_empty());
    }
}

/// Under 100 in 100 a spend pays by chance: at 50, about half the time.
#[tokio::test]
async fn a_spend_pays_by_its_percent() {
    let (_srv, mut c, _) = stamina_server(with(50, 0), 1_200).await;
    let mut paid = 0;
    for _ in 0..40 {
        // 60 books = 30 Stamina.
        let (status, got) = quick_obtain(&mut c, 60).await;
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
    quick_obtain(&mut c, 60).await;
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

/// One cast waited out: how many fish it caught, and the frames from its reply to its
/// result.
async fn cast(c: &mut Client) -> (usize, Vec<Frame>) {
    c.send(&pb::FishingReq {
        is_cancel: false,
        fishing_box_id: BAIT,
        fishing_rod_id: ROD,
        fishing_pond_id: POND,
    })
    .await;
    let r = reply_named(c, "FishingRsp").await.msg::<pb::FishingRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    let caught = r.fishing_event_result.unwrap().fish_infos.len();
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
async fn each_fish_caught_may_pay_5_before_the_casts_result() {
    let (_srv, mut c) = fishing_server(with(0, 100), 30).await;
    let (mut catches, mut misses) = (0, 0);
    for _ in 0..30 {
        let (caught, frames) = cast(&mut c).await;
        if caught == 0 {
            misses += 1;
            assert!(rewards(&frames).is_empty(), "nothing caught, nothing paid");
            continue;
        }
        catches += 1;
        assert_eq!(rewards(&frames), vec![(FISHING_PLAY, 5); caught]);
        let names: Vec<&str> = frames.iter().map(|f| f.name).collect();
        let told = names
            .iter()
            .position(|n| *n == "MoonQuestGamePlayRewardNotice");
        assert!(told < names.iter().position(|n| *n == "FishingResultNotice"));
        let result = frames.last().unwrap().msg::<pb::FishingResultNotice>();
        let pack = pb::PackNotice {
            items: result.items,
            ..Default::default()
        };
        assert_eq!(held_in(&pack, FRAGMENT), 0, "the result doesn't list them");
        let bag = next_named(&mut c, "PackNotice").await;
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

/// A server with these chances and player "a", prepared by `prepare`.
async fn player_with(
    fragments: FragmentSettings,
    prepare: impl FnOnce(&Db, u32),
) -> (crate::common::TestServer, Client) {
    let db = Db::open_in_memory().unwrap();
    let (srv, players) = server_on_settings(db, &["a"], paying(fragments), |db, p| {
        prepare(db, p[0].player_id)
    })
    .await;
    let (c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    (srv, c)
}

/// The rewards told until nothing more comes.
async fn told(c: &mut Client) -> Vec<(u32, i64)> {
    let mut frames = Vec::new();
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        frames.push(f);
    }
    rewards(&frames)
}

#[tokio::test]
async fn a_monster_beaten_may_pay_5() {
    for (kill_percent, due) in [(100, vec![(1101, 5)]), (0, vec![])] {
        let fragments = FragmentSettings {
            kill_percent,
            ..FragmentSettings::NONE
        };
        let (_srv, mut c) = player_with(fragments, |_, _| {}).await;
        enter_field(&mut c).await;
        for _ in 0..2 {
            c.send(&pb::MonsterDeadReq {
                monster_id: 1_001,
                ..Default::default()
            })
            .await;
            assert_eq!(told(&mut c).await, due);
        }
    }
}

/// Each pull of a 10-pull has its own chance, and each reward its own notice.
#[tokio::test]
async fn each_recruitment_pull_has_its_own_chance() {
    let fragments = |recruit_percent| FragmentSettings {
        recruit_percent,
        ..FragmentSettings::NONE
    };
    let (_srv, mut c) = player_with(fragments(100), |db, p| give(db, p, TICKET, 11)).await;
    for (is_single, pulls) in [(true, 1), (false, 10)] {
        c.send(&pb::GachaReq {
            gacha_id: REGULAR,
            is_single,
        })
        .await;
        let got = until_reply(&mut c, "GachaRsp").await;
        assert_eq!(rewards(&got), vec![(1119, 5); pulls]);
    }
    let (_srv, mut c) = player_with(fragments(50), |db, p| give(db, p, TICKET, 100)).await;
    let mut paid = 0;
    for _ in 0..10 {
        c.send(&pb::GachaReq {
            gacha_id: REGULAR,
            is_single: false,
        })
        .await;
        paid += rewards(&until_reply(&mut c, "GachaRsp").await).len();
    }
    // 100 fair coin flips: outside 20 to 80 less than once in a hundred million.
    assert!((20..=80).contains(&paid), "{paid} of 100 pulls paid");
}

/// A chest pays as it is opened, not as it is opened again before its pickup.
#[tokio::test]
async fn a_chest_may_pay_5_once() {
    let fragments = FragmentSettings {
        chest_percent: 100,
        ..FragmentSettings::NONE
    };
    let (_srv, mut c) = player_with(fragments, |db, p| field_chests(db, p, [7])).await;
    enter_field(&mut c).await;
    let ask = pb::TreasureBoxOpenReq {
        treasure_box_index: 7,
        ..Default::default()
    };
    c.send(&ask).await;
    let got = until_reply(&mut c, "TreasureBoxOpenRsp").await;
    assert_eq!(rewards(&got), vec![(1120, 5)]);
    c.send(&ask).await;
    let again = until_reply(&mut c, "TreasureBoxOpenRsp").await;
    assert!(rewards(&again).is_empty(), "opened before");
}

/// Every fifth like pays the owner who is online 25, with the new total in their bag's notice.
#[tokio::test]
async fn five_likes_pay_an_owner_25() {
    let fragments = FragmentSettings {
        likes_percent: 100,
        ..FragmentSettings::NONE
    };
    let db = Db::open_in_memory().unwrap();
    let (srv, players) =
        server_on_settings(db, &["owner", "visitor"], paying(fragments), |_, _| {}).await;
    let (mut o, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut v, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    v.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: players[0].0.label,
        ..Default::default()
    })
    .await;
    reply_named(&mut v, "ChangeSceneChannelRsp").await;
    for n in 1..=10 {
        v.send(&pb::DoLikesReq {}).await;
        let r: pb::DoLikesRsp = reply_named(&mut v, "DoLikesRsp").await.msg();
        assert_eq!(r.status, Status::Ok as i32);
        if n % 5 != 0 {
            continue;
        }
        let paid = next_named(&mut o, "MoonQuestGamePlayRewardNotice").await;
        assert_eq!(rewards(&[paid]), vec![(1121, 25)], "like {n}");
        let pack: pb::PackNotice = next_named(&mut o, "PackNotice").await.msg();
        assert_eq!(held_in(&pack, FRAGMENT), 25 * (n / 5), "like {n}");
    }
    assert!(told(&mut o).await.is_empty(), "nothing between");
    assert!(told(&mut v).await.is_empty(), "nothing for the visitor");
}
