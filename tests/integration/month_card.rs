//! The Monthly Pass (game::month_card).
//!
//! Days come from the 30-day activation card (when used) and the 1-day pass (when got), with
//! at most 180 left. The pass pays 90 Starstones once a game day while it runs, with
//! MonthCardNotice, and main data shows its end and the days paid.

use std::time::Duration;

use bugfield::game::periods::Period;
use bugfield::log::unix_now;
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::{Db, OutboxMail};

use crate::common::{
    Client, Frame, game_data, game_day, give, held_in, login_main, next_named, reply_named,
    server_with, settings,
};

/// Monthly Pass Activation Card (bag tag MonthlyCard): 30 days when used.
const CARD: u32 = 127;
/// Monthly Pass (1 day) (bag tag MoonCard): a day when got.
const ONE_DAY: u32 = 118;
const STARSTONE: u32 = 102;
const DAY: i64 = 86_400;

/// The last second of today's calendar day, server time.
fn end_of_today() -> i64 {
    Period::CalendarDay.start_at(unix_now(), settings().time_zone.into()) + DAY - 1
}

/// A pass ending `days` days after today's end (0: today), not yet paid today.
fn running(db: &Db, pid: u32, days: i64) {
    db.put_counter(pid, "month_card_until", end_of_today() + days * DAY)
        .unwrap();
}

/// Everything sent until the client is quiet.
async fn rest(c: &mut Client) -> Vec<Frame> {
    let mut got = vec![];
    while let Some(f) = c.try_recv(Duration::from_millis(300)).await {
        got.push(f);
    }
    got
}

fn notices(frames: &[Frame]) -> Vec<pb::MonthCardNotice> {
    (frames.iter())
        .filter(|f| f.name == "MonthCardNotice")
        .map(|f| f.msg())
        .collect()
}

/// The Starstones the last PackNotice among frames lists.
fn starstones(frames: &[Frame]) -> Option<i64> {
    (frames.iter().rev())
        .find(|f| f.name == "PackNotice")
        .map(|f| held_in(&f.msg(), STARSTONE))
        .filter(|n| *n > 0)
}

/// The reply named `name` and every frame sent with it, before and after, until quiet.
async fn answered<R: MsgId>(c: &mut Client) -> (R, Vec<Frame>) {
    let mut got = vec![];
    let reply = loop {
        let f = c.recv_one().await;
        if f.name == R::NAME && f.head.packet_id.is_some() {
            break f.msg::<R>();
        }
        got.push(f);
    };
    got.extend(rest(c).await);
    (reply, got)
}

async fn use_cards(c: &mut Client, num: u32) -> (pb::ItemUseRsp, Vec<Frame>) {
    c.send(&pb::ItemUseReq {
        item_id: CARD,
        num,
        ..Default::default()
    })
    .await;
    answered(c).await
}

#[test]
fn the_tables_monthly_pass() {
    let m = game_data().month_card;
    assert_eq!(m.daily, (STARSTONE, 90), "MoonCard_Rveryday_Currency");
    assert_eq!(m.max_days, 180, "MoonCard_MaxRemainingDay");
    assert_eq!(
        game_data().items.item(ONE_DAY).unwrap().relate,
        1,
        "one day"
    );
}

/// A card used with no pass running gives 30 days, today the first.
///
/// The pass runs to 23:59:59 server time 29 days on and pays the day's 90 Starstones at once
/// (MonthCardNotice isRewardToday false, then the bag). One more card the same day adds 30 days
/// after them, with no second pay (isRewardToday true). Past 180 days left:
/// MOON_CARD_DAYS_LIMIT, and no card is used; exactly 180 fits. Main data shows the end and the
/// days paid, and a login the same day pays nothing more.
#[tokio::test]
async fn activation_cards_add_thirty_days_and_pay_the_day() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, CARD, 7);
        give(db, rows[0].player_id, STARSTONE, 10);
    })
    .await;
    let (player, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, player, token).await;
    assert_eq!(
        (main.month_card_over_due_time, main.month_card_reward_days),
        (0, 0)
    );
    rest(&mut c).await;

    let (r, after) = use_cards(&mut c, 1).await;
    assert_eq!(r.status, Status::Ok as i32);
    let first_end = end_of_today() + 29 * DAY;
    let n = notices(&after);
    assert_eq!(n.len(), 1);
    assert_eq!(
        (n[0].over_due_time, n[0].is_reward_today),
        (first_end, false)
    );
    assert_eq!(starstones(&after), Some(100), "90 paid");

    let (r, after) = use_cards(&mut c, 1).await;
    assert_eq!(r.status, Status::Ok as i32);
    let n = notices(&after);
    assert_eq!(n.len(), 1);
    assert_eq!(
        (n[0].over_due_time, n[0].is_reward_today),
        (first_end + 30 * DAY, true)
    );
    assert_eq!(starstones(&after), None, "no second pay");

    // 60 days left: 5 more would be 210.
    let (r, after) = use_cards(&mut c, 5).await;
    assert_eq!(r.status, Status::MoonCardDaysLimit as i32);
    assert!(after.is_empty(), "nothing used");
    let (r, _) = use_cards(&mut c, 4).await;
    assert_eq!(r.status, Status::Ok as i32, "exactly 180");
    let (r, _) = use_cards(&mut c, 1).await;
    assert_eq!(r.status, Status::MoonCardDaysLimit as i32, "181");

    let (mut c, main, frames) = login_main(srv.gate, player, token).await;
    let end = end_of_today() + 179 * DAY;
    assert_eq!(
        (main.month_card_over_due_time, main.month_card_reward_days),
        (end, 1)
    );
    assert_eq!(crate::common::held(&frames, CARD), 1, "6 of 7 used");
    assert!(
        notices(&rest(&mut c).await).is_empty(),
        "paid today already"
    );
}

