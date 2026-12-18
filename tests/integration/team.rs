use bugfield::proto::{Status, pb};

use crate::common::{
    BATTLE_WEAPON_INSTANCE, CHAR, GATHER_TOOL_INSTANCE, SECOND, gather_tool_weapon_id, login,
    server, update,
};

#[tokio::test]
async fn team_and_gathering_tool_are_saved_and_shown() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let team = |a, b| pb::UpdateTeamReq {
        char1: a,
        char2: b,
        char3: 0,
    };
    for (req, want) in [
        (team(0, 0), Status::BadReq),
        (team(SECOND, 999_999), Status::CharNotExist),
        (team(SECOND, SECOND), Status::BadReq),
        (team(SECOND, CHAR), Status::Ok),
    ] {
        c.send(&req).await;
        assert_eq!(
            c.recv_one().await.msg::<pb::UpdateTeamRsp>().status,
            want as i32
        );
    }
    // The accepted team is shown (to the player too): the whole new team.
    let (who, change) = update(&mut c).await;
    assert_eq!(
        (who, change.action_type),
        (p.player_id, pb::SceneActionType::UpdateTeam as i32)
    );
    let t = change.player.unwrap().team.unwrap();
    assert_eq!(
        (t.char1.unwrap().char_id, t.char2.unwrap().char_id),
        (SECOND, CHAR)
    );
    let tool = |char_id, weapon_id| pb::CharacterGatherWeaponUpdateReq {
        character_id: char_id,
        weapon_id,
    };
    for (req, want) in [
        (tool(999_999, GATHER_TOOL_INSTANCE), Status::CharNotExist),
        (
            tool(SECOND, BATTLE_WEAPON_INSTANCE),
            Status::GatherWeaponTypeDiffer,
        ),
        (tool(SECOND, GATHER_TOOL_INSTANCE), Status::Ok),
    ] {
        c.send(&req).await;
        assert_eq!(
            c.recv_one()
                .await
                .msg::<pb::CharacterGatherWeaponUpdateRsp>()
                .status,
            want as i32
        );
    }
    // SECOND leads the team: UPDATE_EQUIP in slot char1 with the tool's weapon id.
    let (_, change) = update(&mut c).await;
    assert_eq!(change.action_type, pb::SceneActionType::UpdateEquip as i32);
    let slot = change.player.unwrap().team.unwrap().char1.unwrap();
    assert_eq!(
        (slot.char_id, slot.gather_weapon),
        (SECOND, gather_tool_weapon_id())
    );
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let sd = c.recv(4).await[1]
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let t = sd.players[0].team.clone().unwrap();
    assert_eq!(
        (
            t.char1.as_ref().unwrap().char_id,
            t.char2.as_ref().unwrap().char_id
        ),
        (SECOND, CHAR)
    );
    assert_eq!(
        t.char1.unwrap().gather_weapon,
        gather_tool_weapon_id(),
        "the weapon id, not the instance id"
    );
    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = c.recv_one().await.msg::<pb::PlayerMainDataRsp>();
    assert_eq!(
        main.team.unwrap(),
        pb::Team {
            char1: SECOND,
            char2: CHAR,
            char3: 0
        }
    );
}
