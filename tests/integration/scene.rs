use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use bugfield::store::PlayerRow;

use crate::common::{
    CHAR, Client, OUTFIT, auto_join, enter_field, login, reply_named, server, server_with,
};

fn v(x: i32, y: i32, z: i32) -> Option<pb::Vector3> {
    Some(pb::Vector3 {
        x,
        y,
        z,
        ..Default::default()
    })
}

#[tokio::test]
async fn entering_a_field_never_visited() {
    let (srv, players) = server(&["a"]).await;
    let p = &players[0].0;
    let (mut c, _) = login(srv.gate, p, &players[0].1).await;
    auto_join(&mut c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 2,
        ..Default::default()
    })
    .await;
    let got = c.recv(4).await;
    let names: Vec<&str> = got.iter().map(|f| f.name).collect();
    assert_eq!(
        names,
        [
            "ChangeSceneChannelRsp",
            "SceneDataNotice",
            "ChatMsgRecordInitNotice",
            "ServerSceneSyncDataNotice"
        ]
    );
    let rsp = got[0].msg::<pb::ChangeSceneChannelRsp>();
    assert_eq!(
        (rsp.status, rsp.scene_id, rsp.channel_id),
        (Status::Ok as i32, 2, 1),
        "a field without a chosen channel: the first public channel with room"
    );
    assert_eq!(
        got[0].head.packet_id,
        Some(c.pkt),
        "the reply carries the packet id"
    );
    let sd = got[1].msg::<pb::SceneDataNotice>().data.unwrap();
    assert_eq!((sd.scene_id, sd.channel_label), (2, 1));
    assert!(!crate::common::game_data().areas[&2].is_empty());
    assert!(
        sd.areas.is_empty(),
        "no area open yet: none listed (a closed one is not)"
    );
    let chests: Vec<(u32, u32, i32)> = (sd.treasure_boxes.iter())
        .map(|b| (b.index, b.box_id, b.state))
        .collect();
    let config: Vec<(u32, u32, i32)> = (crate::common::game_data().chests.of_scene(2).iter())
        .map(|c| (c.index, c.box_id, pb::TreasureBoxState::Close as i32))
        .collect();
    assert!(!config.is_empty());
    assert_eq!(chests, config, "every chest of the field, closed");
    let me = sd.players[0].team.as_ref().unwrap().char1.as_ref().unwrap();
    assert_eq!(me.outfit_preset.as_ref().unwrap().clothes, OUTFIT);
    let enter = got[3].msg::<pb::ServerSceneSyncDataNotice>();
    assert_eq!(
        enter.data[0].server_data[0]
            .player
            .as_ref()
            .unwrap()
            .player_id,
        p.player_id
    );
}

#[tokio::test]
async fn public_channels_and_refusals() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        channel_label: 40,
        ..Default::default()
    })
    .await;
    assert_eq!(
        c.recv(4).await[0]
            .msg::<pb::ChangeSceneChannelRsp>()
            .channel_id,
        40
    );
    let dungeon = crate::common::game_data()
        .scenes
        .values()
        .find(|s| s.kind == bugfield::gamedata::SceneKind::Dungeon)
        .unwrap()
        .id;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: dungeon,
        ..Default::default()
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::ChangeSceneChannelRsp>().status,
        Status::CfgNotFound as i32
    );
    c.send(&pb::ChangeSceneChannelReq {
        target_player_label: 9_999_999,
        ..Default::default()
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::ChangeSceneChannelRsp>().status,
        Status::PlayerNotFound as i32
    );
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        channel_label: 3_999_999,
        ..Default::default()
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::ChangeSceneChannelRsp>().status,
        Status::SceneChannelNotExist as i32
    );
}

/// The player's own position on a scene change: the teleport point they asked
/// for, else the scene's spawn point, never a spot saved there earlier.
#[tokio::test]
async fn a_scene_change_starts_at_the_teleport_point_or_the_spawn() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut go = async |scene_id, pos| {
        c.send(&pb::ChangeSceneChannelReq {
            scene_id,
            pos,
            ..Default::default()
        })
        .await;
        let sd = c.recv(4).await[1]
            .msg::<pb::SceneDataNotice>()
            .data
            .unwrap();
        let me = sd.players[0].team.as_ref().unwrap().char1.clone().unwrap();
        (me.pos.map(|p| (p.x, p.y, p.z)), me.rot.map(|r| r.y))
    };
    let spawn = |scene_id| {
        let ((x, y, z), (_, yaw, _)) = crate::common::game_data()
            .scene_spawn(scene_id, false)
            .unwrap();
        (Some((x, y, z)), Some(yaw))
    };
    assert_eq!(
        go(1, v(10, 20, 30)).await.0,
        Some((10, 20, 30)),
        "the teleport point"
    );
    assert_eq!(go(9999, None).await, spawn(9999), "the plaza's spawn point");
    assert_eq!(
        spawn(9999),
        (Some((2485, 0, 1001)), Some(4435)),
        "the plaza's start, measured in game"
    );
    assert_eq!(
        go(1, None).await,
        spawn(1),
        "the field's spawn point, not the spot saved in scene 1"
    );
}

