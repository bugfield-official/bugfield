use bugfield::proto::{Status, pb};

use crate::common::{
    CHAR, Client, OUTFIT, SECOND, login, next_named, open_dungeon, reply_named, server,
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
async fn a_dungeon_uses_the_chosen_team_and_returns_to_the_entry_spot() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let trio = open_dungeon(|d| d.max_chars == 3).id;
    let solo = open_dungeon(|d| d.max_chars == 1).id;
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        pos: v(10, 20, 30),
        ..Default::default()
    })
    .await;
    c.recv(4).await;
    let enter = |d, a, b| pb::DungeonEnterReq {
        dungeon_id: d,
        char1: a,
        char2: b,
        ..Default::default()
    };
    for (req, want) in [
        (enter(12_345_678, CHAR, 0), Status::CfgNotFound),
        (enter(trio, CHAR, 999_999), Status::CharNotExist),
        (enter(solo, CHAR, SECOND), Status::DungeonTeamFull),
        (enter(trio, CHAR, CHAR), Status::DungeonTeamError), // The same one twice
        (enter(trio, 0, CHAR), Status::DungeonTeamError),    // No leader
    ] {
        c.send(&req).await;
        assert_eq!(
            c.recv_one().await.msg::<pb::DungeonEnterRsp>().status,
            want as i32
        );
    }
    c.send(&pb::DungeonEnterReq {
        dungeon_id: trio,
        char1: SECOND,
        char2: CHAR,
        pos: v(500, 60, 700),
        rot: v(0, 9000, 0),
        ..Default::default()
    })
    .await;
    let rsp = c.recv_one().await.msg::<pb::DungeonEnterRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    let team = rsp.team.unwrap();
    assert_eq!(
        (
            team.char1.as_ref().unwrap().char_id,
            team.char2.as_ref().unwrap().char_id,
            team.char3.is_none()
        ),
        (SECOND, CHAR, true)
    );
    assert_eq!(team.char2.unwrap().outfit_preset.unwrap().clothes, OUTFIT);
    let d = rsp.dungeon_data.unwrap();
    assert_eq!(
        (d.dungeon_id, d.enter_times, d.char1, d.char2),
        (trio, 1, SECOND, CHAR)
    );

    // Position updates in the dungeon are dungeon coordinates: never kept as the field position.
    let rec = pb::CharacterRecorderData {
        char_id: SECOND,
        pos: v(-9, 0, -9),
        ..Default::default()
    };
    c.send(&pb::PlayerSceneRecordReq {
        data: Some(pb::PlayerRecorderData {
            char_recorder_data_lst: vec![rec],
            ..Default::default()
        }),
    })
    .await;
    c.send(&pb::DungeonExitReq::default()).await;
    let got = c.recv(5).await;
    assert_eq!(got[0].msg::<pb::DungeonExitRsp>().scene_id, 1);
    assert_eq!(got[1].name, "ChangeSceneChannelRsp");
    let sd = got[2].msg::<pb::SceneDataNotice>().data.unwrap();
    let me = sd.players[0]
        .team
        .as_ref()
        .unwrap()
        .char1
        .as_ref()
        .unwrap()
        .pos
        .unwrap();
    assert_eq!(
        (me.x, me.z),
        (500, 700),
        "back where the dungeon was entered"
    );

    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = c.recv_one().await.msg::<pb::PlayerMainDataRsp>();
    assert_eq!(
        main.team.unwrap().char1,
        CHAR,
        "a dungeon team does not change the field team"
    );
    let row = srv
        .store
        .call(move |db| db.scene_row(main.player_id, 1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.pos, Some((500, 60, 700)));
}

#[tokio::test]
async fn a_dungeon_run_is_timed_and_its_finish_counted() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    // The first abyss stage: open to everyone, with star timers and no reward.
    let d = 99_030_001;
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::DungeonFinishReq::default()).await;
    assert_eq!(
        next_named(&mut c, "DungeonFinishRsp")
            .await
            .msg::<pb::DungeonFinishRsp>()
            .status,
        Status::CfgNotFound as i32,
        "not in a dungeon"
    );
    c.send(&pb::DungeonEnterReq {
        dungeon_id: d,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    assert_eq!(
        next_named(&mut c, "DungeonEnterRsp")
            .await
            .msg::<pb::DungeonEnterRsp>()
            .status,
        Status::Ok as i32
    );
    use pb::dungeon_operate_req::DungeonOperateType as Op;
    c.send(&pb::DungeonOperateReq {
        operate_type: Op::Start as i32,
        ..Default::default()
    })
    .await;
    let start = next_named(&mut c, "DungeonOperateRsp")
        .await
        .msg::<pb::DungeonOperateRsp>();
    assert_eq!(
        (start.status, start.consume_time, start.star),
        (Status::Ok as i32, 0, 0)
    );
    c.send(&pb::MonsterDeadReq {
        monster_id: 1009,
        monster_index: 0,
    })
    .await;
    assert_eq!(
        next_named(&mut c, "MonsterDeadRsp")
            .await
            .msg::<pb::MonsterDeadRsp>()
            .status,
        Status::Ok as i32
    );
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    c.send(&pb::DungeonOperateReq {
        operate_type: Op::End as i32,
        ..Default::default()
    })
    .await;
    let end = next_named(&mut c, "DungeonOperateRsp")
        .await
        .msg::<pb::DungeonOperateRsp>();
    assert!(
        end.consume_time >= 30 && end.consume_time < 5000,
        "{}",
        end.consume_time
    );
    assert_eq!(end.star, 3, "well within every timer");
    c.send(&pb::DungeonFinishReq::default()).await;
    let fin = next_named(&mut c, "DungeonFinishRsp")
        .await
        .msg::<pb::DungeonFinishRsp>();
    let data = fin.dungeon_data.unwrap();
    assert_eq!(fin.status, Status::Ok as i32);
    assert_eq!(
        (
            data.finish_times,
            data.last_finish_time,
            data.monsters.clone()
        ),
        (1, end.consume_time as i64, vec![0])
    );
    assert!(fin.rewards.is_empty());
}

/// Entering a level places the team at the level file's spawn point, in the levels' formation:
/// Bridges Under Verdant Shade (Aberrant Field 11101, level 10001), its leader facing 45.2°.
#[tokio::test]
async fn a_team_enters_at_the_levels_spawn_point() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::DungeonEnterReq {
        dungeon_id: 11101,
        char1: CHAR,
        char2: SECOND,
        ..Default::default()
    })
    .await;
    let enter = crate::common::next_named(&mut c, "DungeonEnterRsp")
        .await
        .msg::<pb::DungeonEnterRsp>();
    assert_eq!(enter.status, Status::Ok as i32);
    let team = enter.team.unwrap();
    let (lead, support) = (team.char1.unwrap(), team.char2.unwrap());
    assert_eq!((lead.char_id, support.char_id), (CHAR, SECOND));
    assert_eq!(lead.pos, v(-5047, 503, 3721), "the level's 出生点");
    assert_eq!(
        support.pos,
        v(-5312, 503, 3704),
        "slot 2: behind, to the left"
    );
    for c in [&lead, &support] {
        assert_eq!(c.rot, v(0, 4520, 0), "{} faces the leader's way", c.char_id);
    }
    assert_eq!(team.char3, None, "a two-character team");
}

