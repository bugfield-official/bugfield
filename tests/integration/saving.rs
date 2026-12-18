//! What reaches the database: stopping the server saves every online player as at a logout,
//! and a request whose writes fail ends its player's session, so the next login loads what is
//! saved instead of what memory believed.

use bugfield::gamedata::PLAZA;
use bugfield::proto::pb;
use bugfield::store::Db;

use crate::common::{enter_field, login, server, server_on};

const LAST_LOGOUT: &str = "last_logout";

#[tokio::test]
async fn stopping_saves_every_online_player() {
    let (srv, players) = server(&["a"]).await;
    let id = players[0].0.player_id;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let before = bugfield::log::unix_now();

    srv.running.stop().await;
    let told = crate::common::next_named(&mut c, "PlayerOfflineRsp")
        .await
        .msg::<pb::PlayerOfflineRsp>();
    assert_eq!(told.reason, pb::PlayerOfflineReason::ServerShutdown as i32);
    assert!(c.closed().await, "the player is let go");
    let counters = srv.store.call(move |db| db.counters(id)).await.unwrap();
    let logout = counters
        .iter()
        .find(|(k, _)| k == LAST_LOGOUT)
        .map(|(_, v)| *v);
    assert!(
        logout.is_some_and(|t| t >= before),
        "the logout time is saved before stop returns: {counters:?}"
    );
}

#[tokio::test]
async fn a_failed_save_ends_the_session() {
    let path = std::env::temp_dir().join(format!("bugfield-save-failed-{}.db", std::process::id()));
    let (srv, players) = server_on(Db::open(&path).unwrap(), &["a"], |_, _| {}).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;

    // The database refuses the next location change behind the server's back.
    let side = rusqlite::Connection::open(&path).unwrap();
    side.execute_batch(
        "CREATE TRIGGER no_saves BEFORE UPDATE OF scene_id ON players \
         BEGIN SELECT RAISE(ABORT, 'disk gone'); END;",
    )
    .unwrap();
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: PLAZA,
        ..Default::default()
    })
    .await;
    assert!(c.closed().await, "the session ends when its writes fail");

    side.execute_batch("DROP TRIGGER no_saves").unwrap();
    let id = row.player_id;
    let saved = srv
        .store
        .call(move |db| db.player(id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.scene_id, 1, "the database still has the field");
    let (_c, _) = login(srv.gate, row, token).await;

    drop(side);
    srv.running.stop().await;
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
    }
}