/// The settings screen's "Auto-Join Popular Channel" (GenericGameAReq 8 / 9).
///
/// In the client's values its toggle is on for 0, and a flip sends `isOn ^ 1`. The setting is
/// off (1) until changed. While it is off, a teleport goes to the player's own channel, the
/// plaza's too. The channel window's Hot Channel button (no channel, the scene the player is in,
/// where they stand) goes to the hot channel either way (game::hot; tests/integration/hot.rs).
/// While it is on, a teleport goes there too, the plaza's included.
#[tokio::test]
async fn the_channel_setting_decides_where_a_teleport_goes() {
    let (srv, players) = server(&["a"]).await;
    let me = players[0].0.player_id;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let generic = async |c: &mut crate::common::Client, id, params: Vec<i64>| {
        c.send(&pb::GenericGameAReq {
            generic_msg_id: id,
            params: (params.into_iter())
                .map(|v| pb::CommonParam {
                    int_value: v,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
        .await;
        let r = c.recv_one().await.msg::<pb::GenericGameARsp>();
        (r.status, r.params.first().map(|p| p.int_value))
    };
    let ok = Status::Ok as i32;
    assert_eq!(generic(&mut c, 8, vec![]).await, (ok, Some(1)), "off");
    assert_eq!(generic(&mut c, 9, vec![2]).await.0, Status::BadReq as i32);
    let go = async |c: &mut crate::common::Client, scene_id, pos| {
        c.send(&pb::ChangeSceneChannelReq {
            scene_id,
            pos,
            ..Default::default()
        })
        .await;
        c.recv(4).await[0]
            .msg::<pb::ChangeSceneChannelRsp>()
            .channel_id
    };
    let here = v(100, 0, 100);
    assert_eq!(
        go(&mut c, 2, None).await,
        me,
        "off: the player's own channel"
    );
    assert_eq!(
        go(&mut c, 2, None).await,
        me,
        "the same scene without a position: not the Hot Channel button"
    );
    assert_eq!(
        go(&mut c, 2, here).await,
        1,
        "Hot Channel: a public channel"
    );
    assert_eq!(go(&mut c, 9999, None).await, me, "the plaza: their own");
    assert_eq!(go(&mut c, 9999, here).await, 1, "Hot Channel in the plaza");
    assert_eq!(go(&mut c, 9999, None).await, me, "home from a public plaza");
    assert_eq!(
        generic(&mut c, 9, vec![0]).await,
        (ok, Some(0)),
        "turned on"
    );
    assert_eq!(generic(&mut c, 8, vec![]).await, (ok, Some(0)), "kept");
    assert_eq!(go(&mut c, 3, None).await, 1, "on: a public channel");
    assert_eq!(
        go(&mut c, 9999, None).await,
        1,
        "on: the plaza's hot channel"
    );
}

/// Channel switching opens with the story First Steps (SCENE_PUBLIC_CHANNEL_NOT_UNLOCK): before
/// it a chosen channel and the Hot Channel button are refused; teleports and the player's own
/// channel are not switches.
#[tokio::test]
async fn channel_switching_waits_for_the_first_field_story() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let q = &crate::common::game_data().quests;
        let story = q.stories[&bugfield::game::scene::SWITCHING_STORY].quest;
        let last = *q.groups[&q.quest(story).unwrap().group].last().unwrap();
        let open = pb::Quest {
            quest_id: last,
            status: pb::QuestStatus::InProgress as i32,
            ..Default::default()
        };
        db.put_record(
            p[0].player_id,
            System::Quests,
            0,
            last.into(),
            &open.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    auto_join(&mut c, true).await;
    let mut go = async |scene_id, channel_label, pos| {
        c.send(&pb::ChangeSceneChannelReq {
            scene_id,
            channel_label,
            pos,
            ..Default::default()
        })
        .await;
        let rsp = c.recv_one().await.msg::<pb::ChangeSceneChannelRsp>();
        if rsp.status == Status::Ok as i32 {
            c.recv(3).await;
        }
        (rsp.status, rsp.channel_id)
    };
    let (ok, locked) = (
        Status::Ok as i32,
        Status::ScenePublicChannelNotUnlock as i32,
    );
    assert_eq!(go(2, 0, None).await, (ok, 1), "a teleport: matchmade");
    let here = v(100, 0, 100);
    assert_eq!(go(2, 0, here).await.0, locked, "the Hot Channel button");
    assert_eq!(go(2, 40, None).await.0, locked, "a channel by number");
    let own = (ok, p.player_id);
    assert_eq!(go(2, p.label, None).await, own, "their own channel");
}

#[tokio::test]
async fn visiting_another_players_plaza_while_they_are_offline() {
    let (srv, players) = server(&["a", "b"]).await;
    let (b, _) = &players[1];
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: b.label,
        ..Default::default()
    })
    .await;
    let got = c.recv(4).await;
    let rsp = got[0].msg::<pb::ChangeSceneChannelRsp>();
    assert_eq!(
        (rsp.status, rsp.scene_id, rsp.channel_id),
        (Status::Ok as i32, 9999, b.player_id)
    );
    assert_eq!(
        got[1]
            .msg::<pb::SceneDataNotice>()
            .data
            .unwrap()
            .channel_label,
        b.label
    );
}

/// Teleporting to a player (target_player_label, the friend list's teleport): into the channel
/// they are in, on a field or an event map; refused while they are offline or in a dungeon; into
/// a locked plaza only as a visit would get in.
#[tokio::test]
async fn teleporting_to_a_player_goes_where_they_are() {
    let (srv, players) = server(&["a", "b"]).await;
    let (b, b_token) = &players[1];
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (ok, cant) = (
        Status::Ok as i32,
        Status::CantJoinPlayerCurrentSceneChannel as i32,
    );
    assert_eq!(teleport(&mut a, b, "").await, (cant, 0, 0), "offline");

    let (mut cb, _) = login(srv.gate, b, b_token).await;
    let (field, _) = enter_field(&mut cb).await;
    assert_eq!(teleport(&mut a, b, "").await, (ok, 1, field), "a field");

    for event_map in [1001, 1002, 1003] {
        cb.send(&pb::ChangeSceneChannelReq {
            scene_id: event_map,
            ..Default::default()
        })
        .await;
        let r = reply_named(&mut cb, "ChangeSceneChannelRsp").await;
        let there = r.msg::<pb::ChangeSceneChannelRsp>();
        assert_eq!((there.status, there.scene_id), (ok, event_map));
        assert_eq!(
            teleport(&mut a, b, "").await,
            (ok, event_map, there.channel_id),
            "event map {event_map}"
        );
    }

    let dungeon = *crate::common::game_data()
        .dungeons
        .keys()
        .min()
        .expect("a dungeon");
    cb.send(&pb::DungeonEnterReq {
        dungeon_id: dungeon,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    let r = reply_named(&mut cb, "DungeonEnterRsp").await;
    assert_eq!(r.msg::<pb::DungeonEnterRsp>().status, ok);
    assert_eq!(teleport(&mut a, b, "").await.0, cant, "a dungeon");

    cb.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: b.label,
        ..Default::default()
    })
    .await;
    let r = reply_named(&mut cb, "ChangeSceneChannelRsp").await;
    assert_eq!(r.msg::<pb::ChangeSceneChannelRsp>().status, ok);
    assert_eq!(
        teleport(&mut a, b, "").await,
        (ok, 9999, b.player_id),
        "their plaza"
    );

    // b locks their plaza: a teleport meets the lock as a visit does.
    enter_field(&mut a).await;
    for (password, want, what) in [
        ("", Status::SceneChannelPrivate, "closed"),
        ("1234", Status::SceneChannelNeedPassword, "a password"),
    ] {
        cb.send(&pb::SwitchGardenStatusReq {
            is_open: false,
            password: password.into(),
        })
        .await;
        let r = reply_named(&mut cb, "SwitchGardenStatusRsp").await;
        assert_eq!(r.msg::<pb::SwitchGardenStatusRsp>().status, ok);
        assert_eq!(teleport(&mut a, b, "").await.0, want as i32, "{what}");
    }
    assert_eq!(
        teleport(&mut a, b, "1234").await,
        (ok, 9999, b.player_id),
        "the right password"
    );
}

/// Teleport to `to` (with a plaza password): the reply's status, scene and channel.
async fn teleport(c: &mut Client, to: &PlayerRow, password: &str) -> (i32, u32, u32) {
    c.send(&pb::ChangeSceneChannelReq {
        target_player_label: to.label,
        password: password.into(),
        ..Default::default()
    })
    .await;
    let r = reply_named(c, "ChangeSceneChannelRsp")
        .await
        .msg::<pb::ChangeSceneChannelRsp>();
    (r.status, r.scene_id, r.channel_id)
}

/// A plaza's garden is its owner's: a player's furniture and name show in their own plaza and to
/// its visitors, never in a public plaza channel (an empty garden there).
#[tokio::test]
async fn a_plaza_shows_only_its_owners_garden() {
    use bugfield::store::SceneRow;
    use prost::Message;
    let furniture = |id: i64| pb::FurnitureDetailsInfo {
        furniture_id: id,
        furniture_item_id: 5_040_014,
        ..Default::default()
    };
    let garden = pb::SceneGardenData {
        garden_furniture_info_map: [(1, furniture(1)), (2, furniture(2))].into(),
        likes_num: 7,
        ..Default::default()
    };
    let (srv, players) = crate::common::server_with(&["a", "b"], |db, p| {
        let data = pb::SceneData {
            scene_id: 9999,
            scene_garden_data: Some(garden.clone()),
            ..Default::default()
        };
        let row = SceneRow {
            scene_id: 9999,
            process: 0,
            pos: None,
            rot: None,
            data: data.encode_to_vec(),
            source: "capture".into(),
        };
        db.put_scene(p[0].player_id, &row).unwrap();
    })
    .await;
    let (a, a_token) = &players[0];
    let furn = |n: &pb::SceneDataNotice| {
        n.data
            .as_ref()
            .and_then(|d| d.scene_garden_data.as_ref())
            .map_or(0, |g| g.garden_furniture_info_map.len())
    };
    let named = |n: &pb::SceneDataNotice| {
        n.data
            .as_ref()
            .and_then(|d| d.scene_garden_data.as_ref())
            .map(|g| g.garden_name.clone())
            .unwrap_or_default()
    };
    let (mut c, _) = login(srv.gate, a, a_token).await;
    for (req, want, name, what) in [
        (
            pb::ChangeSceneChannelReq {
                scene_id: 9999,
                channel_label: 8,
                ..Default::default()
            },
            0,
            "",
            "a public plaza channel",
        ),
        (
            pb::ChangeSceneChannelReq {
                scene_id: 9999,
                channel_label: a.label,
                ..Default::default()
            },
            2,
            "a",
            "the player's own plaza",
        ),
    ] {
        c.send(&req).await;
        let got = c.recv(4).await;
        assert_eq!(
            got[0].msg::<pb::ChangeSceneChannelRsp>().status,
            Status::Ok as i32,
            "{what}"
        );
        let notice = got[1].msg::<pb::SceneDataNotice>();
        assert_eq!(
            (furn(&notice), named(&notice).as_str()),
            (want, name),
            "{what}"
        );
    }
    // A visitor sees the owner's furniture, not their own (they have none).
    let (b, b_token) = &players[1];
    let (mut v, _) = login(srv.gate, b, b_token).await;
    v.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: a.label,
        ..Default::default()
    })
    .await;
    let got = v.recv(4).await;
    let notice = got[1].msg::<pb::SceneDataNotice>();
    assert_eq!(
        (furn(&notice), named(&notice).as_str()),
        (2, "a"),
        "the owner's garden, named after them"
    );
}

