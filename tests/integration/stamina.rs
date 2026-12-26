//! Vitality recovers over time up to the level's cap, energy refills to the level's cap once a
//! game day, and both are bought at the day's prices.

use bugfield::game::periods::Period;
use bugfield::log::unix_now;
use bugfield::proto::pb::MailOperateType;
use bugfield::proto::{Status, pb};
use bugfield::store::OutboxMail;

use crate::common::{Client, game_data, give, held, login, next_named, server_with, settings};

fn total(items: &[pb::ItemDetail], item_id: u32) -> i64 {
    items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .filter(|m| m.item_id == item_id)
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => b.num,
            _ => 0,
        })
        .sum()
}

#[tokio::test]
async fn vitality_recovers_and_is_bought_until_full() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, 10, 20);
        give(db, pid, 102, 1000);
        db.put_counter(pid, "vitality_at", unix_now() - 1800)
            .unwrap(); // 3 recoveries due
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, 10), 23, "what came while away is in the bag");

    c.send(&pb::PlayerVitalityReq {}).await;
    let r = next_named(&mut c, "PlayerVitalityRsp")
        .await
        .msg::<pb::PlayerVitalityRsp>();
    assert_eq!(
        (r.status, r.vitality_buy_num, total(&r.items, 10)),
        (Status::Ok as i32, 0, 0)
    );

    // 23 -> 83 -> 143: then it is at or above the level 1 cap (120), full.
    for (n, status) in [(1, Status::Ok), (2, Status::Ok), (0, Status::VitalityFull)] {
        c.send(&pb::PlayerVitalityBuyReq {}).await;
        let r = next_named(&mut c, "PlayerVitalityBuyRsp")
            .await
            .msg::<pb::PlayerVitalityBuyRsp>();
        assert_eq!((r.status, r.vitality_buy_num), (status as i32, n));
        if status == Status::Ok {
            assert_eq!(total(&r.items, 10), 60);
        }
    }
}

#[tokio::test]
async fn energy_is_bought_six_times_a_day() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, 102, 1000);
        db.set_level_exp(rows[0].player_id, 1, 0).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for n in 1..=7 {
        c.send(&pb::PlayerEnergyBuyReq {}).await;
        let r = next_named(&mut c, "PlayerEnergyBuyRsp")
            .await
            .msg::<pb::PlayerEnergyBuyRsp>();
        if n <= 6 {
            assert_eq!(
                (r.status, r.energy_buy_num, total(&r.items, 11)),
                (Status::Ok as i32, n, 200)
            );
        } else {
            assert_eq!(
                r.status,
                Status::EnergyBuyTimesLimit as i32,
                "the day's prices are used up"
            );
        }
    }
    c.send(&pb::PlayerEnergyInfoReq {}).await;
    let r = next_named(&mut c, "PlayerEnergyInfoRsp")
        .await
        .msg::<pb::PlayerEnergyInfoRsp>();
    assert_eq!(
        (r.energy_buy_num, total(&[r.energy_item.unwrap()], 11)),
        (6, 600 + 1200),
        "the day's refill to the level 1 cap, then six buys"
    );
}

async fn energy(c: &mut Client) -> i64 {
    c.send(&pb::PlayerEnergyInfoReq {}).await;
    let r = next_named(c, "PlayerEnergyInfoRsp")
        .await
        .msg::<pb::PlayerEnergyInfoRsp>();
    total(&[r.energy_item.unwrap()], 11)
}

/// The start of today's and yesterday's game day.
fn days() -> (i64, i64) {
    let today = Period::Day.start_at(unix_now(), settings().time_zone.into());
    (today, today - 86_400)
}

/// One player set up for a case: (name, player level, item held, counter set, want).
type Case = (&'static str, u32, i64, Option<(&'static str, i64)>, i64);

