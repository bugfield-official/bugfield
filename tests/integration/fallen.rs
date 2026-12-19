//! Characters that die and are revived (game::fallen), with the client's requests: the reply, then
//! the same news to the player and the others; newcomers see who is dead; what ends it.

use bugfield::proto::{Status, pb};

use crate::common::{
    CHAR, Client, SECOND, auto_join, login, next_named, reply_named, server, try_named,
};

const PLAZA: u32 = 9999;
const NOT_OWNED: u32 = 999_999;
const OK: i32 = Status::Ok as i32;

async fn dead(c: &mut Client, character_id: u32) -> i32 {
    c.send(&pb::CharacterDeadReq { character_id }).await;
    let rsp = reply_named(c, "CharacterDeadRsp").await;
    rsp.msg::<pb::CharacterDeadRsp>().status
}

async fn revive(c: &mut Client, character_id: u32) -> i32 {
    c.send(&pb::CharacterReviveReq { character_id }).await;
    let rsp = reply_named(c, "CharacterReviveRsp").await;
    rsp.msg::<pb::CharacterReviveRsp>().status
}

/// Enter a scene (the field's public channel): the players shown there.
async fn enter(c: &mut Client, scene_id: u32) -> Vec<pb::ScenePlayer> {
    auto_join(c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id,
        ..Default::default()
    })
    .await;
    let told = next_named(c, "SceneDataNotice").await;
    told.msg::<pb::SceneDataNotice>().data.unwrap().players
}

/// The next change of this kind a player is told of: the changed part of the card.
async fn change(c: &mut Client, kind: pb::SceneActionType) -> pb::ScenePlayer {
    loop {
        let notice = next_named(c, "ServerSceneSyncDataNotice").await;
        let data = notice.msg::<pb::ServerSceneSyncDataNotice>().data;
        let found = (data.into_iter())
            .flat_map(|d| d.server_data)
            .find(|s| s.action_type == kind as i32);
        if let Some(change) = found {
            return change.player.unwrap();
        }
    }
}

async fn news(c: &mut Client) -> pb::ScenePlayer {
    change(c, pb::SceneActionType::UpdateCharacterDead).await
}

/// No news of a death or revival until nothing more comes for a while.
async fn no_news(c: &mut Client) -> bool {
    while let Some(f) = try_named(c, "ServerSceneSyncDataNotice", 200).await {
        let data = f.msg::<pb::ServerSceneSyncDataNotice>().data;
        if (data.iter().flat_map(|d| &d.server_data))
            .any(|s| s.action_type == pb::SceneActionType::UpdateCharacterDead as i32)
        {
            return false;
        }
    }
    true
}

/// The news as it goes out: the leader's slot with nothing but who and whether dead.
fn leader(is_dead: bool) -> pb::ScenePlayer {
    pb::ScenePlayer {
        team: Some(pb::SceneTeam {
            char1: Some(pb::SceneCharacter {
                char_id: CHAR,
                is_dead,
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// (character, dead) of a team, slot by slot.
fn team(p: &pb::ScenePlayer) -> Vec<(u32, bool)> {
    let t = p.team.as_ref().unwrap();
    ([&t.char1, &t.char2, &t.char3].into_iter().flatten())
        .map(|c| (c.char_id, c.is_dead))
        .collect()
}

#[tokio::test]
async fn everyone_sees_a_character_die_and_come_back() {
    let (srv, players) = server(&["fighter", "watcher", "late"]).await;
    let (mut fighter, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut watcher, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let (mut late, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    let id = players[0].0.player_id;
    enter(&mut fighter, 1).await;
    enter(&mut watcher, 1).await;

    for is_dead in [true, false] {
        let status = match is_dead {
            true => dead(&mut fighter, CHAR).await,
            false => revive(&mut fighter, CHAR).await,
        };
        assert_eq!(status, OK);
        // After the reply.
        assert_eq!(news(&mut fighter).await, leader(is_dead));
        assert_eq!(news(&mut watcher).await, leader(is_dead));
        let shown = enter(&mut late, 1).await;
        let card = shown.iter().find(|p| p.player_id == id).unwrap();
        assert_eq!(team(card), [(CHAR, is_dead)], "for a newcomer");
        enter(&mut late, PLAZA).await;
    }
}

#[tokio::test]
async fn a_character_the_player_lacks_is_refused() {
    let (srv, players) = server(&["fighter", "watcher"]).await;
    let (mut fighter, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut watcher, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter(&mut watcher, 1).await;
    enter(&mut fighter, 1).await;
    change(&mut watcher, pb::SceneActionType::Enter).await;
    for id in [0, NOT_OWNED] {
        assert_eq!(dead(&mut fighter, id).await, Status::BadReq as i32);
        assert_eq!(revive(&mut fighter, id).await, Status::BadReq as i32);
    }
    assert!(no_news(&mut watcher).await);
}

#[tokio::test]
async fn the_same_again_is_ok_and_no_news() {
    let (srv, players) = server(&["fighter", "watcher"]).await;
    let (mut fighter, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut watcher, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter(&mut watcher, 1).await;
    enter(&mut fighter, 1).await;
    change(&mut watcher, pb::SceneActionType::Enter).await;

    assert_eq!(revive(&mut fighter, CHAR).await, OK, "alive");
    assert!(no_news(&mut watcher).await);
    assert_eq!(dead(&mut fighter, CHAR).await, OK);
    assert_eq!(news(&mut watcher).await, leader(true));
    assert_eq!(dead(&mut fighter, CHAR).await, OK, "dead already");
    assert!(no_news(&mut watcher).await);
}

/// The dead character moves to the second slot, then out of the team, where it is revived
/// without news; back in the team it is alive.
#[tokio::test]
async fn a_new_team_keeps_who_is_dead() {
    let (srv, players) = server(&["fighter", "watcher"]).await;
    let (mut fighter, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut watcher, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter(&mut fighter, 1).await;
    enter(&mut watcher, 1).await;
    assert_eq!(dead(&mut fighter, CHAR).await, OK);
    news(&mut watcher).await;

    for (char2, is_dead) in [(CHAR, true), (0, false), (CHAR, false)] {
        fighter
            .send(&pb::UpdateTeamReq {
                char1: SECOND,
                char2,
                char3: 0,
            })
            .await;
        let shown = change(&mut watcher, pb::SceneActionType::UpdateTeam).await;
        if char2 == 0 {
            assert_eq!(team(&shown), [(SECOND, false)]);
            assert_eq!(revive(&mut fighter, CHAR).await, OK);
            assert!(no_news(&mut watcher).await, "not in the team");
        } else {
            assert_eq!(team(&shown), [(SECOND, false), (CHAR, is_dead)]);
        }
    }
}

#[tokio::test]
async fn another_scene_or_login_ends_it() {
    let (srv, players) = server(&["fighter"]).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter(&mut c, 1).await;
    assert_eq!(dead(&mut c, CHAR).await, OK);
    assert_eq!(team(&enter(&mut c, PLAZA).await[0]), [(CHAR, false)]);

    assert_eq!(dead(&mut c, CHAR).await, OK);
    drop(c);
    let (mut c, _) = login(srv.gate, row, token).await;
    assert_eq!(revive(&mut c, CHAR).await, OK);
    assert_eq!(team(&enter(&mut c, 1).await[0]), [(CHAR, false)]);
}