const GARDEN_SCENIC: [u32; 4] = [10_001, 10_002, 10_003, 10_004];

/// A scene's SceneDataNotice after asking for it.
async fn scene_data(c: &mut Client, scene_id: u32) -> pb::SceneData {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id,
        ..Default::default()
    })
    .await;
    crate::common::next_named(c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap()
}

fn count(ids: &[u32], id: u32) -> usize {
    ids.iter().filter(|&&f| f == id).count()
}

/// A new player's Garden lists all four scenic spots' flags (10001-10004), none opened and no
/// quest asking; the login's FlagUnlockAddNotices (quest flags only) don't name them.
#[tokio::test]
async fn a_field_lists_every_scenic_spot_without_a_quest() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, notices) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut announced: Vec<u32> = notices
        .iter()
        .filter(|f| f.name == "FlagUnlockAddNotice")
        .flat_map(|f| f.msg::<pb::FlagUnlockAddNotice>().flag_ids)
        .collect();
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        if f.name == "FlagUnlockAddNotice" {
            announced.extend(f.msg::<pb::FlagUnlockAddNotice>().flag_ids);
        }
    }
    assert!(
        GARDEN_SCENIC.iter().all(|f| !announced.contains(f)),
        "{announced:?}"
    );
    auto_join(&mut c, true).await;
    let garden = scene_data(&mut c, 1).await;
    for f in GARDEN_SCENIC {
        assert_eq!(count(&garden.flag_ids, f), 1, "{f}: {:?}", garden.flag_ids);
    }
    // Another field's spots stay its own: Behaim Regular lists its eight, not the Garden's.
    let behaim = scene_data(&mut c, 2).await;
    let want: Vec<u32> = (20_001..=20_008).collect();
    assert!(
        want.iter().all(|f| count(&behaim.flag_ids, *f) == 1),
        "{:?}",
        behaim.flag_ids
    );
    assert!(GARDEN_SCENIC.iter().all(|f| !behaim.flag_ids.contains(f)));
}

