use std::time::Duration;

use bugfield::auth::rules::new_token;
use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, PlayerRow};

use crate::common::{Client, TestServer, login, server, server_on_settings, server_with, settings};

fn verify(p: &PlayerRow, token: &str) -> pb::VerifyLoginTokenReq {
    pb::VerifyLoginTokenReq {
        sdk_uid: p.account_uid.to_string(),
        login_token: token.into(),
        ..Default::default()
    }
}

/// A fresh game login token for the account, issued for `ttl` seconds.
async fn issue(srv: &TestServer, uid: i64, ttl: i64) -> String {
    let token = new_token();
    let issued = token.clone();
    srv.store
        .call(move |db| db.transaction(|db| db.issue_token(uid, ttl, &issued)))
        .await
        .unwrap();
    token
}

/// A new connection's VerifyLoginToken answer; the connection stays open.
async fn gate_login(srv: &TestServer, p: &PlayerRow, token: &str) -> (Client, i32) {
    let mut c = Client::connect(srv.gate).await;
    c.send(&verify(p, token)).await;
    let status = c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status;
    (c, status)
}

/// A game login lasts while its player is online and [auth] token_ttl after: the game logs in
/// again with the token it has (after a restart, a dropped connection, the title screen)
/// however long it stayed; a player away longer than that is refused.
#[tokio::test]
async fn a_game_login_lasts_while_online_and_its_time_after() {
    let mut s = settings();
    s.token_ttl = 2;
    let (srv, players) =
        server_on_settings(Db::open_in_memory().unwrap(), &["a"], s, |_, _| {}).await;
    let p = &players[0].0;
    let token = issue(&srv, p.account_uid, 2).await;

    let (online, status) = gate_login(&srv, p, &token).await;
    assert_eq!(status, Status::Ok as i32);
    tokio::time::sleep(Duration::from_secs(4)).await; // Twice the token's life, online
    drop(online);
    let (again, status) = gate_login(&srv, p, &token).await;
    assert_eq!(status, Status::Ok as i32, "in again after 4 s online");
    drop(again);

    tokio::time::sleep(Duration::from_millis(3500)).await; // Away longer than its life
    let (_, status) = gate_login(&srv, p, &token).await;
    assert_eq!(status, Status::InvalidToken as i32);
}

/// Logging in at the gate starts the token's time again: [auth] token_ttl from that login.
#[tokio::test]
async fn a_game_login_starts_the_tokens_time_again() {
    let (srv, players) = server(&["a"]).await;
    let p = &players[0].0;
    let token = issue(&srv, p.account_uid, 1).await;
    let (_c, _) = login(srv.gate, p, &token).await;
    let uid = p.account_uid;
    let ends = srv
        .store
        .call(move |db| db.token_expires(uid))
        .await
        .unwrap()
        .unwrap();
    assert!(ends >= unix_now() + settings().token_ttl - 1, "{ends}");
}

#[tokio::test]
async fn login_sends_main_data_then_numbered_notices() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (_c, notices) = login(srv.gate, p, token).await;
    let names: Vec<&str> = notices.iter().map(|f| f.name).collect();
    // The wishing state (seq 2) before the bag (3).
    assert_eq!(names[..2], ["DailyTaskUpdateNotice", "PackNotice"]);
    assert!(names.contains(&"SceneDataNotice") && names.contains(&"ShopInitNotice"));
    let seqs: Vec<u32> = notices.iter().map(|f| f.head.seq.unwrap()).collect();
    assert_eq!(
        seqs,
        (1..=notices.len() as u32).collect::<Vec<_>>(),
        "notices are numbered from 1"
    );
}

#[tokio::test]
async fn wrong_token_and_wrong_account_are_refused() {
    let (srv, players) = server(&["a", "b"]).await;
    let ((a, _), (_, token_b)) = (&players[0], &players[1]);
    let mut c = Client::connect(srv.gate).await;
    c.send(&verify(a, &"0".repeat(64))).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status,
        Status::InvalidToken as i32
    );
    c.send(&verify(a, token_b)).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status,
        Status::InvalidToken as i32
    );
}

