//! The weather forecast through the generic request, and generic ids not built.

use bugfield::config::{Settings, WorldSettings};
use bugfield::game::weather;
use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};
use bugfield::store::Db;

use crate::common::{Client, login, next_named, server, server_on_settings, settings};

/// The weather of a scene as it is entered, and its forecast.
async fn weather_in(c: &mut Client, scene_id: u32, label: u32) -> (i32, Vec<pb::CommonParam>) {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id,
        channel_label: label,
        ..Default::default()
    })
    .await;
    let told: pb::SceneDataNotice = next_named(c, "SceneDataNotice").await.msg();
    c.send(&pb::GenericSceneBReq {
        generic_msg_id: 4,
        ..Default::default()
    })
    .await;
    let forecast: pb::GenericSceneBRsp = next_named(c, "GenericSceneBRsp").await.msg();
    (told.data.unwrap().weather_type, forecast.params)
}

/// With rain in the plaza only, a field is sunny whatever the hour, and the plaza has the weather.
#[tokio::test]
async fn a_field_stays_sunny_with_rain_in_the_plaza_only() {
    let world = WorldSettings {
        rain_in_plaza_only: true,
        ..settings().world
    };
    let set = Settings {
        world: world.clone(),
        ..settings()
    };
    let db = Db::open_in_memory().unwrap();
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (field, forecast) = weather_in(&mut c, 1, 0).await;
    assert_eq!(field, pb::WeatherType::Sunny as i32);
    assert!(forecast.iter().all(|h| h.string_value == "0"));
    let before = weather::now(&world, unix_now()) as i32;
    let (plaza, forecast) = weather_in(&mut c, 9999, players[0].0.label).await;
    let after = weather::now(&world, unix_now()) as i32;
    assert!([before, after].contains(&plaza));
    let told: Vec<_> = forecast.iter().map(|h| h.string_value.as_str()).collect();
    let due = weather::forecast(&world, 9999, unix_now());
    let due: Vec<_> = due.iter().map(|h| h.string_value.as_str()).collect();
    // The hour may turn in between.
    assert!(told == due || told[1..] == due[..11], "{told:?}, {due:?}");
}

#[tokio::test]
async fn the_forecast_answers_and_other_generic_ids_are_closed() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (id, status, n) in [(4, Status::Ok, 12), (99, Status::ModuleClose, 0)] {
        c.send(&pb::GenericSceneBReq {
            generic_msg_id: id,
            ..Default::default()
        })
        .await;
        let r = next_named(&mut c, "GenericSceneBRsp")
            .await
            .msg::<pb::GenericSceneBRsp>();
        assert_eq!(
            (r.status, r.params.len()),
            (status as i32, n),
            "generic id {id}"
        );
    }
}

/// Generic game requests with no handler stay MODULE_CLOSE (the id is in the refusal's log).
#[tokio::test]
async fn generic_game_ids_not_built_are_closed() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let closed = Status::ModuleClose as i32;
    c.send(&pb::GenericGameAReq {
        generic_msg_id: 6,
        ..Default::default()
    })
    .await;
    let a = next_named(&mut c, "GenericGameARsp").await;
    assert_eq!(
        a.msg::<pb::GenericGameARsp>().status,
        closed,
        "A: emotion moon scene"
    );
    c.send(&pb::GenericGameBReq {
        generic_msg_id: 4,
        ..Default::default()
    })
    .await;
    let b = next_named(&mut c, "GenericGameBRsp").await;
    assert_eq!(b.msg::<pb::GenericGameBRsp>().status, closed, "B: weather");
}
