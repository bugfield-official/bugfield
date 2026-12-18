//! Notices for everyone online (game::notice).
//!
//! An operator's text, queued in the database, is sent once as a GmNotice to every player online
//! when the server takes the queue: the text in global_notice and in every language slot, with
//! RollNoticeType_None (what the client reads and shows).

use std::time::{Duration, Instant};

use bugfield::game::notice::{KEEP_S, MAX_CHARS, STALE_S};
use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};
use bugfield::store::NoticeRow;

use crate::common::{Client, TestServer, enter_field, login, next_named, server, server_with};

async fn queue(srv: &TestServer, text: &str, age_s: i64) {
    let text = text.to_string();
    srv.store
        .call(move |db| db.queue_notice(&text, unix_now() - age_s))
        .await
        .unwrap();
}

/// The text the client shows, checking the shape it reads
/// (PlayerNoticeSystem.OnRollNoticeListCallback): one global_notice entry, type None, the same
/// text in every language slot 0-5, and `notice` [""].
fn shown(n: &pb::GmNotice) -> String {
    assert_eq!(
        (n.status, n.notice.as_slice()),
        (Status::Ok as i32, [String::new()].as_slice())
    );
    assert_eq!(n.global_notice.len(), 1, "{n:?}");
    let g = &n.global_notice[0];
    assert_eq!(g.text_type, pb::RollNoticeType::None as i32);
    let mut slots: Vec<u32> = g.context.keys().copied().collect();
    slots.sort();
    assert_eq!(slots, [0, 1, 2, 3, 4, 5]);
    let text = g.context[&1].clone();
    assert!(
        g.context.values().all(|t| *t == text),
        "one text in every language"
    );
    text
}

async fn notice(c: &mut Client) -> String {
    shown(&next_named(c, "GmNotice").await.msg())
}

/// The GmNotices that arrive within `ms` (other notices are skipped).
async fn notices_within(c: &mut Client, ms: u64) -> Vec<String> {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut got = vec![];
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match c.try_recv(left).await {
            Some(f) if f.name == "GmNotice" => got.push(shown(&f.msg())),
            Some(_) => {}
            None => break,
        }
    }
    got
}

async fn history(srv: &TestServer) -> Vec<NoticeRow> {
    srv.store.call(|db| db.notice_history()).await.unwrap()
}

/// Everyone online gets it, wherever they are (plaza, field), once; a player who logs in later
/// does not; the row says how many got it.
#[tokio::test]
async fn a_notice_reaches_everyone_online_once() {
    let (srv, players) = server(&["plaza", "field", "later"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut b).await;

    queue(&srv, "  Maintenance in 10 minutes\n", 0).await;
    for c in [&mut a, &mut b] {
        assert_eq!(notice(c).await, "Maintenance in 10 minutes", "trimmed");
    }
    let (mut late, frames) = login(srv.gate, &players[2].0, &players[2].1).await;
    assert!(frames.iter().all(|f| f.name != "GmNotice"));
    for c in [&mut a, &mut late] {
        assert!(notices_within(c, 5000).await.is_empty(), "sent once only");
    }
    let h = history(&srv).await;
    assert_eq!(h.len(), 1);
    assert!(h[0].taken.is_some(), "taken");
    assert_eq!(h[0].sent_to, Some(2), "two players online then");
}

/// Several queued together arrive in order; an empty one and one older than STALE_S are not
/// sent (sent_to 0); one just inside STALE_S is; a long one is cut to MAX_CHARS characters
/// (characters, not bytes).
#[tokio::test]
async fn notices_in_order_stale_and_empty_ones_dropped_long_ones_cut() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let long = "花".repeat(MAX_CHARS + 100);
    queue(&srv, "first", 0).await;
    queue(&srv, " \n ", 0).await;
    queue(&srv, "too old", STALE_S + 60).await;
    queue(&srv, "still fresh", STALE_S - 60).await;
    queue(&srv, &long, 0).await;
    queue(&srv, "last", 0).await;

    let got = notices_within(&mut c, 6000).await;
    let cut = "花".repeat(MAX_CHARS);
    assert_eq!(
        got,
        [
            "first".to_string(),
            "still fresh".into(),
            cut,
            "last".into()
        ]
    );
    let sent: Vec<Option<i64>> = history(&srv).await.into_iter().map(|r| r.sent_to).collect();
    assert_eq!(sent, [Some(1), Some(0), Some(0), Some(1), Some(1), Some(1)]);
}

/// With nobody online a notice is taken and sent to no one; it is not kept for later.
#[tokio::test]
async fn a_notice_with_nobody_online_is_not_kept() {
    let (srv, players) = server(&["a"]).await;
    queue(&srv, "nobody here", 0).await;
    let deadline = Instant::now() + Duration::from_secs(8);
    while history(&srv).await[0].sent_to.is_none() {
        assert!(Instant::now() < deadline, "never taken");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(history(&srv).await[0].sent_to, Some(0));
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(frames.iter().all(|f| f.name != "GmNotice"));
    assert!(notices_within(&mut c, 4000).await.is_empty());
}

/// Sent notices are kept a year (KEEP_S): at the server's start a row sent a year and a day
/// ago is forgotten, one sent a day inside the year stays.
#[tokio::test]
async fn notices_sent_over_a_year_ago_are_forgotten_at_start() {
    let now = unix_now();
    let (srv, _players) = server_with(&["a"], |db, _| {
        db.queue_notice("old", now - KEEP_S - 90_000).unwrap();
        db.take_notices(now - KEEP_S - 86_400).unwrap();
        db.queue_notice("recent", now - KEEP_S).unwrap();
        db.take_notices(now - KEEP_S + 86_400).unwrap();
    })
    .await;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let texts: Vec<String> = history(&srv).await.into_iter().map(|r| r.text).collect();
        if texts == ["recent"] {
            break;
        }
        assert!(Instant::now() < deadline, "not pruned: {texts:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
