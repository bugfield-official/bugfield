//! Wish Fragments into Wish Stones (game/wishing), with the requests the client sends and the
//! order of the answers (the pickup's bag first, then the conversion; a day reset converting
//! fragments carried over).

use bugfield::proto::{Status, pb};

use crate::common::{
    Client, enter_field, game_data, give, login, login_main, next_named, reply_named, server_with,
};

const FRAGMENT: u32 = 124;
const STONE: u32 = 125;
const MOON: u32 = 11_003_100; // A moon that gives 124 x5

fn totals(p: &pb::PackNotice) -> Vec<(u32, i64)> {
    p.items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect()
}

async fn exchange(c: &mut Client, exchange_all: bool) -> pb::DailyTaskExchangeRsp {
    c.send(&pb::DailyTaskExchangeReq { exchange_all }).await;
    reply_named(c, "DailyTaskExchangeRsp").await.msg()
}

#[test]
fn the_days_steps_come_from_the_table() {
    let w = &game_data().wishing;
    assert_eq!(w.fragment, FRAGMENT);
    let costs: Vec<_> = (0..22).map(|n| w.next_cost(n)).collect();
    assert_eq!(
        costs[..5],
        [Some(60), Some(60), Some(60), Some(60), Some(80)]
    );
    assert_eq!(costs[20], Some(5000), "the 21st ends the day");
    assert_eq!(costs[21], None);
}

#[tokio::test]
async fn reaching_the_cost_turns_fragments_into_a_waiting_stone() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, FRAGMENT, 55)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    c.send(&pb::CollectMoonReq { moon_id: MOON }).await;
    // The reply, its bag (60), the conversion, the bag again (0).
    let got = c.recv(4).await;
    let names: Vec<&str> = got.iter().map(|f| f.name).collect();
    assert_eq!(
        names,
        [
            "CollectMoonRsp",
            "PackNotice",
            "DailyTaskUpdateNotice",
            "PackNotice"
        ]
    );
    assert_eq!(totals(&got[1].msg()), [(FRAGMENT, 60)]);
    let n = got[2].msg::<pb::DailyTaskUpdateNotice>();
    assert_eq!((n.today_converted, n.exchange_times_left), (1, 1));
    assert_eq!(totals(&got[3].msg()), [(FRAGMENT, 0)]);

    // The stone waits through a new login.
    drop(c);
    let (_c, main, notices) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let d = main.daily_task.unwrap();
    assert_eq!((d.today_converted, d.exchange_times_left), (1, 1));
    let n = notices[0].msg::<pb::DailyTaskUpdateNotice>();
    assert_eq!((n.today_converted, n.exchange_times_left), (1, 1));
}

#[tokio::test]
async fn fragments_carried_over_convert_after_main_data_in_one_notice() {
    // 145 fragments at a day's first login make two steps, with 25 left and one notice.
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, FRAGMENT, 145)).await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let d = main.daily_task.unwrap();
    assert_eq!((d.today_converted, d.exchange_times_left), (0, 0));
    let n = next_named(&mut c, "DailyTaskUpdateNotice")
        .await
        .msg::<pb::DailyTaskUpdateNotice>();
    assert_eq!((n.today_converted, n.exchange_times_left), (2, 2));
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(totals(&pack), [(FRAGMENT, 25)]);
    assert!(
        c.silent(300).await,
        "25 is short of the third step: nothing more"
    );
}

#[tokio::test]
async fn yesterdays_count_starts_over_and_its_stones_stay() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let id = p[0].player_id;
        db.put_counter(id, "wish_day", 0).unwrap(); // A game day long gone
        db.put_counter(id, "wish_converted", 20).unwrap();
        db.put_counter(id, "wish_waiting", 6).unwrap();
    })
    .await;
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let d = main.daily_task.unwrap();
    assert_eq!((d.today_converted, d.exchange_times_left), (0, 6));
}

#[tokio::test]
async fn exchange_collects_waiting_stones() {
    let (srv, players) = server_with(&["a"], |db, p| {
        db.put_counter(p[0].player_id, "wish_waiting", 3).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    // {} with one waiting gives one.
    let r = exchange(&mut c, false).await;
    assert_eq!(r.status, Status::Ok as i32);
    let stones: Vec<_> = r
        .rewards
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect();
    assert_eq!(stones, [(STONE, 1)]);
    assert_eq!(r.exchange_times_left, 2);
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(totals(&pack), [(STONE, 1)]);

    // exchange_all takes every one.
    let r = exchange(&mut c, true).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(r.exchange_times_left, 0);
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(totals(&pack), [(STONE, 3)]);

    assert_eq!(
        exchange(&mut c, true).await.status,
        Status::DailyWishTimesNotEnough as i32,
        "none waiting: \"Insufficient Fragments\""
    );
}
