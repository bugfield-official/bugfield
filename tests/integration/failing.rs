//! A part of the server that fails ends the whole of it, so that it is started again
//! (`Running::failed`, which main waits for beside the signals).

use std::time::Duration;

use bugfield::log::Log;
use bugfield::server::{Running, start_with, watched};
use bugfield::store::{Db, StoreHandle};
use tokio::time::timeout;

use crate::common::{settings, shared_data};

const SOON: Duration = Duration::from_millis(300);
const LATE: Duration = Duration::from_secs(5);

async fn server() -> (Running, StoreHandle) {
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let running = start_with(settings(), shared_data(), Log::null(), store.clone())
        .await
        .unwrap();
    (running, store)
}

#[tokio::test]
async fn a_server_that_runs_has_not_failed() {
    let (running, store) = server().await;
    assert!(timeout(SOON, running.failed()).await.is_err());
    // A refused write is an answer, not a failure.
    let refused = store.call(|db| db.set_password_hash(-1, "x")).await;
    drop(refused);
    running.maintenance().await;
    assert!(timeout(SOON, running.failed()).await.is_err());
}

#[tokio::test]
async fn a_database_job_that_panics_is_a_failure() {
    let (running, store) = server().await;
    assert!(store.call::<()>(|_| panic!("a job")).await.is_err());
    assert_eq!(
        timeout(LATE, running.failed()).await.unwrap(),
        "the database"
    );
    // Stopping such a server still ends.
    timeout(LATE, running.stop()).await.unwrap();
}

#[tokio::test]
async fn a_game_that_ended_is_a_failure_once_its_writes_are_in() {
    let (running, store) = server().await;
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let written = store.clone();
    running.stop().await;
    // A write still on its way when the game has ended.
    let late = tokio::spawn(async move {
        written
            .call(move |db| {
                let _ = wait.recv();
                db.create_account("late").map(|_| ())
            })
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        timeout(SOON, running.failed()).await.is_err(),
        "it waits for the write"
    );
    go.send(()).unwrap();
    assert_eq!(timeout(LATE, running.failed()).await.unwrap(), "the game");
    late.await.unwrap().unwrap();
    let there = store.call(|db| db.credentials_by_name("late")).await;
    assert!(there.unwrap().is_some());
}

#[tokio::test]
async fn a_part_is_seen_to_end_when_it_panics_and_when_it_is_done() {
    async fn ended(mut part: tokio::sync::watch::Receiver<()>) -> bool {
        timeout(SOON, async { while part.changed().await.is_ok() {} })
            .await
            .is_ok()
    }
    assert!(ended(watched(async { panic!("a part") })).await);
    assert!(ended(watched(async {})).await);
    assert!(!ended(watched(std::future::pending())).await);
}
