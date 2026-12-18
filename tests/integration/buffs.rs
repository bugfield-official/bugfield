//! Food buffs (game/buffs), with the requests the client sends (ItemUseReq{itemId, num 1}) and
//! the answers.

use bugfield::log::unix_now;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use crate::common::{Client, give, login, login_main, server_with, update};

/// 900 s (as most foods).
const FOOD: u32 = 5_013_023;
/// 60 s
const SHORT: u32 = 5_013_000;
const LIFE: i64 = pb::player_buff::BuffSystemType::Life as i64;

/// What eating told the player: the reply's status, the scene change (ADD_FOOD_BUFF to the
/// player and those who see them) and PlayerBuffNotice's buffs. The world's scene notice can
/// overtake the reply, so they are collected in any order.
struct Eaten {
    status: i32,
    change: Option<pb::SceneServerData>,
    buffs: Vec<(i32, u32, i64)>,
}

async fn eat(c: &mut Client, item_id: u32) -> Eaten {
    c.send(&pb::ItemUseReq {
        item_id,
        num: 1,
        ..Default::default()
    })
    .await;
    let mut got = Eaten {
        status: -1,
        change: None,
        buffs: vec![],
    };
    loop {
        let f = c.recv_one().await;
        match f.name {
            "ItemUseRsp" => got.status = f.msg::<pb::ItemUseRsp>().status,
            "ServerSceneSyncDataNotice" => {
                let n = f.msg::<pb::ServerSceneSyncDataNotice>();
                got.change = n.data.into_iter().flat_map(|d| d.server_data).next();
            }
            "PlayerBuffNotice" => got.buffs = flat(&f.msg::<pb::PlayerBuffNotice>().player_buffs),
            _ => {}
        }
        let refused = got.status > 0 && got.status != Status::Ok as i32;
        if refused || (got.status >= 0 && !got.buffs.is_empty()) {
            return got;
        }
    }
}

fn flat(buffs: &[pb::PlayerBuff]) -> Vec<(i32, u32, i64)> {
    (buffs.iter())
        .flat_map(|p| {
            p.buff_lst
                .iter()
                .map(|b| (p.system_type, b.buff_id, b.end_time))
        })
        .collect()
}

#[tokio::test]
async fn eating_gives_the_foods_buff() {
    let (srv, players) = server_with(&["a"], |db, p| {
        give(db, p[0].player_id, FOOD, 2);
        give(db, p[0].player_id, SHORT, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    let r = eat(&mut c, FOOD).await;
    assert_eq!(r.status, Status::Ok as i32);
    let change = r.change.expect("ADD_FOOD_BUFF to the player");
    assert_eq!(
        (change.action_type, change.player.unwrap().food_buff_ids),
        (pb::SceneActionType::AddFoodBuff as i32, vec![FOOD])
    );
    let first = r.buffs;
    let life = pb::player_buff::BuffSystemType::Life as i32;
    assert_eq!(first.len(), 1);
    assert_eq!((first[0].0, first[0].1), (life, FOOD));
    assert!(
        (first[0].2 - (unix_now() + 900)).abs() <= 2,
        "900 s: {first:?}"
    );

    // The same food again: its time starts over (one buff, a later end).
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let again = eat(&mut c, FOOD).await.buffs;
    assert_eq!(again.len(), 1);
    assert!(again[0].2 > first[0].2, "{again:?} after {first:?}");

    // Another food stacks beside it.
    assert_eq!(eat(&mut c, SHORT).await.buffs[0].1, SHORT);
    assert_eq!(
        eat(&mut c, SHORT).await.status,
        Status::ItemNotEnough as i32
    );

    drop(c);
    let (_, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let types: Vec<i32> = main.player_buffs.iter().map(|p| p.system_type).collect();
    let global = pb::player_buff::BuffSystemType::Global as i32;
    assert_eq!(types, [life, global], "both kinds listed");
    let ids: Vec<u32> = flat(&main.player_buffs).iter().map(|b| b.1).collect();
    assert_eq!(ids, [SHORT, FOOD]);
}

#[tokio::test]
async fn a_buff_ends_with_remove_food_buff() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        for (id, end) in [(FOOD, unix_now() + 2), (SHORT, unix_now() - 5)] {
            let b = pb::Buff {
                buff_id: id,
                end_time: end,
            };
            db.put_record(pid, System::Buffs, LIFE, id.into(), &b.encode_to_vec())
                .unwrap();
        }
    })
    .await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let ids: Vec<u32> = flat(&main.player_buffs).iter().map(|b| b.1).collect();
    assert_eq!(ids, [FOOD], "one ended while away: gone, not told");

    let (_, change) = update(&mut c).await;
    assert_eq!(
        (change.action_type, change.player.unwrap().food_buff_ids),
        (pb::SceneActionType::RemoveFoodBuff as i32, vec![FOOD])
    );
    drop(c);
    let (_, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert!(flat(&main.player_buffs).is_empty());
}