/// A server with one player per case, each at its level, holding `held` of `item`, with its
/// counter set; then `check` on each player's own session gives what the case wants.
async fn each_case<F, Fut>(item: u32, cases: &[Case], check: F)
where
    F: Fn(Client) -> Fut,
    Fut: std::future::Future<Output = i64>,
{
    let names: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let setup: Vec<Case> = cases.to_vec();
    let (srv, players) = server_with(&names, move |db, rows| {
        for (row, &(_, level, held, counter, _)) in rows.iter().zip(&setup) {
            db.set_level_exp(row.player_id, level, 0).unwrap();
            if held > 0 {
                give(db, row.player_id, item, held);
            }
            if let Some((name, value)) = counter {
                db.put_counter(row.player_id, name, value).unwrap();
            }
        }
    })
    .await;
    for ((row, token), case) in players.iter().zip(cases) {
        let (c, _) = login(srv.gate, row, token).await;
        assert_eq!(check(c).await, case.4, "{}", case.0);
    }
}

/// "Energy fully recovers daily at 20:00 UTC" (the game's text): up to the level's cap
/// (Level.json PlayerEnergy), once a game day; at or above the cap nothing changes.
#[tokio::test]
async fn energy_refills_to_the_levels_cap_once_a_game_day() {
    let (today, yesterday) = days();
    let done = |at| Some(("energy_refilled", at));
    #[rustfmt::skip]
    let cases: [Case; 10] = [
        ("empty, level 1", 1, 0, None, 600),
        ("low, level 1", 1, 5, None, 600),
        ("low, level 4 (last at 600)", 4, 5, None, 600),
        ("low, level 5 (first at 620)", 5, 5, None, 620),
        ("low, level 20", 20, 5, None, 680),
        ("low, level 50", 50, 5, None, 800),
        ("at the cap", 1, 600, None, 600),
        ("above its own cap, below the top one", 1, 700, None, 700),
        ("refilled today already", 1, 5, done(today), 5),
        ("refilled yesterday", 1, 5, done(yesterday), 600),
    ];
    each_case(11, &cases, |mut c| async move { energy(&mut c).await }).await;
}

/// Spending energy the day it was refilled does not refill it again, nor does a new login.
#[tokio::test]
async fn energy_spent_after_the_days_refill_stays_spent() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        db.set_level_exp(pid, 1, 0).unwrap();
        give(db, pid, 5_031_001, 3); // One sewing of 5032001: 1 energy (Spin.json)
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(energy(&mut c).await, 600);
    c.send(&pb::SewingReq {
        sewing_id: 5_032_001,
    })
    .await;
    let r = next_named(&mut c, "SewingRsp").await.msg::<pb::SewingRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(energy(&mut c).await, 599, "spent, not refilled again");
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(energy(&mut c).await, 599, "a new login the same day");
}

/// Vitality rests at the level's cap (Level.json PlayerVitality): 150 at level 50, 120 at level
/// 8; GlobalConfig's Player_Vitality_Max_Count (100) is not the cap. One point comes back per
/// 600 s below the cap, none at or above it, and nothing is taken away above it.
#[tokio::test]
async fn vitality_recovers_one_per_ten_minutes_up_to_the_levels_cap() {
    let ago = |s: i64| Some(("vitality_at", unix_now() - s));
    #[rustfmt::skip]
    let cases: [Case; 10] = [
        ("level 1, 100 points due", 1, 110, ago(60_000), 10),
        ("level 19 (last at 120)", 19, 110, ago(60_000), 10),
        ("level 20 (first at 130)", 20, 110, ago(60_000), 20),
        ("level 50", 50, 110, ago(60_000), 40),
        ("one below the cap", 1, 119, ago(60_000), 1),
        ("at the cap", 1, 120, ago(60_000), 0),
        ("above the cap", 1, 130, ago(60_000), 0),
        ("two points due", 1, 50, ago(1_250), 2),
        ("not yet ten minutes", 1, 50, ago(590), 0),
        ("from zero", 1, 0, ago(1_200), 2),
    ];
    let setup = cases.to_vec();
    let (srv, players) = server_with(&cases.map(|c| c.0), move |db, rows| {
        for (row, &(_, level, had, counter, _)) in rows.iter().zip(&setup) {
            db.set_level_exp(row.player_id, level, 0).unwrap();
            if had > 0 {
                give(db, row.player_id, 10, had);
            }
            if let Some((name, value)) = counter {
                db.put_counter(row.player_id, name, value).unwrap();
            }
        }
    })
    .await;
    for ((row, token), case) in players.iter().zip(&cases) {
        let (_c, frames) = login(srv.gate, row, token).await;
        assert_eq!(held(&frames, 10) - case.2, case.4, "{}", case.0);
    }
}

