//! The handbook's places (game::handbook): every dungeon entrance shown in its field, found by
//! walking into it (ManualFlagUnlockReq), its reward paid once (ManualFlagRewardReq), and the
//! list (ManualListReq) with each Aberrant Field's objectives counted.

use bugfield::proto::pb::RewardStatus;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use crate::common::{
    Client, held_in, login, next_named, reply_named, server, server_with, try_named,
};

/// Sequence Fields' entrance in field 1 (resource stages, no objectives).
const SEQUENCE: u32 = 15101;
/// Bridges Under Verdant Shade's entrance in field 1 (Aberrant Field 11101).
const ABERRANT: u32 = 15006;
const FIELD_11101: u32 = 11101;
/// An entrance in event map 1002.
const ELSEWHERE: u32 = 525001;
/// A field 1 flag of abyss stages: no handbook place.
const ABYSS_FLAG: u32 = 15201;
const GOLD: u32 = 101;
/// Discovery's reward (pool 201).
const FOUND_GOLD: i64 = 1000;

/// Moves to a scene and returns its SceneData.
async fn go(c: &mut Client, scene_id: u32) -> pb::SceneData {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id,
        ..Default::default()
    })
    .await;
    let rsp = reply_named(c, "ChangeSceneChannelRsp")
        .await
        .msg::<pb::ChangeSceneChannelRsp>();
    assert_eq!(rsp.status, Status::Ok as i32, "into scene {scene_id}");
    next_named(c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap()
}

async fn unlock(c: &mut Client, flag_id: u32) -> pb::ManualFlagUnlockRsp {
    c.send(&pb::ManualFlagUnlockReq { flag_id }).await;
    reply_named(c, "ManualFlagUnlockRsp")
        .await
        .msg::<pb::ManualFlagUnlockRsp>()
}

async fn reward(c: &mut Client, flag_id: u32) -> pb::ManualFlagRewardRsp {
    c.send(&pb::ManualFlagRewardReq { flag_id }).await;
    reply_named(c, "ManualFlagRewardRsp")
        .await
        .msg::<pb::ManualFlagRewardRsp>()
}

async fn list(c: &mut Client) -> Vec<pb::ManualFlag> {
    c.send(&pb::ManualListReq {}).await;
    let mut flags = reply_named(c, "ManualListRsp")
        .await
        .msg::<pb::ManualListRsp>()
        .flags;
    flags.sort_by_key(|f| f.flag_id);
    flags
}

fn flag(flag_id: u32, status: RewardStatus, tasks: u32) -> pb::ManualFlag {
    pb::ManualFlag {
        flag_id,
        status: status as i32,
        dungeon_task_finish_num: Some(tasks),
    }
}

#[tokio::test]
async fn a_field_shows_its_entrances_to_a_player_who_found_none() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let field = go(&mut c, 1).await;
    for f in [SEQUENCE, ABERRANT, 15001, 15301, 25101] {
        assert!(field.flag_ids.contains(&f), "entrance {f} shown");
    }
    assert!(!field.flag_ids.contains(&ABYSS_FLAG), "no abyss flag");
    assert!(
        field.flag_ids.contains(&10001),
        "scenic spot flags still shown"
    );
    let plaza = go(&mut c, 9999).await;
    assert!(
        !plaza
            .flag_ids
            .iter()
            .any(|f| (9_600_101..=9_600_110).contains(f)),
        "no entrance in the plaza"
    );
    assert_eq!(list(&mut c).await, vec![], "none found yet");
}

#[tokio::test]
async fn walking_into_an_entrance_finds_it_once_and_pays_nothing_yet() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    go(&mut c, 1).await;
    let found = unlock(&mut c, SEQUENCE).await;
    assert_eq!(found.status, Status::Ok as i32);
    assert_eq!(found.flag, Some(flag(SEQUENCE, RewardStatus::NotReward, 0)));
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "finding pays nothing"
    );
    let again = unlock(&mut c, SEQUENCE).await;
    assert_eq!(again.status, Status::ManualAlreadyUnlock as i32);
    assert_eq!(again.flag, None);
    assert_eq!(
        list(&mut c).await,
        vec![flag(SEQUENCE, RewardStatus::NotReward, 0)]
    );
}