/// The server still answers: a fresh connection logs `p` in and gets its main data.
async fn still_serving(gate: std::net::SocketAddr, p: &bugfield::store::PlayerRow, token: &str) {
    let (mut c, _) = login(gate, p, token).await;
    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = c.recv_one().await.msg::<pb::PlayerMainDataRsp>();
    assert_eq!(main.player_label, p.label);
}

#[tokio::test]
async fn logging_in_again_on_a_logged_in_connection_closes_it_and_play_goes_on() {
    let (srv, players) = server(&["a", "b"]).await;
    let ((a, token_a), (b, token_b)) = (&players[0], &players[1]);
    let (mut other, _) = login(srv.gate, b, token_b).await;
    let (mut c, _) = login(srv.gate, a, token_a).await;
    c.send(&verify(a, token_a)).await;
    assert!(c.closed().await, "the same account again");
    // The server is up and the player on another connection is untouched.
    other.send(&pb::PlayerPingReq { client_time_ms: 9 }).await;
    assert_eq!(
        other
            .recv_one()
            .await
            .msg::<pb::PlayerPingRsp>()
            .client_time_ms,
        9
    );
    still_serving(srv.gate, a, token_a).await;
}

#[tokio::test]
async fn another_account_on_a_logged_in_connection_closes_it_and_strands_no_one() {
    let (srv, players) = server(&["a", "b"]).await;
    let ((a, token_a), (b, token_b)) = (&players[0], &players[1]);
    let (mut c, _) = login(srv.gate, a, token_a).await;
    c.send(&verify(b, token_b)).await;
    assert!(c.closed().await);
    // Both log in afresh: a's next login replaces no one (its connection left with it).
    let (mut again, _) = login(srv.gate, a, token_a).await;
    still_serving(srv.gate, b, token_b).await;
    assert!(
        crate::common::try_named(&mut again, "PlayerOfflineRsp", 300)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn two_logins_sent_together_close_the_connection() {
    let (srv, players) = server(&["a"]).await;
    let (a, token) = &players[0];
    let mut c = Client::connect(srv.gate).await;
    // The second arrives while the first is being checked, or just after it succeeded: closed
    // either way.
    c.send_together(&[verify(a, token), verify(a, token)]).await;
    assert!(c.closed().await);
    still_serving(srv.gate, a, token).await;
}

#[tokio::test]
async fn the_third_refused_login_on_a_connection_closes_it() {
    let (srv, players) = server(&["a"]).await;
    let (a, token) = &players[0];
    let mut c = Client::connect(srv.gate).await;
    for _ in 0..2 {
        c.send(&verify(a, &"0".repeat(64))).await;
        assert_eq!(
            c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status,
            Status::InvalidToken as i32
        );
    }
    // Two refusals keep the connection: the right token still logs in on it.
    c.send(&verify(a, token)).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status,
        Status::Ok as i32
    );

    let mut c = Client::connect(srv.gate).await;
    for _ in 0..3 {
        c.send(&verify(a, &"0".repeat(64))).await;
        assert_eq!(
            c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status,
            Status::InvalidToken as i32,
            "each refusal is answered"
        );
    }
    assert!(c.closed().await, "then the connection is closed");
}

#[tokio::test]
async fn a_player_whose_saved_state_does_not_read_is_told_the_login_failed() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        db.set_profile(rows[0].player_id, &[0xff]).unwrap();
    })
    .await;
    let (a, token) = &players[0];
    let mut c = Client::connect(srv.gate).await;
    c.send(&verify(a, token)).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status,
        Status::Fail as i32
    );
}

#[tokio::test]
async fn requests_before_login_get_nothing() {
    let (srv, _) = server(&["a"]).await;
    let mut c = Client::connect(srv.gate).await;
    c.send(&pb::PlayerMainDataReq::default()).await;
    assert!(c.silent(300).await);
    c.send(&pb::PlayerPingReq { client_time_ms: 5 }).await;
    let ping = c.recv_one().await;
    assert_eq!(
        (
            ping.msg::<pb::PlayerPingRsp>().client_time_ms,
            ping.head.seq
        ),
        (5, None)
    );
}

