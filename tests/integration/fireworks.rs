//! Fireworks over the plazas (game::fireworks): the reminder, the start, and who comes later.
//! The parties' clock is set ahead, so each comes seconds after the server starts.

use bugfield::config::{FireworksShow, Settings, WorldSettings};
use bugfield::gamedata::fireworks::{DURATION, PARTY};
use bugfield::log::unix_now;
use bugfield::proto::pb;
use bugfield::store::Db;

use crate::common::{
    Client, enter_field, game_data, login, next_named, server_on_settings, settings, try_named,
};

const DAY: i64 = 86_400;
/// 20:25 on the parties' clock (UTC+9), a party's start, as seconds into a UTC day.
const START: i64 = 11 * 3600 + 25 * 60;
/// 19:50 there, the last reminder before it.
const REMINDER: i64 = 10 * 3600 + 50 * 60;

/// The clock set so that it is `of_day` in `seconds` from now.
fn set_to(of_day: i64, seconds: i64) -> Settings {
    game_data(); // Loading the tables takes seconds: not after the clock is set
    Settings {
        world: WorldSettings {
            fireworks: true,
            fireworks_ahead_s: (of_day - seconds - unix_now()).rem_euclid(DAY),
            ..settings().world
        },
        ..settings()
    }
}

async fn plaza(c: &mut Client, owner: u32) -> pb::SceneData {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: owner,
        ..Default::default()
    })
    .await;
    let told: pb::SceneDataNotice = next_named(c, "SceneDataNotice").await.msg();
    told.data.unwrap()
}