#[tokio::test]
async fn an_entrance_is_found_only_in_its_own_field() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // In the plaza (where a player logs in).
    assert_eq!(unlock(&mut c, SEQUENCE).await.status, Status::BadReq as i32);
    go(&mut c, 1).await;
    for (flag_id, why) in [
        (ELSEWHERE, "an event map's entrance, from field 1"),
        (ABYSS_FLAG, "an abyss flag"),
        (10001, "a scenic spot's flag"),
        (999_999, "no such flag"),
        (0, "no flag"),
    ] {
        let r = unlock(&mut c, flag_id).await;
        assert_eq!(r.status, Status::BadReq as i32, "{why}");
        assert_eq!(r.flag, None, "{why}");
    }
    assert_eq!(list(&mut c).await, vec![], "nothing found");
    assert_eq!(unlock(&mut c, SEQUENCE).await.status, Status::Ok as i32);
}

#[tokio::test]
async fn a_found_places_reward_is_paid_once_from_anywhere() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let gold = crate::common::held(&frames, GOLD);
    go(&mut c, 1).await;
    unlock(&mut c, SEQUENCE).await;
    go(&mut c, 9999).await;
    let paid = reward(&mut c, SEQUENCE).await;
    assert_eq!(paid.status, Status::Ok as i32);
    assert_eq!(paid.flag, Some(flag(SEQUENCE, RewardStatus::Reward, 0)));
    let shown = pb::PackNotice {
        items: paid.items.clone(),
        ..Default::default()
    };
    assert_eq!(
        held_in(&shown, GOLD),
        FOUND_GOLD,
        "the reply lists the gold"
    );
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(held_in(&pack, GOLD), gold + FOUND_GOLD);
    let again = reward(&mut c, SEQUENCE).await;
    assert_eq!(again.status, Status::ManualRewarded as i32);
    assert_eq!((again.flag, again.items), (None, vec![]));
    assert!(try_named(&mut c, "PackNotice", 300).await.is_none());
    assert_eq!(
        list(&mut c).await,
        vec![flag(SEQUENCE, RewardStatus::Reward, 0)]
    );
}

#[tokio::test]
async fn no_reward_before_finding_or_for_no_place() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (flag_id, status, why) in [
        (SEQUENCE, Status::ManualNotUnlock, "not found"),
        (ABYSS_FLAG, Status::BadReq, "an abyss flag"),
        (999_999, Status::BadReq, "no such flag"),
        (0, Status::BadReq, "no flag"),
    ] {
        let r = reward(&mut c, flag_id).await;
        assert_eq!(r.status, status as i32, "{why}");
        assert_eq!((r.flag, r.items), (None, vec![]), "{why}");
    }
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "nothing paid"
    );
}

#[tokio::test]
async fn places_found_and_paid_are_kept() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    go(&mut c, 1).await;
    for f in [SEQUENCE, ABERRANT, 15001] {
        assert_eq!(unlock(&mut c, f).await.status, Status::Ok as i32, "{f}");
    }
    assert_eq!(reward(&mut c, ABERRANT).await.status, Status::Ok as i32);
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        list(&mut c).await,
        vec![
            flag(15001, RewardStatus::NotReward, 0),
            flag(ABERRANT, RewardStatus::Reward, 0),
            flag(SEQUENCE, RewardStatus::NotReward, 0),
        ]
    );
    go(&mut c, 1).await;
    assert_eq!(
        unlock(&mut c, SEQUENCE).await.status,
        Status::ManualAlreadyUnlock as i32,
        "found in an earlier session"
    );
}

/// An Aberrant Field's place counts its objectives complete (boss 1/1 and pufferfish 4/4 of
/// 11101's four; chests 3/5 short), whenever the list is asked for.
#[tokio::test]
async fn an_aberrant_fields_place_counts_its_objectives_complete() {
    let objective = |id: u32, count: u64| pb::Achieve {
        achieve_id: id,
        count,
    };
    let (srv, players) = server_with(&["a"], |db, p| {
        for a in [
            objective(20_101_011, 1),
            objective(20_101_012, 3),
            objective(20_101_013, 4),
        ] {
            let id = i64::from(a.achieve_id);
            let row = (System::DungeonObjectives, i64::from(FIELD_11101), id);
            db.put_record(p[0].player_id, row.0, row.1, row.2, &a.encode_to_vec())
                .unwrap();
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    go(&mut c, 1).await;
    let found = unlock(&mut c, ABERRANT).await;
    assert_eq!(found.flag, Some(flag(ABERRANT, RewardStatus::NotReward, 2)));
    assert_eq!(
        reward(&mut c, ABERRANT).await.flag,
        Some(flag(ABERRANT, RewardStatus::Reward, 2))
    );
    unlock(&mut c, 15001).await;
    assert_eq!(
        list(&mut c).await,
        vec![
            flag(15001, RewardStatus::NotReward, 0),
            flag(ABERRANT, RewardStatus::Reward, 2)
        ],
        "another field's objectives don't count"
    );
}