/// A new player starts with their level's cap of vitality, as new players of the game do.
#[tokio::test]
async fn a_new_player_has_the_caps_vitality_and_no_second_time() {
    let (srv, players) = server_with(&["new"], |_, _| ()).await;
    let (row, token) = &players[0];
    for time in ["first login", "again"] {
        let (_c, frames) = login(srv.gate, row, token).await;
        assert_eq!(held(&frames, 10), 120, "{time}");
    }
}

/// Online, a point is told when it comes, without being asked for: first the point, then the
/// total, as the game does.
#[tokio::test]
async fn vitality_that_comes_online_is_told_at_once() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, 10, 31);
        db.put_counter(rows[0].player_id, "vitality_at", unix_now() - 597)
            .unwrap();
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, 10), 31, "not yet");
    for want in [1, 32] {
        let told: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        assert_eq!(told.items.len(), 1);
        assert_eq!(total(&told.items, 10), want);
    }
}

/// At the cap the clock stands: time spent there is not paid once vitality is spent.
#[tokio::test]
async fn the_clock_starts_when_vitality_is_spent() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, 10, 120);
        db.put_counter(rows[0].player_id, "vitality_at", unix_now() - 60_000)
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ItemSweepReq {
        item_id: 190,
        count: 30,
        is_sweep: true,
    })
    .await;
    let r: pb::ItemSweepRsp = next_named(&mut c, "ItemSweepRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    c.send(&pb::PlayerVitalityReq {}).await;
    let r: pb::PlayerVitalityRsp = next_named(&mut c, "PlayerVitalityRsp").await.msg();
    assert_eq!(total(&r.items, 10), 0);
}

/// The answer to buying vitality.
async fn buys(c: &mut Client) -> Status {
    c.send(&pb::PlayerVitalityBuyReq {}).await;
    let r: pb::PlayerVitalityBuyRsp = next_named(c, "PlayerVitalityBuyRsp").await.msg();
    Status::try_from(r.status).unwrap()
}

