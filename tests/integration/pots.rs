//! Pots and leaves (game::pots), with the client's requests: the day's maps
//! (GenericGameBReq{6}), a map's pots (GetCollectMoonInfoReq) and one used
//! (EmotionMoonInteractReq). The pots here are those of the day the test runs on.

use bugfield::game::pots;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, game_data, game_day, login, next_named, reply_named, server, server_with,
};

const OK: i32 = Status::Ok as i32;
const NOT_MATCH: i32 = Status::CollectMoonNotMatch as i32;
/// CollectedItems kind of the pots used on a game day, with the day's number.
const USED: i64 = 200_000;
/// Every map that has pots on some weekday.
const EVERY_MAP: [u32; 7] = [1, 2, 3, 5, 1001, 1002, 1003];

/// Today's first map with pots, and its pots.
fn today() -> (u32, Vec<u32>) {
    let map = pots::maps(game_day())[0];
    (map, pots::of_map(&game_data().pots, map, game_day()))
}

async fn enter(c: &mut Client, scene_id: u32) {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id,
        ..Default::default()
    })
    .await;
    let r: pb::ChangeSceneChannelRsp = reply_named(c, "ChangeSceneChannelRsp").await.msg();
    assert_eq!(r.status, OK, "enter {scene_id}");
}

/// A map's pots as (id, used).
async fn listed(c: &mut Client, scene_id: u32) -> Vec<(u32, bool)> {
    c.send(&pb::GetCollectMoonInfoReq { scene_id }).await;
    let r: pb::GetCollectMoonInfoRsp = reply_named(c, "GetCollectMoonInfoRsp").await.msg();
    assert_eq!((r.status, r.scene_id), (OK, scene_id));
    (r.emotion_moons.iter())
        .map(|m| (m.moon_id, m.interacted))
        .collect()
}

async fn click(c: &mut Client, emotion_moon_id: u32) -> pb::EmotionMoonInteractRsp {
    c.send(&pb::EmotionMoonInteractReq { emotion_moon_id })
        .await;
    reply_named(c, "EmotionMoonInteractRsp").await.msg()
}

fn fresh(ids: &[u32]) -> Vec<(u32, bool)> {
    ids.iter().map(|&id| (id, false)).collect()
}

#[tokio::test]
async fn the_client_is_told_the_days_maps() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::GenericGameBReq {
        generic_msg_id: 6,
        ..Default::default()
    })
    .await;
    let r: pb::GenericGameBRsp = reply_named(&mut c, "GenericGameBRsp").await.msg();
    assert_eq!(r.status, OK);
    let told: Vec<i64> = r.params.iter().map(|p| p.int_value).collect();
    let due: Vec<i64> = (pots::maps(game_day()).iter())
        .map(|&map| map.into())
        .collect();
    assert_eq!(told, due);
}

#[tokio::test]
async fn each_map_lists_its_pots_on_its_days_only() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for map in EVERY_MAP {
        enter(&mut c, map).await;
        let due = pots::of_map(&game_data().pots, map, game_day());
        assert_eq!(listed(&mut c, map).await, fresh(&due), "map {map}");
    }
    for map in [0, 4, 9999] {
        assert_eq!(listed(&mut c, map).await, [], "map {map} has none");
    }
}

#[tokio::test]
async fn a_used_pot_stays_marked_for_the_day() {
    let (srv, players) = server(&["a", "b"]).await;
    let (map, here) = today();
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter(&mut c, map).await;
    let r = click(&mut c, here[1]).await;
    assert_eq!(r.status, OK);
    let info = r.info.unwrap();
    assert_eq!((info.moon_id, info.interacted), (here[1], true));

    let mut due = fresh(&here);
    due[1].1 = true;
    assert_eq!(listed(&mut c, map).await, due, "still there, marked");
    let again = click(&mut c, here[1]).await;
    assert_eq!((again.status, again.info), (NOT_MATCH, None), "once a day");
    assert_eq!(listed(&mut c, map).await, due);

    // Out of the field and back, then a new login.
    enter(&mut c, 9999).await;
    enter(&mut c, map).await;
    assert_eq!(listed(&mut c, map).await, due, "after leaving the field");
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(listed(&mut c, map).await, due, "after a new login");

    // Another player's pots are their own.
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(listed(&mut b, map).await, fresh(&here));
}

#[tokio::test]
async fn a_pot_pays_nothing_and_its_moons_pay_as_ever() {
    let (srv, players) = server(&["a"]).await;
    let (map, here) = today();
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter(&mut c, map).await;
    for &pot in &here {
        c.send(&pb::EmotionMoonInteractReq {
            emotion_moon_id: pot,
        })
        .await;
        loop {
            let f = c.recv_one().await;
            assert_ne!(f.name, "PackNotice", "pot {pot} paid something");
            if f.name == "EmotionMoonInteractRsp" {
                assert_eq!(f.msg::<pb::EmotionMoonInteractRsp>().status, OK);
                break;
            }
        }
    }
    assert!(listed(&mut c, map).await.iter().all(|&(_, used)| used));

    c.send(&pb::CollectMoonReq {
        moon_id: 11_053_041,
    })
    .await;
    let r: pb::CollectMoonRsp = reply_named(&mut c, "CollectMoonRsp").await.msg();
    assert_eq!((r.status, r.rewards.len()), (OK, 1));
}

#[tokio::test]
async fn only_the_pots_of_the_players_map_can_be_used() {
    let (srv, players) = server(&["a"]).await;
    let (map, here) = today();
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter(&mut c, 9999).await;
    assert_eq!(click(&mut c, here[0]).await.status, NOT_MATCH, "elsewhere");

    enter(&mut c, map).await;
    let data = game_data();
    let undrawn = (data.pots[&map].drawn.iter()).find(|id| !here.contains(id));
    let other_map = (data.pots.iter())
        .find(|(m, _)| !pots::maps(game_day()).contains(m))
        .map(|(_, s)| s.fixed[0]);
    let small_moon = 11_001_001;
    for id in [0, 1, small_moon]
        .into_iter()
        .chain(undrawn.copied())
        .chain(other_map)
    {
        let r = click(&mut c, id).await;
        assert_eq!((r.status, r.info), (NOT_MATCH, None), "{id}");
    }
    assert_eq!(listed(&mut c, map).await, fresh(&here), "nothing was used");
}

/// A pot used on another day, in a player's records.
fn used(db: &Db, player_id: u32, pot: u32, day: i64) {
    db.put_record(
        player_id,
        System::CollectedItems,
        USED + day,
        pot.into(),
        &[],
    )
    .unwrap();
}

#[tokio::test]
async fn yesterdays_pots_are_there_again() {
    let (map, here) = today();
    let (srv, players) = server_with(&["a"], |db, p| {
        used(db, p[0].player_id, here[0], game_day() - 1);
        used(db, p[0].player_id, here[1], game_day());
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut due = fresh(&here);
    due[1].1 = true;
    assert_eq!(listed(&mut c, map).await, due);
    enter(&mut c, map).await;
    assert_eq!(click(&mut c, here[0]).await.status, OK);
}

/// The notice is for players the day turns on: a login is told by its own requests.
#[tokio::test]
async fn a_login_is_not_told_that_the_moons_are_back() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let told = |name: &str| name == "CollectMoonInfoUpdateNotice";
    assert!(!frames.iter().any(|f| told(f.name)));
    c.send(&pb::GetCollectMoonInfoReq { scene_id: 1 }).await;
    let _ = next_named(&mut c, "GetCollectMoonInfoRsp").await;
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(200)).await {
        assert!(!told(f.name));
    }
}
