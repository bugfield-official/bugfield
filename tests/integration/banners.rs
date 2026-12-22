//! The game's event banners as the launcher gets them (game::banners): anyone's from the
//! dispatch's /bugfield/launcher, a logged-in player's from the account service's
//! /account/events. What they list is game::carousel's (tests in carousel.rs); these check the
//! answers: pictures, names, times, who is asked, and the refusals.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use bugfield::auth::service::AccountService;
use bugfield::config::{AccountSettings, Settings};
use bugfield::game::PlayerState;
use bugfield::game::banners::EventBanners;
use bugfield::game::carousel::banners;
use bugfield::log::{Log, unix_now};
use bugfield::proto::pb;
use bugfield::store::{Db, StoreHandle};
use serde_json::{Value, json};

use crate::common::{
    TestServer, game_data, give, insert_named_player, server_on_settings, settings, shared_data,
};

const PICTURES: &str = "http://127.0.0.1:18881/Notices";
const FROM: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7));

struct Setup {
    server: TestServer,
    accounts: AccountService,
    /// <var>, holding notices/event-<id>.png.
    _var: tempfile::TempDir,
}

/// A server whose var/notices holds a banner picture for every event but `missing`, with
/// [public] notice_pictures = `pictures`, its database `prepare`d.
async fn setup(pictures: Option<&str>, missing: &[u32], prepare: impl FnOnce(&Db)) -> Setup {
    let var = tempfile::tempdir().unwrap();
    let folder = var.path().join("notices");
    std::fs::create_dir_all(&folder).unwrap();
    for e in &game_data().carousel.events {
        if !missing.contains(&e.activity) {
            std::fs::write(folder.join(format!("event-{}.png", e.activity)), b"png").unwrap();
        }
    }
    let mut s: Settings = settings();
    s.var = var.path().to_path_buf();
    match pictures {
        Some(p) => s.public.insert("notice_pictures".into(), p.into()),
        None => s.public.remove("notice_pictures"),
    };
    let banners = Arc::new(EventBanners::new(&s, shared_data()));
    let (server, _) =
        server_on_settings(Db::open_in_memory().unwrap(), &[], s, |db, _| prepare(db)).await;
    let account = AccountSettings {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_port: 18443,
        cert: "unused".into(),
        key: "unused".into(),
        device_ttl: 3600,
    };
    let accounts = AccountService::new(
        account,
        3600,
        server.store.clone(),
        Log::null(),
        banners,
        server.running.game_events(),
    );
    Setup {
        server,
        accounts,
        _var: var,
    }
}

/// The dispatch's launcher answer's events.
async fn launcher_events(dispatch: SocketAddr) -> Value {
    let body = tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(dispatch).unwrap();
        let raw = "GET /bugfield/launcher HTTP/1.1\r\nConnection: close\r\n\r\n";
        s.write_all(raw.as_bytes()).unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        let split = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        all[split + 4..].to_vec()
    })
    .await
    .unwrap();
    serde_json::from_slice::<Value>(&body).unwrap()["events"].clone()
}

async fn account_events(s: &Setup, body: Value) -> (u16, Value) {
    let answer = (s.accounts)
        .handle("POST", "/account/events", body.to_string().as_bytes(), FROM)
        .await;
    (answer.status, answer.body)
}

/// A device logged in to a new account, with a player that has opened the Events feature
/// when `opened`, or no player at all when None.
fn logged_in(db: &Db, name: &str, opened: Option<bool>) -> String {
    let device = format!("device-of-{name}");
    let uid = match opened {
        None => db.create_account(name).unwrap(),
        Some(opened) => {
            let row = insert_named_player(db, name);
            if opened {
                let item = (game_data().items)
                    .unlock_item(pb::EUnlockFunctionType::Activity)
                    .unwrap();
                give(db, row.player_id, item, 1);
            }
            row.account_uid
        }
    };
    db.issue_device(uid, 3600, &device).unwrap();
    device
}