/// After the token is checked, nothing but PlayerLoginReq (and the keep-alive) is taken until
/// the player has logged in: requests in between are dropped unanswered and change nothing.
#[tokio::test]
async fn requests_between_the_token_and_the_login_get_nothing() {
    let (srv, players) = server(&["a"]).await;
    let (a, token) = &players[0];
    let mut c = Client::connect(srv.gate).await;
    c.send(&verify(a, token)).await;
    let v = c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>();
    assert_eq!(v.status, Status::Ok as i32);
    c.send(&pb::PlayerMainDataReq::default()).await;
    c.send(&pb::UpdateTeamReq {
        char1: crate::common::SECOND,
        ..Default::default()
    })
    .await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    c.send(&pb::PlayerSceneRecordReq::default()).await;
    c.send(&pb::SendChatMsgReq::default()).await;
    assert!(c.silent(300).await, "nothing answered before the login");
    c.send(&pb::PlayerPingReq { client_time_ms: 7 }).await;
    let ping = c.recv_one().await.msg::<pb::PlayerPingRsp>();
    assert_eq!(ping.client_time_ms, 7, "the keep-alive still answered");

    c.send(&pb::PlayerLoginReq::default()).await;
    let login = c.recv_one().await.msg::<pb::PlayerLoginRsp>();
    assert_eq!(login.status, Status::Ok as i32);
    assert_eq!(
        login.scene_id, 9999,
        "still in the plaza: the scene change was dropped"
    );
    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = crate::common::next_named(&mut c, "PlayerMainDataRsp")
        .await
        .msg::<pb::PlayerMainDataRsp>();
    assert_eq!(
        main.team.unwrap().char1,
        crate::common::CHAR,
        "the team change was dropped"
    );
    c.send(&pb::UpdateTeamReq {
        char1: crate::common::SECOND,
        ..Default::default()
    })
    .await;
    let team = crate::common::next_named(&mut c, "UpdateTeamRsp")
        .await
        .msg::<pb::UpdateTeamRsp>();
    assert_eq!(team.status, Status::Ok as i32, "taken once logged in");
}

/// A new connection checks its token and logs in again: a login on one connection lets no
/// other connection skip its own.
#[tokio::test]
async fn each_connection_logs_in_for_itself() {
    let (srv, players) = server(&["a", "b"]).await;
    let (a, a_token) = &players[0];
    let (b, b_token) = &players[1];
    let (_logged_in, _) = login(srv.gate, a, a_token).await;
    let mut c = Client::connect(srv.gate).await;
    c.send(&verify(b, b_token)).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status,
        Status::Ok as i32
    );
    c.send(&pb::PlayerMainDataReq::default()).await;
    assert!(c.silent(300).await, "b has not logged in");
}

#[tokio::test]
async fn a_second_login_takes_over_with_the_newest_state() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut first, _) = login(srv.gate, p, token).await;
    first
        .send(&pb::UpdateTeamReq {
            char1: crate::common::SECOND,
            ..Default::default()
        })
        .await;
    assert_eq!(
        first.recv_one().await.msg::<pb::UpdateTeamRsp>().status,
        Status::Ok as i32
    );
    let (mut second, _) = login(srv.gate, p, token).await;
    second.send(&pb::PlayerMainDataReq::default()).await;
    let main = second.recv_one().await.msg::<pb::PlayerMainDataRsp>();
    assert_eq!(main.team.unwrap().char1, crate::common::SECOND);
    let told = crate::common::next_named(&mut first, "PlayerOfflineRsp")
        .await
        .msg::<pb::PlayerOfflineRsp>();
    assert_eq!(told.reason, pb::PlayerOfflineReason::AnotherLogin as i32);
    assert!(first.closed().await, "the first connection is closed");
}

