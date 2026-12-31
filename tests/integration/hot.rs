//! The hot channel with the client's requests (game::hot, game::scene): the channel window's
//! Hot Channel button (no channel, the scene the player is in, where they stand), and
//! Auto-Join Popular Channel at login and on scene changes that name no channel.

use bugfield::game::scene::{OWN, POPULAR, PREFER_CHANNEL};
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::PlayerRow;

use crate::common::{Client, TestServer, auto_join, login, next_named, reply_named, server};

const PLAZA: u32 = 9999;
const DEFAULT: i32 = pb::ChatChannelType::ChatChannelDefault as i32;

fn here() -> Option<pb::Vector3> {
    Some(pb::Vector3 {
        x: 2485,
        z: 1001,
        ..Default::default()
    })
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

/// A scene change: the reply's status and channel, and the scene's garden name when entered.
async fn go(c: &mut Client, req: pb::ChangeSceneChannelReq) -> (i32, u32, Option<String>) {
    let rsp: pb::ChangeSceneChannelRsp = ask(c, &req).await;
    if rsp.status != Status::Ok as i32 {
        return (rsp.status, 0, None);
    }
    let sd = next_named(c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let garden = sd.scene_garden_data.map(|g| g.garden_name);
    (rsp.status, rsp.channel_id, garden.filter(|n| !n.is_empty()))
}

/// The Hot Channel button in the scene the player is in.
async fn hot_button(c: &mut Client, scene_id: u32) -> (i32, u32, Option<String>) {
    let req = pb::ChangeSceneChannelReq {
        scene_id,
        pos: here(),
        ..Default::default()
    };
    go(c, req).await
}

/// Into the scene without a channel and without a position (a teleport, going home).
async fn into(c: &mut Client, scene_id: u32) -> u32 {
    let req = pb::ChangeSceneChannelReq {
        scene_id,
        ..Default::default()
    };
    go(c, req).await.1
}

async fn by_number(c: &mut Client, scene_id: u32, channel_label: u32) -> u32 {
    let req = pb::ChangeSceneChannelReq {
        scene_id,
        channel_label,
        ..Default::default()
    };
    go(c, req).await.1
}

/// Into `owner`'s plaza as a visitor (the plaza and the owner's UID).
async fn visit(c: &mut Client, owner: &PlayerRow) -> u32 {
    by_number(c, PLAZA, owner.label).await
}

async fn chat(c: &mut Client, text: &str) {
    let req = pb::SendChatMsgReq {
        r#type: DEFAULT,
        text: text.into(),
        ..Default::default()
    };
    let rsp: pb::SendChatMsgRsp = ask(c, &req).await;
    assert_eq!(rsp.status, Status::Ok as i32);
}

async fn switch(c: &mut Client, is_open: bool, password: &str) {
    let req = pb::SwitchGardenStatusReq {
        is_open,
        password: password.into(),
    };
    let rsp: pb::SwitchGardenStatusRsp = ask(c, &req).await;
    assert_eq!(rsp.status, Status::Ok as i32);
}

async fn log_in(srv: &TestServer, p: &(PlayerRow, String)) -> Client {
    login(srv.gate, &p.0, &p.1).await.0
}

/// The player's Auto-Join setting before they log in (kept on the player): `value` POPULAR or
/// OWN.
async fn setting_stored(srv: &TestServer, p: &PlayerRow, value: i64) {
    let pid = p.player_id;
    srv.store
        .call(move |db| db.put_counter(pid, PREFER_CHANNEL, value))
        .await
        .unwrap();
}

/// Logged in long after leaving (the login does not resume): where main data puts them and the
/// scene's garden name.
async fn login_place(srv: &TestServer, p: &(PlayerRow, String)) -> (u32, u32, Option<String>) {
    let (c, main, notices) = crate::common::login_main(srv.gate, &p.0, &p.1).await;
    drop(c);
    let sd = (notices.iter())
        .find(|f| f.name == "SceneDataNotice")
        .unwrap()
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let garden = sd.scene_garden_data.map(|g| g.garden_name);
    (
        main.scene_id,
        main.channel_id,
        garden.filter(|n| !n.is_empty()),
    )
}

/// Three visitors in the offline `owner`'s plaza, the first two chatting: a lively plaza.
async fn liven(
    srv: &TestServer,
    owner: &PlayerRow,
    visitors: &[(PlayerRow, String)],
) -> Vec<Client> {
    let mut cs = Vec::new();
    for p in visitors {
        let mut c = log_in(srv, p).await;
        assert_eq!(visit(&mut c, owner).await, owner.player_id);
        cs.push(c);
    }
    chat(&mut cs[0], "hello").await;
    chat(&mut cs[1], "hi there").await;
    cs
}

#[tokio::test]
async fn the_hot_channel_is_the_busiest_public_one_not_always_the_first() {
    let (srv, players) = server(&["a", "b", "c"]).await;
    let mut a = log_in(&srv, &players[0]).await;
    assert_eq!(
        hot_button(&mut a, PLAZA).await.1,
        1,
        "nobody anywhere: channel 1"
    );
    let mut b = log_in(&srv, &players[1]).await;
    let mut c = log_in(&srv, &players[2]).await;
    assert_eq!(by_number(&mut b, PLAZA, 40).await, 40);
    assert_eq!(by_number(&mut c, PLAZA, 40).await, 40);
    into(&mut a, PLAZA).await;
    assert_eq!(
        hot_button(&mut a, PLAZA).await.1,
        40,
        "where the players are"
    );
    assert_eq!(
        hot_button(&mut a, PLAZA).await.1,
        40,
        "pressed again there: stays"
    );
    into(&mut b, 2).await;
    assert_eq!(
        hot_button(&mut b, 2).await.1,
        1,
        "in a field: the field's channels"
    );
}

#[tokio::test]
async fn a_chatting_public_channel_beats_a_busier_quiet_one() {
    let (srv, players) = server(&["a", "b", "c", "d"]).await;
    let mut cs = Vec::new();
    for (p, channel) in players[1..].iter().zip([7, 7, 9]) {
        let mut c = log_in(&srv, p).await;
        assert_eq!(by_number(&mut c, PLAZA, channel).await, channel);
        cs.push(c);
    }
    let mut a = log_in(&srv, &players[0]).await;
    assert_eq!(
        hot_button(&mut a, PLAZA).await.1,
        7,
        "two quiet against one quiet"
    );
    chat(&mut cs[2], "anyone?").await;
    into(&mut a, PLAZA).await;
    assert_eq!(
        hot_button(&mut a, PLAZA).await.1,
        9,
        "one chatting beats two quiet"
    );
}

#[tokio::test]
async fn the_hot_button_leads_into_a_lively_plaza_whose_owner_is_offline() {
    let (srv, players) = server(&["a", "b", "c", "d", "owner"]).await;
    let owner = &players[4].0;
    let _in = liven(&srv, owner, &players[1..4]).await;
    let mut a = log_in(&srv, &players[0]).await;
    let (status, channel, garden) = hot_button(&mut a, PLAZA).await;
    assert_eq!((status, channel), (Status::Ok as i32, owner.player_id));
    assert_eq!(
        garden.as_deref(),
        Some("owner"),
        "shown as the owner's plaza"
    );
}

#[tokio::test]
async fn a_plaza_with_too_few_players_or_chatters_is_not_hot() {
    let (srv, players) = server(&["a", "b", "c", "owner"]).await;
    let owner = &players[3].0;
    let mut b = log_in(&srv, &players[1]).await;
    let mut c = log_in(&srv, &players[2]).await;
    visit(&mut b, owner).await;
    visit(&mut c, owner).await;
    chat(&mut b, "hello").await;
    chat(&mut c, "hi").await;
    let mut a = log_in(&srv, &players[0]).await;
    assert_eq!(
        hot_button(&mut a, PLAZA).await.1,
        1,
        "two players, two chatting"
    );
}

#[tokio::test]
async fn three_players_with_one_chatter_do_not_make_a_plaza_hot() {
    let (srv, players) = server(&["a", "b", "c", "d", "owner"]).await;
    let owner = &players[4].0;
    let mut cs = Vec::new();
    for p in &players[1..4] {
        let mut c = log_in(&srv, p).await;
        visit(&mut c, owner).await;
        cs.push(c);
    }
    chat(&mut cs[0], "anyone?").await;
    let mut a = log_in(&srv, &players[0]).await;
    assert_eq!(
        hot_button(&mut a, PLAZA).await.1,
        1,
        "three players, one chatter"
    );
}

#[tokio::test]
async fn closed_and_password_plazas_are_never_hot() {
    let (srv, players) = server(&["a", "b", "c", "owner"]).await;
    let owner_row = &players[3].0;
    let mut owner = log_in(&srv, &players[3]).await;
    let mut cs = Vec::new();
    for p in &players[1..3] {
        let mut c = log_in(&srv, p).await;
        assert_eq!(visit(&mut c, owner_row).await, owner_row.player_id);
        cs.push(c);
    }
    chat(&mut cs[0], "hello").await;
    chat(&mut owner, "welcome").await;
    let mut a = log_in(&srv, &players[0]).await;
    let press = async |a: &mut Client| {
        let channel = hot_button(a, PLAZA).await.1;
        if channel != 1 {
            into(a, PLAZA).await; // home again, out of the plaza it counted in
        }
        channel
    };
    assert_eq!(
        press(&mut a).await,
        owner_row.player_id,
        "open, the owner chatting too"
    );
    switch(&mut owner, false, "").await;
    assert_eq!(press(&mut a).await, 1, "closed while the visitors stay in");
    switch(&mut owner, false, "1234").await;
    assert_eq!(press(&mut a).await, 1, "a password");
    switch(&mut owner, true, "").await;
    assert_eq!(press(&mut a).await, owner_row.player_id, "open again");
}

/// Each login is a player's first in a long while (a login soon after leaving resumes).
#[tokio::test]
async fn login_with_auto_join_lands_in_the_hot_channel() {
    let names = ["early", "b", "c", "d", "owner", "late", "later"];
    let (srv, players) = server(&names).await;
    let owner = &players[4].0;
    for p in [&players[0], &players[5], &players[6]] {
        setting_stored(&srv, &p.0, POPULAR).await;
    }
    assert_eq!(
        login_place(&srv, &players[0]).await,
        (PLAZA, 1, None),
        "nobody anywhere: the first public channel, no longer the own plaza"
    );
    let _in = liven(&srv, owner, &players[1..4]).await;
    assert_eq!(
        login_place(&srv, &players[5]).await,
        (PLAZA, owner.player_id, Some("owner".into())),
        "the lively plaza of an offline owner, from the copy its channel keeps"
    );
    let _owner = log_in(&srv, &players[4]).await;
    assert_eq!(
        login_place(&srv, &players[6]).await,
        (PLAZA, owner.player_id, Some("owner".into())),
        "the owner online (in their own plaza now): from their own state"
    );
}

#[tokio::test]
async fn login_without_auto_join_is_the_own_plaza() {
    let names = ["never", "off", "c", "d", "e", "owner"];
    let (srv, players) = server(&names).await;
    let owner = &players[5].0;
    setting_stored(&srv, &players[1].0, OWN).await;
    let _in = liven(&srv, owner, &players[2..5]).await;
    for (p, why) in [(&players[0], "never set: off"), (&players[1], "turned off")] {
        let (scene, channel, _) = login_place(&srv, p).await;
        assert_eq!((scene, channel), (PLAZA, p.0.player_id), "{why}");
    }
}

#[tokio::test]
async fn scene_changes_without_a_channel_go_by_the_setting() {
    let (srv, players) = server(&["a", "b", "c", "d", "owner"]).await;
    let (me, owner) = (players[0].0.player_id, &players[4].0);
    let _in = liven(&srv, owner, &players[1..4]).await;
    let mut a = log_in(&srv, &players[0]).await;
    into(&mut a, 2).await;
    assert_eq!(
        into(&mut a, PLAZA).await,
        me,
        "off, back from a field: own plaza"
    );
    auto_join(&mut a, true).await;
    into(&mut a, 2).await;
    assert_eq!(
        into(&mut a, PLAZA).await,
        owner.player_id,
        "on: the hot plaza"
    );
    assert_eq!(
        into(&mut a, PLAZA).await,
        owner.player_id,
        "going home from it: still hot"
    );
    assert_eq!(
        into(&mut a, 2).await,
        1,
        "on, into a field: its hot channel"
    );
    assert_eq!(
        by_number(&mut a, PLAZA, 40).await,
        40,
        "a channel by number: as asked"
    );
    let owner_label = owner.label;
    assert_eq!(
        by_number(&mut a, PLAZA, owner_label).await,
        owner.player_id,
        "a visit"
    );
    auto_join(&mut a, false).await;
    assert_eq!(into(&mut a, 2).await, me, "off, into a field: own channel");
}

#[tokio::test]
async fn later_visitors_of_an_offline_owners_plaza_see_it_as_the_first_did() {
    let (srv, players) = server(&["a", "b", "owner"]).await;
    let owner = &players[2].0;
    let mut a = log_in(&srv, &players[0]).await;
    let first = go(
        &mut a,
        pb::ChangeSceneChannelReq {
            scene_id: PLAZA,
            channel_label: owner.label,
            ..Default::default()
        },
    )
    .await;
    let mut b = log_in(&srv, &players[1]).await;
    let later = go(
        &mut b,
        pb::ChangeSceneChannelReq {
            scene_id: PLAZA,
            channel_label: owner.label,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(first, later);
    assert_eq!(later.2.as_deref(), Some("owner"));
}

#[tokio::test]
async fn in_a_field_the_button_and_auto_join_go_to_its_busiest_public_channel() {
    let (srv, players) = server(&["a", "b", "c", "d"]).await;
    let mut cs = Vec::new();
    for (p, channel) in players[1..].iter().zip([7, 7, 9]) {
        let mut c = log_in(&srv, p).await;
        assert_eq!(by_number(&mut c, 2, channel).await, channel);
        cs.push(c);
    }
    let mut a = log_in(&srv, &players[0]).await;
    into(&mut a, 2).await;
    assert_eq!(hot_button(&mut a, 2).await.1, 7, "the button: the busiest");
    chat(&mut cs[2], "over here").await;
    assert_eq!(hot_button(&mut a, 2).await.1, 9, "the button: chat first");
    auto_join(&mut a, true).await;
    into(&mut a, PLAZA).await;
    assert_eq!(into(&mut a, 2).await, 9, "Auto-Join: the same channel");
}
