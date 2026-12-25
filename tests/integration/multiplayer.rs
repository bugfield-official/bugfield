//! Several clients in one scene: they meet, see each other move and change, and part.

use bugfield::proto::{Message, Status, pb};

use crate::common::{
    CHAR, Client, SECOND, auto_join, enter_field, login, moving, next_named, server, update,
};

const ENTER: i32 = pb::SceneActionType::Enter as i32;
const LEAVE: i32 = pb::SceneActionType::Leave as i32;

/// The next movement notice, skipping other notices.
async fn movement(c: &mut Client) -> pb::PlayerSceneSyncDataNotice {
    loop {
        let f = c.recv_one().await;
        if f.name == "PlayerSceneSyncDataNotice" {
            return f.msg();
        }
    }
}

#[tokio::test]
async fn two_players_meet_move_change_and_part() {
    let (srv, players) = server(&["a", "b"]).await;
    let ((pa, ta), (pb_, tb)) = (&players[0], &players[1]);
    let (mut a, _) = login(srv.gate, pa, ta).await;
    let (mut b, _) = login(srv.gate, pb_, tb).await;

    // Both enter the field: the same public channel; b is told a is there, a sees b arrive.
    let (ch_a, seen_a) = enter_field(&mut a).await;
    assert_eq!((ch_a, seen_a), (1, vec![pa.player_id]));
    let (ch_b, seen_b) = enter_field(&mut b).await;
    assert_eq!((ch_b, seen_b), (1, vec![pb_.player_id, pa.player_id]));
    let (who, enter) = update(&mut a).await;
    assert_eq!((who, enter.action_type), (pb_.player_id, ENTER));
    assert_eq!(enter.player.unwrap().player_name, "b");

    // Player a moves: b gets a's record unchanged, and a gets it back too.
    let rec = moving(2382);
    a.send(&pb::PlayerSceneRecordReq {
        data: Some(rec.clone()),
    })
    .await;
    for c in [&mut b, &mut a] {
        let n = movement(c).await;
        let mine: Vec<_> = n
            .data
            .iter()
            .filter(|d| d.player_id == pa.player_id)
            .collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].data, vec![rec.clone()]);
        assert_eq!(mine[0].data[0].encode_to_vec(), rec.encode_to_vec());
    }

    // Player a changes team: b sees the new team.
    a.send(&pb::UpdateTeamReq {
        char1: SECOND,
        char2: CHAR,
        char3: 0,
    })
    .await;
    assert_eq!(
        a.recv_one().await.msg::<pb::UpdateTeamRsp>().status,
        Status::Ok as i32
    );
    let (who, change) = update(&mut b).await;
    assert_eq!(
        (who, change.action_type),
        (pa.player_id, pb::SceneActionType::UpdateTeam as i32)
    );
    let team = change.player.unwrap().team.unwrap();
    assert_eq!(team.char1.unwrap().char_id, SECOND);
    let dungeon = *crate::common::game_data()
        .dungeons
        .keys()
        .min()
        .expect("a dungeon");
    let max = crate::common::game_data().dungeons[&dungeon].max_chars;
    a.send(&pb::DungeonEnterReq {
        dungeon_id: dungeon,
        char1: SECOND,
        char2: if max > 1 { CHAR } else { 0 },
        ..Default::default()
    })
    .await;

    // Player a goes into a dungeon: b sees a leave. When a comes back, b sees a enter at the entry
    // spot.
    let (who, gone) = update(&mut b).await;
    assert_eq!((who, gone.action_type), (pa.player_id, LEAVE));
    a.send(&pb::DungeonExitReq::default()).await;
    let (who, back) = update(&mut b).await;
    assert_eq!((who, back.action_type), (pa.player_id, ENTER));
    let lead = back.player.unwrap().team.unwrap().char1.unwrap();
    assert_eq!(lead.char_id, SECOND, "the card has a's new team");
    assert_eq!(lead.pos.unwrap().x, 2382, "where a last stood");

    // Player b disconnects: a sees b leave.
    drop(b);
    assert!(seen(&mut a, pb_.player_id, LEAVE).await.is_none());
}

#[tokio::test]
async fn visiting_a_plaza_meets_its_owner() {
    let (srv, players) = server(&["owner", "guest"]).await;
    let ((po, to), (pg, tg)) = (&players[0], &players[1]);
    let (mut owner, _) = login(srv.gate, po, to).await;
    let (mut guest, _) = login(srv.gate, pg, tg).await;
    guest
        .send(&pb::ChangeSceneChannelReq {
            scene_id: 9999,
            channel_label: po.label,
            ..Default::default()
        })
        .await;
    let got = guest.recv(4).await;
    let rsp = got[0].msg::<pb::ChangeSceneChannelRsp>();
    assert_eq!((rsp.scene_id, rsp.channel_id), (9999, po.player_id));
    let sd = got[1].msg::<pb::SceneDataNotice>().data.unwrap();
    assert_eq!(sd.channel_label, po.label);
    let ids: Vec<u32> = sd.players.iter().map(|p| p.player_id).collect();
    assert_eq!(ids, [pg.player_id, po.player_id]);
    let (who, enter) = update(&mut owner).await;
    assert_eq!((who, enter.action_type), (pg.player_id, ENTER));
}

#[tokio::test]
async fn an_unknown_channel_is_refused() {
    let (srv, players) = server(&["a"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // An unknown player channel number.
    a.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        channel_label: 3_999_999,
        ..Default::default()
    })
    .await;
    assert_eq!(
        a.recv_one().await.msg::<pb::ChangeSceneChannelRsp>().status,
        Status::SceneChannelNotExist as i32
    );
}