async fn again(c: &mut Client, team: [u32; 3]) -> pb::DungeonRepeatEnterRsp {
    let [char1, char2, char3] = team;
    c.send(&pb::DungeonRepeatEnterReq {
        char1,
        char2,
        char3,
    })
    .await;
    reply_named(c, "DungeonRepeatEnterRsp").await.msg()
}

/// "Challenge Again" from within a dungeon: the same dungeon from its start with the team now
/// chosen, one more entry; leaving it leads back to the field spot of the first entry.
#[tokio::test]
async fn a_dungeon_is_challenged_again_from_within() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let trio = open_dungeon(|d| d.max_chars == 3).id;
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        pos: v(10, 20, 30),
        ..Default::default()
    })
    .await;
    c.recv(4).await;
    let outside = Status::PlayerNotInDungeon as i32;
    assert_eq!(again(&mut c, [CHAR, 0, 0]).await.status, outside);
    c.send(&pb::DungeonEnterReq {
        dungeon_id: trio,
        char1: CHAR,
        pos: v(500, 60, 700),
        rot: v(0, 9000, 0),
        ..Default::default()
    })
    .await;
    let first: pb::DungeonEnterRsp = reply_named(&mut c, "DungeonEnterRsp").await.msg();
    assert_eq!(first.status, Status::Ok as i32);
    let first = first.dungeon_data.unwrap();
    // Refused: the run goes on, no entry counted.
    for (team, want) in [
        ([0, CHAR, 0], Status::DungeonTeamError),
        ([CHAR, SECOND, CHAR], Status::DungeonTeamError),
        ([CHAR, 999_999, 0], Status::CharNotExist),
    ] {
        assert_eq!(again(&mut c, team).await.status, want as i32, "{team:?}");
    }
    for entries in 2..=3 {
        let r = again(&mut c, [SECOND, CHAR, 0]).await;
        assert_eq!(r.status, Status::Ok as i32);
        let team = r.team.unwrap();
        assert_eq!(team.char1.unwrap().char_id, SECOND);
        assert_eq!(team.char2.unwrap().char_id, CHAR);
        assert!(team.char3.is_none());
        let d = r.dungeon_data.unwrap();
        assert_eq!((d.dungeon_id, d.enter_times), (trio, entries));
        assert_eq!((d.char1, d.char2, d.char3), (SECOND, CHAR, 0));
        assert_eq!((d.pos, d.rot), (first.pos, first.rot), "the field spot");
    }
    c.send(&pb::DungeonExitReq::default()).await;
    let left: pb::DungeonExitRsp = reply_named(&mut c, "DungeonExitRsp").await.msg();
    assert_eq!(left.scene_id, 1);
    let scene: pb::SceneDataNotice = next_named(&mut c, "SceneDataNotice").await.msg();
    let me = scene
        .data
        .unwrap()
        .players
        .remove(0)
        .team
        .unwrap()
        .char1
        .unwrap();
    let at = me.pos.unwrap();
    assert_eq!((at.x, at.z), (500, 700), "back where it was entered first");
    assert_eq!(again(&mut c, [CHAR, 0, 0]).await.status, outside, "left");
}

/// A dungeon for one takes no second character when challenged again either.
#[tokio::test]
async fn a_dungeon_for_one_is_challenged_again_by_one() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let solo = open_dungeon(|d| d.max_chars == 1).id;
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::DungeonEnterReq {
        dungeon_id: solo,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    reply_named(&mut c, "DungeonEnterRsp").await;
    let full = again(&mut c, [CHAR, SECOND, 0]).await;
    assert_eq!(full.status, Status::DungeonTeamFull as i32);
    let r = again(&mut c, [SECOND, 0, 0]).await;
    assert_eq!(r.status, Status::Ok as i32);
}