/// An opened spot (Start alone, as the client opens one) stays listed when the field is entered
/// again, with the others; the plaza lists none of them.
#[tokio::test]
async fn an_opened_scenic_spot_stays_listed_and_the_plaza_lists_none() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    auto_join(&mut c, true).await;
    scene_data(&mut c, 1).await;
    c.send(&pb::FlagBattleStateUpdateReq {
        battle_id: 1002,
        battle_state: pb::BattleState::Start as i32,
        mission_type: pb::EMissionType::ScenicSpot as i32,
    })
    .await;
    let r = reply_named(&mut c, "FlagBattleStateUpdateRsp")
        .await
        .msg::<pb::FlagBattleStateUpdateRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    let plaza = scene_data(&mut c, 9999).await;
    assert!(
        GARDEN_SCENIC.iter().all(|f| !plaza.flag_ids.contains(f)),
        "{:?}",
        plaza.flag_ids
    );
    let garden = scene_data(&mut c, 1).await;
    for f in GARDEN_SCENIC {
        assert_eq!(count(&garden.flag_ids, f), 1, "{f}: {:?}", garden.flag_ids);
    }
    let opened = garden
        .flags
        .iter()
        .find(|m| m.battle_id == 1002)
        .expect("saved");
    assert_eq!(opened.state, pb::BattleState::Finish as i32);
}