#[tokio::test]
async fn login_is_in_the_plaza_unless_back_within_ten_minutes() {
    use crate::common::{enter_field, login_main};
    use bugfield::gamedata::{PLAZA, TUTORIAL};
    let (srv, players) = server_with(&["away", "back", "new"], |db, rows| {
        // "away" left a field 11 minutes ago.
        db.set_location(rows[0].player_id, 1, 1).unwrap();
        let left = bugfield::log::unix_now() - 11 * 60;
        db.put_counter(rows[0].player_id, bugfield::game::scene::LAST_LOGOUT, left)
            .unwrap();
        // "new" left in the middle of the tutorial.
        db.set_location(rows[2].player_id, TUTORIAL, rows[2].player_id)
            .unwrap();
    })
    .await;
    let (away, back, new) = (&players[0], &players[1], &players[2]);
    let (_c, main, frames) = login_main(srv.gate, &away.0, &away.1).await;
    assert_eq!(main.scene_id, PLAZA, "away for over 10 minutes: own plaza");
    assert_eq!(
        own_spot(&frames),
        Some(((2485, 0, 1001), (0, 4435, 0))),
        "at the plaza's spawn point"
    );
    let (_c, main, _) = login_main(srv.gate, &new.0, &new.1).await;
    assert_eq!(main.scene_id, TUTORIAL, "the tutorial is not left behind");

    let (mut c, _, _) = login_main(srv.gate, &back.0, &back.1).await;
    enter_field(&mut c).await;
    c.send(&pb::PlayerSceneRecordReq {
        data: Some(crate::common::moving(70)),
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_c, main, frames) = login_main(srv.gate, &back.0, &back.1).await;
    assert_eq!(main.scene_id, 1, "back right away: where they left");
    let ((x, _, z), _) = own_spot(&frames).expect("a position");
    assert_eq!((x, z), (70, 900), "at the spot they left");
}

/// Where the login's SceneDataNotice places the player: (pos, rot) as scene_spawn gives them.
fn own_spot(frames: &[crate::common::Frame]) -> Option<bugfield::gamedata::spawns::Spot> {
    let scene = frames
        .iter()
        .find(|f| f.name == "SceneDataNotice")
        .expect("the scene")
        .msg::<pb::SceneDataNotice>();
    let me = scene.data.unwrap().players[0].team.clone()?.char1?;
    let (p, r) = (me.pos?, me.rot?);
    Some(((p.x, p.y, p.z), (r.x, r.y, r.z)))
}

/// Log Out in the settings: PlayerOfflineRsp{LOGOUT} without packet id or seq, then the server
/// closes the connection; the player is saved as at any logout.
#[tokio::test]
async fn logging_out_closes_the_session() {
    use crate::common::enter_field;
    let (srv, players) = server(&["a"]).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    c.send(&pb::PlayerOfflineReq::default()).await;
    let f = crate::common::next_named(&mut c, "PlayerOfflineRsp").await;
    assert_eq!(
        (f.head.packet_id, f.head.seq),
        (None, None),
        "no packet_id or seq"
    );
    let rsp = f.msg::<pb::PlayerOfflineRsp>();
    assert_eq!(
        (rsp.status, rsp.reason),
        (Status::Ok as i32, pb::PlayerOfflineReason::Logout as i32)
    );
    assert!(c.closed().await, "the server closes the connection");
    let id = row.player_id;
    let counters = srv.store.call(move |db| db.counters(id)).await.unwrap();
    assert!(
        counters
            .iter()
            .any(|(k, v)| k == bugfield::game::scene::LAST_LOGOUT && *v > 0),
        "saved as a logout: {counters:?}"
    );
}

#[tokio::test]
async fn under_maintenance_a_login_is_refused_with_its_text() {
    // Its own var folder: the other tests share theirs (common::settings).
    let var = std::env::temp_dir().join(format!("bugfield-maintenance-{}", std::process::id()));
    std::fs::create_dir_all(&var).unwrap();
    std::fs::write(var.join("maintenance.txt"), "Back at 18:00\n").unwrap();
    let settings = bugfield::config::Settings {
        var: var.clone(),
        ..crate::common::settings()
    };
    let db = bugfield::store::Db::open_in_memory().unwrap();
    let (srv, players) = crate::common::server_on_settings(db, &["a"], settings, |_, _| {}).await;
    let (p, token) = &players[0];
    let mut c = Client::connect(srv.gate).await;
    c.send(&verify(p, token)).await;
    let r = c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>();
    assert_eq!(
        (r.status, r.is_server_open, r.text.as_str()),
        (
            Status::Serverundermaintenance as i32,
            false,
            "Back at 18:00"
        )
    );
    // Without the file, the next login goes through.
    std::fs::remove_file(var.join("maintenance.txt")).unwrap();
    let (_c, notices) = login(srv.gate, p, token).await;
    assert!(!notices.is_empty());
    std::fs::remove_dir_all(&var).unwrap();
}