/// Levelling up raises the cap at once: a level 19 player at 120 is below it and can buy once
/// EXP (here by mail) makes them level 20; one left at 19 is full.
#[tokio::test]
async fn a_level_up_raises_the_vitality_cap() {
    let need = game_data().items.exp_to_next(19).unwrap();
    let (srv, players) = server_with(&["up", "stays"], |db, rows| {
        for r in rows {
            db.set_level_exp(r.player_id, 19, 0).unwrap();
            give(db, r.player_id, 10, 120);
            give(db, r.player_id, 102, 1000);
        }
    })
    .await;
    let (mut up, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mail = OutboxMail {
        player_id: Some(players[0].0.player_id),
        sender: "Bugfield".into(),
        title: "EXP".into(),
        content: String::new(),
        items: format!("1:{need}"),
        keep_days: 30,
        template: None,
    };
    srv.store
        .call(move |db| db.queue_mail(&mail))
        .await
        .unwrap();
    let mail = next_named(&mut up, "ReceiveMailNotice")
        .await
        .msg::<pb::ReceiveMailNotice>()
        .mail
        .unwrap();
    up.send(&pb::OperateMailsReq {
        operate_type: MailOperateType::Claim as i32,
        mail_id: mail.mail_id,
    })
    .await;
    let r = next_named(&mut up, "OperateMailsRsp")
        .await
        .msg::<pb::OperateMailsRsp>();
    assert_eq!(r.claim_result.len(), 1);
    assert_eq!(buys(&mut up).await, Status::Ok, "level 20: up to 130");

    let (mut stays, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        buys(&mut stays).await,
        Status::VitalityFull,
        "level 19: 120"
    );
}

/// Buying is refused at or above the level's cap (VITALITY_FULL), allowed one below.
#[tokio::test]
async fn vitality_is_bought_only_below_the_levels_cap() {
    let fresh = None;
    #[rustfmt::skip]
    let cases: [Case; 4] = [
        ("level 1, one below", 1, 119, fresh, Status::Ok as i64),
        ("level 1, at the cap", 1, 120, fresh, Status::VitalityFull as i64),
        ("level 50, one below", 50, 149, fresh, Status::Ok as i64),
        ("level 50, at the cap", 50, 150, fresh, Status::VitalityFull as i64),
    ];
    let setup: Vec<Case> = cases.to_vec();
    let names: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let (srv, players) = server_with(&names, move |db, rows| {
        for (row, &(_, level, held, _, _)) in rows.iter().zip(&setup) {
            db.set_level_exp(row.player_id, level, 0).unwrap();
            give(db, row.player_id, 10, held);
            give(db, row.player_id, 102, 1000);
        }
    })
    .await;
    for ((row, token), case) in players.iter().zip(&cases) {
        let (mut c, _) = login(srv.gate, row, token).await;
        c.send(&pb::PlayerVitalityBuyReq {}).await;
        let r = next_named(&mut c, "PlayerVitalityBuyRsp")
            .await
            .msg::<pb::PlayerVitalityBuyRsp>();
        assert_eq!(i64::from(r.status), case.4, "{}", case.0);
    }
}

/// Six buys a day, from below the cap: the seventh is refused and spends nothing; the next day
/// they start again.
#[tokio::test]
async fn vitality_is_bought_six_times_a_day() {
    let today = Period::Day.start_at(unix_now(), 28_800);
    let cases = [
        ("five", 5, today, Status::Ok, 6),
        ("six", 6, today, Status::VitalityBuyNumLimit, 0),
        ("six yesterday", 6, today - 1, Status::Ok, 1),
    ];
    let names = cases.map(|c| c.0);
    let (srv, players) = server_with(&names, |db, rows| {
        for (row, &(_, bought, day, _, _)) in rows.iter().zip(&cases) {
            give(db, row.player_id, 102, 1000);
            db.put_counter(row.player_id, "vitality_buys", bought)
                .unwrap();
            db.put_counter(row.player_id, "vitality_day", day).unwrap();
            (db.put_counter(row.player_id, "vitality_at", unix_now())).unwrap();
        }
    })
    .await;
    for ((row, token), (name, _, _, status, bought)) in players.iter().zip(cases) {
        let (mut c, _) = login(srv.gate, row, token).await;
        c.send(&pb::PlayerVitalityBuyReq {}).await;
        let r: pb::PlayerVitalityBuyRsp = next_named(&mut c, "PlayerVitalityBuyRsp").await.msg();
        assert_eq!(
            (r.status, r.vitality_buy_num),
            (status as i32, bought),
            "{name}"
        );
        drop(c);
        let (_c, frames) = login(srv.gate, row, token).await;
        let paid = held(&frames, 102) < 1000;
        assert_eq!(paid, status == Status::Ok, "{name}: Starstones");
    }
}

/// Without the energy it takes nothing is made and nothing spent, and the refusal says energy;
/// without the materials it says items.
#[tokio::test]
async fn making_something_without_energy_says_so() {
    const FIBER: u32 = 5_031_001; // Three for one sewing of 5032001, with 1 energy
    let (srv, players) = server_with(&["tired", "without fiber"], |db, rows| {
        let today = Period::Day.start_at(unix_now(), settings().time_zone.into());
        for (row, energy, fiber) in [(&rows[0], 0, 3), (&rows[1], 5, 2)] {
            give(db, row.player_id, 11, energy);
            give(db, row.player_id, FIBER, fiber);
            let counter = "energy_refilled";
            db.put_counter(row.player_id, counter, today).unwrap();
        }
    })
    .await;
    for ((player, token), want) in
        (players.iter()).zip([Status::EnergyNotEnough, Status::ItemNotEnough])
    {
        let (mut c, frames) = login(srv.gate, player, token).await;
        let before = (held(&frames, 11), held(&frames, FIBER));
        c.send(&pb::SewingReq {
            sewing_id: 5_032_001,
        })
        .await;
        let r: pb::SewingRsp = next_named(&mut c, "SewingRsp").await.msg();
        assert_eq!(r.status, want as i32);
        drop(c);
        let (_, frames) = login(srv.gate, player, token).await;
        assert_eq!((held(&frames, 11), held(&frames, FIBER)), before);
    }
}
