//! The menu systems served from the player's records (see store::System), and the archive.

use bugfield::proto::{Status, pb};
use bugfield::store::{Db, System};
use prost::Message;

use crate::common::{login, server, server_with};

fn put<M: Message>(db: &Db, pid: u32, s: System, kind: i64, id: i64, m: &M) {
    db.put_record(pid, s, kind, id, &m.encode_to_vec()).unwrap();
}

/// The seeded player's friend is the second player (friends are Bugfield players).
fn seed(db: &Db, pid: u32, friend: u32) {
    let group = pb::OneGroupAchieveInfo {
        group_id: 60010000,
        rewarded_achieve_id_lst: vec![60010001],
        achieve_lst: vec![pb::Achieve {
            achieve_id: 60010002,
            count: 3,
        }],
        ..Default::default()
    };
    put(db, pid, System::AchieveGroups, 0, 60010000, &group);
    db.put_record(pid, System::AchieveGroups, 1, 60010000, &[])
        .unwrap();
    for n in 1..=12u32 {
        let r = pb::PlayerGachaRecord {
            gacha_id: 4000,
            item_id: 5_000_000 + n,
            gacha_time: i64::from(n),
        };
        put(db, pid, System::GachaRecords, 5, n.into(), &r);
    }
    let rel = pb::FriendBriefInfo {
        alias: "pal".into(),
        info: Some(pb::PlayerBriefInfo {
            // A stale copy, never shown: the card is built from the friend's player row.
            player_id: friend,
            nick_name: "Stale".into(),
            ..Default::default()
        }),
        friend_tag: 3001,
        friend_intimacy: 99,
        friend_background: 2002,
    };
    put(
        db,
        pid,
        System::Friends,
        pb::FriendListType::Friend as i64,
        friend.into(),
        &rel,
    );
    db.put_archive(pid, "ButtonModeState", "1").unwrap();
}