/// The answer's events as game::carousel lists them for `player` now, with their pictures.
fn expected(player: Option<&PlayerState>, missing: &[u32]) -> Value {
    let list: Vec<Value> = banners(game_data(), player, unix_now())
        .into_iter()
        .filter(|b| !missing.contains(&b.activity))
        .map(|b| {
            json!({
                "id": b.activity,
                "name": b.name,
                "picture": format!("{PICTURES}/event-{}.png", b.activity),
                "opens": b.opens,
                "closes": b.closes,
            })
        })
        .collect();
    Value::Array(list)
}

async fn player_of(store: &StoreHandle, name: &'static str) -> PlayerState {
    store
        .call(move |db| {
            let uid = db.account_by_name(name)?.unwrap().uid;
            let row = db.player_of_account(uid)?.unwrap();
            let data = db.load_player_data(row.player_id)?;
            Ok(PlayerState::load(row, data).unwrap())
        })
        .await
        .unwrap()
}

/// Logged out: every running banner with its picture, name and times, in the Event page's order.
#[tokio::test]
async fn the_launcher_answer_lists_the_banners_anyone_sees() {
    let s = setup(Some(PICTURES), &[], |_| {}).await;
    let got = launcher_events(s.server.dispatch).await;
    assert_eq!(got, expected(None, &[]));
    assert!(
        !got.as_array().unwrap().is_empty(),
        "events run in the tables"
    );
}

/// An event whose banner picture is not in var/notices is left out; the rest stay.
#[tokio::test]
async fn an_event_without_its_picture_is_left_out() {
    let running = banners(game_data(), None, unix_now());
    let gone = running[0].activity;
    let s = setup(Some(PICTURES), &[gone], |_| {}).await;
    let got = launcher_events(s.server.dispatch).await;
    assert_eq!(got, expected(None, &[gone]));
    assert!(got.as_array().unwrap().iter().all(|e| e["id"] != gone));
}

/// Without [public] notice_pictures there is nowhere to show a banner from: none.
#[tokio::test]
async fn without_a_picture_address_there_are_no_banners() {
    let s = setup(None, &[], |db| {
        logged_in(db, "captain", Some(true));
    })
    .await;
    assert_eq!(launcher_events(s.server.dispatch).await, json!([]));
    let (status, body) = account_events(&s, json!({"device": "device-of-captain"})).await;
    assert_eq!((status, body), (200, json!({"events": []})));
}

/// Logged in: the banners that player's game shows; nothing before the Events feature is
/// opened; nothing for an account with no player yet.
#[tokio::test]
async fn a_logged_in_launcher_gets_its_players_banners() {
    let s = setup(Some(PICTURES), &[], |db| {
        logged_in(db, "opened", Some(true));
        logged_in(db, "unopened", Some(false));
        logged_in(db, "newcomer", None);
    })
    .await;
    let opened = player_of(&s.server.store, "opened").await;
    let (status, body) = account_events(&s, json!({"device": "device-of-opened"})).await;
    assert_eq!(status, 200);
    assert_eq!(body["events"], expected(Some(&opened), &[]));
    assert!(!body["events"].as_array().unwrap().is_empty());
    for name in ["unopened", "newcomer"] {
        let (status, body) =
            account_events(&s, json!({"device": format!("device-of-{name}")})).await;
        assert_eq!((status, body), (200, json!({"events": []})), "{name}");
    }
}

/// A device the server does not know is refused as /account/check refuses it; a body that is
/// no device form is a bad request; only POST is answered.
#[tokio::test]
async fn events_are_refused_without_a_good_device() {
    let s = setup(Some(PICTURES), &[], |_| {}).await;
    assert_eq!(
        account_events(&s, json!({"device": "nobody"})).await,
        (401, json!({"error": "bad-device"}))
    );
    for body in [json!({}), json!({"device": 5}), json!("device")] {
        assert_eq!(
            account_events(&s, body.clone()).await,
            (400, json!({"error": "bad-request"})),
            "{body}"
        );
    }
    let answer = (s.accounts)
        .handle("GET", "/account/events", b"", FROM)
        .await;
    assert_eq!(answer.status, 405);
}