/// A number above the public channels (MaxPublicChannelId, 10000) is a player's UID, whatever its
/// size, also one below the UIDs Bugfield hands out (3000001 and on). Its channel can be joined
/// by number in a field and its plaza visited; a number above the public channels that is no
/// player's is no channel.
#[tokio::test]
async fn a_number_above_the_public_channels_is_a_players_uid() {
    const UID: u32 = 1_234_567;
    let (srv, players) = server_with(&["a"], |db, ps| {
        let uid = db.create_account("low").unwrap();
        db.insert_player(&PlayerRow {
            account_uid: uid,
            player_id: ps[0].player_id + 1,
            label: UID,
            name: "low".into(),
            ..ps[0].clone()
        })
        .unwrap();
    })
    .await;
    let owner = players[0].0.player_id + 1;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut go = async |scene_id, channel_label| {
        c.send(&pb::ChangeSceneChannelReq {
            scene_id,
            channel_label,
            ..Default::default()
        })
        .await;
        let r = reply_named(&mut c, "ChangeSceneChannelRsp")
            .await
            .msg::<pb::ChangeSceneChannelRsp>();
        (r.status, r.channel_id)
    };
    assert_eq!(go(1, UID).await, (Status::Ok as i32, owner), "a field");
    assert_eq!(
        go(9999, UID).await,
        (Status::Ok as i32, owner),
        "their plaza"
    );
    assert_eq!(
        go(1, 10_000).await,
        (Status::Ok as i32, 10_000),
        "the last public channel"
    );
    for label in [10_001, 1_234_568, 2_999_999] {
        assert_eq!(
            go(1, label).await.0,
            Status::SceneChannelNotExist as i32,
            "{label}"
        );
    }
}