/// A pass pays at the day's first login (after main data and its notices), once; one that ended
/// yesterday pays nothing; one ending today still pays.
#[tokio::test]
async fn a_running_pass_pays_once_a_game_day() {
    let (srv, players) = server_with(&["paid yesterday", "ended", "last day"], |db, rows| {
        let yesterday = game_day() - 1;
        running(db, rows[0].player_id, 10);
        db.put_counter(rows[0].player_id, "month_card_paid", yesterday)
            .unwrap();
        db.put_counter(rows[0].player_id, "month_card_days", 4)
            .unwrap();
        running(db, rows[1].player_id, -1);
        running(db, rows[2].player_id, 0);
    })
    .await;
    let (player, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, player, token).await;
    assert_eq!(main.month_card_reward_days, 4, "main data before the pay");
    let n = notices(&rest(&mut c).await);
    assert_eq!(n.len(), 1);
    assert_eq!(
        (n[0].over_due_time, n[0].is_reward_today),
        (end_of_today() + 10 * DAY, false)
    );
    c.send(&pb::PlayerVitalityReq {}).await;
    reply_named(&mut c, "PlayerVitalityRsp").await;
    assert!(notices(&rest(&mut c).await).is_empty(), "once");
    let (_c, main, _) = login_main(srv.gate, player, token).await;
    assert_eq!(main.month_card_reward_days, 5);

    let (mut c, main, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        main.month_card_over_due_time,
        end_of_today() - DAY,
        "shown, ended"
    );
    assert!(notices(&rest(&mut c).await).is_empty(), "ended: no pay");

    let (mut c, _, _) = login_main(srv.gate, &players[2].0, &players[2].1).await;
    assert_eq!(notices(&rest(&mut c).await).len(), 1, "its last day pays");
}

/// A 1-day pass got from a mail is never kept: it adds a day (today, with no pass running) and
/// the day's pay. With 179 days left, three add only the one that fits.
#[tokio::test]
async fn a_one_day_pass_adds_its_day_when_got() {
    let (srv, players) = server_with(&["new", "almost full"], |db, rows| {
        running(db, rows[1].player_id, 178);
        db.put_counter(rows[1].player_id, "month_card_paid", game_day())
            .unwrap();
    })
    .await;
    for (i, (player, token)) in players.iter().enumerate() {
        let (mut c, _, _) = login_main(srv.gate, player, token).await;
        rest(&mut c).await;
        let mail = OutboxMail {
            player_id: Some(player.player_id),
            sender: "Bugfield".into(),
            title: "Monthly Pass".into(),
            content: String::new(),
            items: format!("{ONE_DAY}:3"),
            keep_days: 30,
            template: None,
        };
        srv.store
            .call(move |db| db.queue_mail(&mail))
            .await
            .unwrap();
        let mail = next_named(&mut c, "ReceiveMailNotice")
            .await
            .msg::<pb::ReceiveMailNotice>()
            .mail
            .unwrap();
        c.send(&pb::OperateMailsReq {
            operate_type: pb::MailOperateType::Claim as i32,
            mail_id: mail.mail_id,
        })
        .await;
        let (r, after) = answered::<pb::OperateMailsRsp>(&mut c).await;
        assert_eq!(r.status, Status::Ok as i32);
        let n = notices(&after);
        let (_c, main, frames) = login_main(srv.gate, player, token).await;
        assert_eq!(crate::common::held(&frames, ONE_DAY), 0, "never in the bag");
        if i == 0 {
            assert_eq!(
                main.month_card_over_due_time,
                end_of_today() + 2 * DAY,
                "3 days"
            );
            assert_eq!(n.len(), 1);
            assert!(!n[0].is_reward_today, "the day's pay");
        } else {
            assert_eq!(
                main.month_card_over_due_time,
                end_of_today() + 179 * DAY,
                "180 left"
            );
            assert_eq!(n.len(), 1);
            assert!(n[0].is_reward_today, "paid today already");
        }
    }
}