/// Wait for `action` about player `who`, skipping every other frame; its card, if any.
async fn seen(c: &mut Client, who: u32, action: i32) -> Option<pb::ScenePlayer> {
    loop {
        let f = c.recv_one().await;
        if f.name != "ServerSceneSyncDataNotice" {
            continue;
        }
        for d in f.msg::<pb::ServerSceneSyncDataNotice>().data {
            for s in d.server_data {
                if d.player_id == who && s.action_type == action {
                    return s.player;
                }
            }
        }
    }
}

/// Back within RESUME_SECS in a field: in the channel they left if it is their own (the
/// "Auto-Join Popular Channel" setting off puts fields there), a public one if it was another
/// player's.
#[tokio::test]
async fn a_field_left_in_a_players_channel_logs_in_to_the_own_or_a_public_one() {
    let (srv, players) = server(&["a", "b"]).await;
    let b = players[1].0.player_id;
    for (p, token) in &players {
        let pid = p.player_id;
        let left_in = if pid == b {
            players[0].0.player_id
        } else {
            pid
        };
        srv.store
            .call(move |db| {
                db.set_location(pid, 1, left_in)?;
                let now = bugfield::log::unix_now();
                db.put_counter(pid, bugfield::game::scene::LAST_LOGOUT, now)
            })
            .await
            .unwrap();
        let (mut c, _) = login(srv.gate, p, token).await;
        c.send(&pb::PlayerMainDataReq::default()).await;
        let main = c.recv_one().await.msg::<pb::PlayerMainDataRsp>();
        let want = if pid == b {
            (1, 1, 1)
        } else {
            (1, pid, p.label)
        };
        assert_eq!((main.scene_id, main.channel_id, main.channel_label), want);
    }
}

/// Emotes and interactions are shown to the player and to those watching.
#[tokio::test]
async fn emotes_and_interactions_are_shown_to_the_player_and_watchers() {
    let (srv, players) = server(&["a", "b"]).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let (ch_a, _) = enter_field(&mut a).await;
    let (ch_b, _) = enter_field(&mut b).await;
    assert_eq!(ch_a, ch_b, "same public channel");
    update(&mut a).await; // b's ENTER

    a.send(&pb::SendActionReq { action_id: 1010 }).await;
    let mine = next_named(&mut a, "SendActionNotice")
        .await
        .msg::<pb::SendActionNotice>();
    assert_eq!(
        (mine.action_id, mine.from_player_id),
        (1010, players[0].0.player_id)
    );
    assert_eq!(mine.from_player_name, players[0].0.name);
    let rsp = next_named(&mut a, "SendActionRsp")
        .await
        .msg::<pb::SendActionRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    let seen = next_named(&mut b, "SendActionNotice")
        .await
        .msg::<pb::SendActionNotice>();
    assert_eq!(seen.from_player_id, players[0].0.player_id);

    let status = pb::ScenePlayerActionStatus {
        id: 5002,
        value1: 2031,
        ..Default::default()
    };
    a.send(&pb::SceneInterActionPlayStatusReq {
        action_status: Some(status),
        push_type: pb::InterActionPushType::AddKeepingStatus as i32,
    })
    .await;
    let n = next_named(&mut a, "SceneInterActionPlayStatusNotice").await;
    let n = n.msg::<pb::SceneInterActionPlayStatusNotice>();
    assert_eq!(
        (n.player_id, n.action_status),
        (players[0].0.player_id, Some(status))
    );
    assert_eq!(
        next_named(&mut a, "SceneInterActionPlayStatusRsp")
            .await
            .msg::<pb::SceneInterActionPlayStatusRsp>()
            .status,
        Status::Ok as i32
    );
    let n = next_named(&mut b, "SceneInterActionPlayStatusNotice").await;
    assert_eq!(
        n.msg::<pb::SceneInterActionPlayStatusNotice>().player_id,
        players[0].0.player_id
    );
}

/// Into the public field: the statuses of the others shown there.
async fn arrive(c: &mut Client) -> Vec<(u32, pb::ScenePlayerActionStatus)> {
    auto_join(c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let scene: pb::SceneDataNotice = next_named(c, "SceneDataNotice").await.msg();
    (scene.data.unwrap().players.iter())
        .filter_map(|p| Some((p.player_id, p.status?)))
        .collect()
}

/// A status added to keep is shown to players arriving later until it is removed; one for the
/// moment is not kept.
#[tokio::test]
async fn a_kept_status_is_shown_to_players_arriving_later() {
    use pb::InterActionPushType::{AddKeepingStatus, Immediately, RemovingStatus};
    let (srv, players) = server(&["a", "b", "c", "d"]).await;
    let me = players[0].0.player_id;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(arrive(&mut a).await, []);
    let status = |id, value1| pb::ScenePlayerActionStatus {
        id,
        value1,
        ..Default::default()
    };
    let recruiting = status(5002, 2031);
    // The game names the end of recruiting by another value.
    let steps = [
        (Immediately, status(80002, 2029), vec![]),
        (AddKeepingStatus, recruiting, vec![(me, recruiting)]),
        (RemovingStatus, status(5002, 2032), vec![]),
    ];
    for ((push, status, seen), (row, token)) in steps.into_iter().zip(&players[1..]) {
        a.send(&pb::SceneInterActionPlayStatusReq {
            action_status: Some(status),
            push_type: push as i32,
        })
        .await;
        next_named(&mut a, "SceneInterActionPlayStatusRsp").await;
        let (mut late, _) = login(srv.gate, row, token).await;
        assert_eq!(arrive(&mut late).await, seen, "{push:?}");
    }
}