#[tokio::test]
async fn menus_show_the_players_records() {
    let (srv, players) = server_with(&["a", "friend"], |db, p| {
        seed(db, p[0].player_id, p[1].player_id)
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    c.send(&pb::GetAchieveGroupListReq::default()).await;
    let r = c.recv_one().await.msg::<pb::GetAchieveGroupListRsp>();
    assert_eq!(r.rewarded_group_id_lst, [60010000]);
    c.send(&pb::GetAchieveOneGroupReq { group_id: 60010000 })
        .await;
    let r = c.recv_one().await.msg::<pb::GetAchieveOneGroupRsp>();
    let g = r.current_group_achieve_info.unwrap();
    assert_eq!(
        (
            g.achieve_lst[0],
            g.rewarded_achieve_id_lst.clone(),
            r.is_reward
        ),
        (
            pb::Achieve {
                achieve_id: 60010002,
                count: 3
            },
            vec![60010001],
            true
        )
    );
    c.send(&pb::GetAchieveOneGroupReq { group_id: 60020000 })
        .await;
    let r = c.recv_one().await.msg::<pb::GetAchieveOneGroupRsp>();
    let g = r.current_group_achieve_info.unwrap();
    assert_eq!(
        (g.group_id, g.achieve_lst.len(), r.is_reward),
        (60020000, 3, false),
        "untouched group: the player's level alone"
    );

    // History: newest first, 5 a page, the page count; id and page left out.
    c.send(&pb::GachaRecordReq {
        gacha_id: 4000,
        page: 1,
    })
    .await;
    let r = c.recv_one().await.msg::<pb::GachaRecordRsp>();
    let items: Vec<u32> = r.records.iter().map(|x| x.item_id).collect();
    assert_eq!((r.total_page, r.gacha_id, r.page), (3, 0, 0));
    assert_eq!(
        items,
        [5_000_012, 5_000_011, 5_000_010, 5_000_009, 5_000_008]
    );
    c.send(&pb::GachaRecordReq {
        gacha_id: 4000,
        page: 3,
    })
    .await;
    let r = c.recv_one().await.msg::<pb::GachaRecordRsp>();
    assert_eq!(
        r.records.iter().map(|x| x.item_id).collect::<Vec<_>>(),
        [5_000_002, 5_000_001]
    );
    c.send(&pb::GachaRecordReq {
        gacha_id: 1000,
        page: 1,
    })
    .await;
    let r = c.recv_one().await.msg::<pb::GachaRecordRsp>();
    assert_eq!((r.total_page, r.records.len()), (0, 0));

    c.send(&pb::FriendReq {
        r#type: pb::FriendListType::Friend as i32,
    })
    .await;
    let r = c.recv_one().await.msg::<pb::FriendRsp>();
    assert_eq!(r.info.len(), 1);
    c.send(&pb::FriendReq {
        r#type: pb::FriendListType::Black as i32,
    })
    .await;
    assert!(c.recv_one().await.msg::<pb::FriendRsp>().info.is_empty());

    // A friend's card from the friend list (no intimacy); a stranger is unknown.
    let friend = &players[1].0;
    c.send(&pb::OtherPlayerInfoReq {
        player_id: friend.player_id,
    })
    .await;
    let r = c.recv_one().await.msg::<pb::OtherPlayerInfoRsp>();
    assert_eq!(
        (r.status, r.alias.as_str(), r.friend_tag, r.friend_intimacy),
        (Status::Ok as i32, "pal", 3001, 0)
    );
    assert_eq!(r.other_info.unwrap().nick_name, friend.name);
    c.send(&pb::OtherPlayerInfoReq { player_id: 7 }).await;
    let r = c.recv_one().await.msg::<pb::OtherPlayerInfoRsp>();
    assert_eq!(r.status, Status::PlayerNotFound as i32);
}

#[tokio::test]
async fn the_archive_keeps_what_the_client_saves() {
    let (srv, players) = server_with(&["a", "friend"], |db, p| {
        seed(db, p[0].player_id, p[1].player_id)
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let get = |key: &str| pb::GetArchiveInfoReq { key: key.into() };

    c.send(&get("ButtonModeState")).await;
    let r = c.recv_one().await.msg::<pb::GetArchiveInfoRsp>();
    assert_eq!(
        (r.status, r.key.as_str(), r.value.as_str()),
        (Status::Ok as i32, "", "1")
    );
    c.send(&get("never set")).await;
    let r = c.recv_one().await.msg::<pb::GetArchiveInfoRsp>();
    assert_eq!(
        (r.status, r.value.as_str()),
        (Status::Ok as i32, ""),
        "unset: OK, no value"
    );

    c.send(&pb::SetArchiveInfoReq {
        key: "guide".into(),
        value: "shown".into(),
    })
    .await;
    let r = c.recv_one().await.msg::<pb::SetArchiveInfoRsp>();
    assert_eq!(
        (r.status, r.key.as_str(), r.value.as_str()),
        (Status::Ok as i32, "guide", "shown")
    );
    c.send(&pb::SetArchiveInfoReq {
        key: String::new(),
        value: "x".into(),
    })
    .await;
    assert_eq!(
        c.recv_one().await.msg::<pb::SetArchiveInfoRsp>().status,
        Status::BadReq as i32
    );

    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&get("guide")).await;
    assert_eq!(
        c.recv_one().await.msg::<pb::GetArchiveInfoRsp>().value,
        "shown",
        "kept over a new login"
    );
}

#[tokio::test]
async fn the_character_screen_gets_every_worn_item() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::GetAllCharacterEquipReq::default()).await;
    let r = c.recv_one().await.msg::<pb::GetAllCharacterEquipRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    use pb::item_info::Item as Kind;
    assert_eq!(
        r.items.len(),
        2,
        "the worn armor piece and battle weapon, nothing else"
    );
    for d in &r.items {
        let worn = match d.main_item.as_ref().and_then(|i| i.item.as_ref()) {
            Some(Kind::Weapon(w)) => w.wearer_id,
            Some(Kind::Armor(a)) => a.wearer_id,
            Some(Kind::Poster(p)) => p.wearer_id,
            other => panic!("not gear: {other:?}"),
        };
        assert_ne!(worn, 0, "only worn items");
    }
}

/// A player keeps at most MAX_KEYS archive keys: a new key past them is BAD_REQ (and not kept);
/// changing a key already there always works. Keys and values over 1024 bytes are BAD_REQ.
#[tokio::test]
async fn the_archive_holds_a_bounded_number_of_keys() {
    use bugfield::game::archive::MAX_KEYS;
    let (srv, players) = server_with(&["full", "almost"], |db, p| {
        for i in 0..MAX_KEYS {
            db.put_archive(p[0].player_id, &format!("k{i}"), "1")
                .unwrap();
            if i + 1 < MAX_KEYS {
                db.put_archive(p[1].player_id, &format!("k{i}"), "1")
                    .unwrap();
            }
        }
    })
    .await;
    async fn set(c: &mut crate::common::Client, key: &str, value: &str) -> i32 {
        c.send(&pb::SetArchiveInfoReq {
            key: key.into(),
            value: value.into(),
        })
        .await;
        c.recv_one().await.msg::<pb::SetArchiveInfoRsp>().status
    }
    async fn value(c: &mut crate::common::Client, key: &str) -> String {
        c.send(&pb::GetArchiveInfoReq { key: key.into() }).await;
        c.recv_one().await.msg::<pb::GetArchiveInfoRsp>().value
    }
    let (mut full, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(set(&mut full, "new", "x").await, Status::BadReq as i32);
    assert_eq!(value(&mut full, "new").await, "", "not kept");
    assert_eq!(set(&mut full, "k3", "changed").await, Status::Ok as i32);
    assert_eq!(value(&mut full, "k3").await, "changed");

    let (mut almost, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let long = "x".repeat(1025);
    assert_eq!(
        set(&mut almost, &long, "v").await,
        Status::BadReq as i32,
        "key"
    );
    assert_eq!(
        set(&mut almost, "k", &long).await,
        Status::BadReq as i32,
        "value"
    );
    let edge = "x".repeat(1024);
    assert_eq!(
        set(&mut almost, &edge, &edge).await,
        Status::Ok as i32,
        "the last key"
    );
    assert_eq!(
        set(&mut almost, "one more", "v").await,
        Status::BadReq as i32
    );
}