/// Everyone online is told of the start, in a field too; a plaza entered during the party has
/// it, a field has not.
#[tokio::test]
async fn a_party_begins() {
    let db = Db::open_in_memory().unwrap();
    let set = set_to(START, 3);
    let (srv, players) = server_on_settings(db, &["a", "b"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut b).await;
    let mut starts = vec![];
    for c in [&mut a, &mut b] {
        let told = try_named(c, "FireworksStartNotice", 6000).await.unwrap();
        let told: pb::FireworksStartNotice = told.msg();
        starts.push(told.fireworks_info.unwrap());
        assert!(try_named(c, "FireworksStartNotice", 1500).await.is_none());
    }
    assert_eq!(starts[0], starts[1]);
    let party = starts[0];
    assert_eq!(
        (party.fireworks_id, i64::from(party.fireworks_duration_time)),
        (PARTY, DURATION)
    );
    let ago = unix_now() - party.fireworks_start_time;
    assert!(
        (0..=12).contains(&ago),
        "it began {ago} s ago, in real time"
    );
    let home = plaza(&mut a, players[0].0.label).await;
    assert_eq!(home.fireworks_info, Some(party));
    b.send(&pb::ChangeSceneChannelReq {
        scene_id: 2,
        ..Default::default()
    })
    .await;
    let field: pb::SceneDataNotice = next_named(&mut b, "SceneDataNotice").await.msg();
    assert_eq!(field.data.unwrap().fireworks_info, None);
}

#[tokio::test]
async fn players_are_reminded() {
    let db = Db::open_in_memory().unwrap();
    let set = set_to(REMINDER, 3);
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let told = try_named(&mut a, "GmNotice", 6000).await.unwrap();
    let told: pb::GmNotice = told.msg();
    assert_eq!(told.notice, [""]);
    let [hour] = &told.global_notice[..] else {
        panic!("{told:?}");
    };
    assert_eq!(hour.text_type, pb::RollNoticeType::Fireworks as i32);
    let mut slots: Vec<(u32, &str)> = (hour.context.iter())
        .map(|(language, hour)| (*language, hour.as_str()))
        .collect();
    slots.sort_unstable();
    assert_eq!(slots, [0, 1, 2, 3, 4, 5].map(|l| (l, "20")));
    assert!(try_named(&mut a, "GmNotice", 1500).await.is_none(), "once");
    assert_eq!(plaza(&mut a, players[0].0.label).await.fireworks_info, None);
}

/// Turned off, there is neither notice nor party.
#[tokio::test]
async fn fireworks_can_be_off() {
    let db = Db::open_in_memory().unwrap();
    let mut set = set_to(START, 2);
    set.world.fireworks = false;
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(
        try_named(&mut a, "FireworksStartNotice", 4000)
            .await
            .is_none()
    );
    assert_eq!(plaza(&mut a, players[0].0.label).await.fireworks_info, None);
}

/// A server started in the middle of a party tells nobody it began; a plaza still shows it.
#[tokio::test]
async fn a_party_already_going_on() {
    let db = Db::open_in_memory().unwrap();
    let set = set_to(START, -300);
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(
        try_named(&mut a, "FireworksStartNotice", 1500)
            .await
            .is_none()
    );
    let party = plaza(&mut a, players[0].0.label)
        .await
        .fireworks_info
        .unwrap();
    let ago = unix_now() - party.fireworks_start_time;
    assert!((300..=310).contains(&ago), "{ago} s ago");
}

/// The show of our own while it runs: a party of the evening that starts in its while shows its
/// row, to everyone and in a plaza entered later.
#[tokio::test]
async fn a_party_in_the_shows_while_is_the_shows() {
    let db = Db::open_in_memory().unwrap();
    let mut set = set_to(START, 3);
    let start = unix_now() + set.world.fireworks_ahead_s + 3;
    set.world.fireworks_show = Some(FireworksShow {
        party: 10_007,
        from: start - 3_600,
        until: start + 3_600,
        extra: vec![],
    });
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let told = try_named(&mut a, "FireworksStartNotice", 6000)
        .await
        .unwrap();
    let party = told
        .msg::<pb::FireworksStartNotice>()
        .fireworks_info
        .unwrap();
    assert_eq!(party.fireworks_id, 10_007);
    let home = plaza(&mut a, players[0].0.label).await;
    assert_eq!(home.fireworks_info, Some(party));
}

/// After its while the evening's party is the game's again.
#[tokio::test]
async fn a_party_after_the_shows_while_is_the_games() {
    let db = Db::open_in_memory().unwrap();
    let mut set = set_to(START, 3);
    let start = unix_now() + set.world.fireworks_ahead_s + 3;
    set.world.fireworks_show = Some(FireworksShow {
        party: 10_007,
        from: start - 7_200,
        until: start - 3_600,
        extra: vec![],
    });
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let told = try_named(&mut a, "FireworksStartNotice", 6000)
        .await
        .unwrap();
    let party = told
        .msg::<pb::FireworksStartNotice>()
        .fireworks_info
        .unwrap();
    assert_eq!(party.fireworks_id, PARTY);
}

/// An extra party begins at its time, at any hour, with the show's row; a plaza entered during
/// it has it, and it is told once.
#[tokio::test]
async fn an_extra_party_begins_at_its_time() {
    let db = Db::open_in_memory().unwrap();
    game_data();
    let at = unix_now() + 3;
    let mut set = settings();
    set.world.fireworks = true;
    set.world.fireworks_ahead_s = 0;
    set.world.fireworks_show = Some(FireworksShow {
        party: 10_007,
        from: at - 60,
        until: at + 60,
        extra: vec![at],
    });
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let told = try_named(&mut a, "FireworksStartNotice", 6000)
        .await
        .unwrap();
    let party = told
        .msg::<pb::FireworksStartNotice>()
        .fireworks_info
        .unwrap();
    assert_eq!(
        (
            party.fireworks_id,
            party.fireworks_start_time,
            i64::from(party.fireworks_duration_time)
        ),
        (10_007, at, DURATION)
    );
    assert!(
        try_named(&mut a, "FireworksStartNotice", 1500)
            .await
            .is_none(),
        "once"
    );
    assert_eq!(
        plaza(&mut a, players[0].0.label).await.fireworks_info,
        Some(party)
    );
}

/// With fireworks off an extra party does not begin either.
#[tokio::test]
async fn an_extra_party_keeps_to_fireworks_off() {
    let db = Db::open_in_memory().unwrap();
    game_data();
    let at = unix_now() + 2;
    let mut set = settings();
    set.world.fireworks = false;
    set.world.fireworks_show = Some(FireworksShow {
        party: 10_007,
        from: at - 60,
        until: at + 60,
        extra: vec![at],
    });
    let (srv, players) = server_on_settings(db, &["a"], set, |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(
        try_named(&mut a, "FireworksStartNotice", 4000)
            .await
            .is_none()
    );
    assert_eq!(plaza(&mut a, players[0].0.label).await.fireworks_info, None);
}
