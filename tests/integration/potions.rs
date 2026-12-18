//! The Agentia potions (game::items, gamedata::potions), with ItemUseReq{itemId, num} as the
//! client sends it: the reply lists nothing, then ADD_GOLBAL_BUFF and PlayerBuffNotice
//! with the family's buff; its time is added to what is left of it.

use bugfield::log::unix_now;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use crate::common::{Client, game_data, give, login, login_main, server_with};

const MINUTE: i64 = 60;
const DAY: i64 = 86_400;
const GLOBAL: i32 = pb::player_buff::BuffSystemType::Global as i32;
const HIDE: u32 = 471;
const CROSS: u32 = 481;
const ROSE: u32 = 491;

/// What a use told the player: the reply's status, the buffs it added to the scene and the
/// PlayerBuffNotice's (buff, end).
#[derive(Debug, Default)]
struct Used {
    status: i32,
    added: Vec<u32>,
    buffs: Vec<(u32, i64)>,
}

async fn use_potion(c: &mut Client, item_id: u32, num: u32) -> Used {
    c.send(&pb::ItemUseReq {
        item_id,
        num,
        ..Default::default()
    })
    .await;
    let mut got = Used {
        status: -1,
        ..Default::default()
    };
    loop {
        let Some(f) = c.try_recv(std::time::Duration::from_millis(400)).await else {
            return got;
        };
        match f.name {
            "ItemUseRsp" => {
                let r = f.msg::<pb::ItemUseRsp>();
                assert!(r.items.is_empty(), "the reply lists nothing");
                got.status = r.status;
            }
            "ServerSceneSyncDataNotice" => {
                for d in f.msg::<pb::ServerSceneSyncDataNotice>().data {
                    for s in d.server_data {
                        if s.action_type == pb::SceneActionType::AddGolbalBuff as i32 {
                            got.added.extend(s.player.unwrap().global_buff_ids);
                        }
                    }
                }
            }
            "PlayerBuffNotice" => {
                for p in f.msg::<pb::PlayerBuffNotice>().player_buffs {
                    assert_eq!(p.system_type, GLOBAL);
                    got.buffs
                        .extend(p.buff_lst.iter().map(|b| (b.buff_id, b.end_time)));
                }
            }
            _ => {}
        }
    }
}

fn globals(main: &pb::PlayerMainDataRsp) -> Vec<(u32, i64)> {
    (main.player_buffs.iter())
        .filter(|p| p.system_type == GLOBAL)
        .flat_map(|p| p.buff_lst.iter().map(|b| (b.buff_id, b.end_time)))
        .collect()
}

/// `end` is `seconds` after a moment in [before, now].
fn after(end: i64, before: i64, seconds: i64) -> bool {
    (before + seconds..=unix_now() + seconds).contains(&end)
}

#[test]
fn every_potion_has_its_familys_buff_and_time() {
    let p = &game_data().potions;
    let want = [
        (471, HIDE, 10 * MINUTE),
        (481, CROSS, DAY),
        (482, CROSS, 3 * DAY),
        (483, CROSS, 7 * DAY),
        (484, CROSS, 30 * DAY),
        (485, CROSS, 15 * DAY),
        (491, ROSE, DAY),
        (492, ROSE, 3 * DAY),
        (493, ROSE, 7 * DAY),
        (494, ROSE, 30 * DAY),
        (495, ROSE, 15 * DAY),
    ];
    for (item, buff, seconds) in want {
        let got = p.get(item).unwrap_or_else(|| panic!("potion {item}"));
        assert_eq!((got.buff, got.seconds), (buff, seconds), "potion {item}");
    }
    assert!(
        p.get(472).is_none() && p.get(180).is_none(),
        "no other potions"
    );
}

/// Each potion's buff for its time, the scene told; a family's sizes add up (1d, 3d, 7d each
/// move the end by exactly that); another family is a buff of its own; two at once count
/// twice; kept over a login.
#[tokio::test]
async fn potions_give_their_buff_and_add_to_what_is_left() {
    let (srv, players) = server_with(&["a"], |db, p| {
        for item in [471, 481, 482, 483, 491] {
            give(db, p[0].player_id, item, 2);
        }
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let before = unix_now();
    let u = use_potion(&mut c, 481, 1).await;
    assert_eq!(
        (u.status, u.added.clone()),
        (Status::Ok as i32, vec![CROSS])
    );
    let [(buff, mut end)] = u.buffs[..] else {
        panic!("{u:?}")
    };
    assert_eq!(buff, CROSS);
    assert!(after(end, before, DAY), "a day from now");
    for (item, num, days) in [(482, 1, 3), (483, 1, 7), (481, 1, 1), (482, 1, 3)] {
        let u = use_potion(&mut c, item, num).await;
        assert_eq!(u.status, Status::Ok as i32, "potion {item}");
        assert_eq!(
            u.buffs,
            [(CROSS, end + days * DAY)],
            "potion {item}: added on"
        );
        end += days * DAY;
    }
    let before = unix_now();
    let u = use_potion(&mut c, 491, 2).await;
    assert_eq!(u.buffs.len(), 1);
    assert_eq!(u.buffs[0].0, ROSE, "a buff of its own");
    assert!(
        after(u.buffs[0].1, before, 2 * DAY),
        "two at once: two days"
    );
    let rose = u.buffs[0].1;
    let before = unix_now();
    let u = use_potion(&mut c, 471, 1).await;
    assert!(after(u.buffs[0].1, before, 10 * MINUTE), "ten minutes");
    let hide = u.buffs[0].1;
    drop(c);
    let (_c, main, frames) = login_main(srv.gate, p, token).await;
    let mut got = globals(&main);
    got.sort();
    assert_eq!(got, [(HIDE, hide), (CROSS, end), (ROSE, rose)], "kept");
    for (item, left) in [(471, 1), (481, 0), (482, 0), (483, 1), (491, 0)] {
        assert_eq!(crate::common::held(&frames, item), left, "potion {item}");
    }
    let mut seen = std::collections::BTreeSet::new();
    let card = frames
        .iter()
        .find(|f| f.name == "SceneDataNotice")
        .map(|f| f.msg::<pb::SceneDataNotice>().data.unwrap().players);
    for pl in card.into_iter().flatten() {
        seen.extend(pl.global_buff_ids);
    }
    assert_eq!(seen, [HIDE, CROSS, ROSE].into(), "on the player's card");
}

/// A buff that has ended starts from now again, not from its old end.
#[tokio::test]
async fn a_potion_after_its_buff_ended_starts_from_now() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, 492, 1);
        let old = pb::Buff {
            buff_id: ROSE,
            end_time: unix_now() - DAY,
        };
        let kind = pb::player_buff::BuffSystemType::Global as i64;
        db.put_record(pid, System::Buffs, kind, ROSE.into(), &old.encode_to_vec())
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let before = unix_now();
    let u = use_potion(&mut c, 492, 1).await;
    assert_eq!(u.status, Status::Ok as i32);
    assert!(after(u.buffs[0].1, before, 3 * DAY), "{u:?}");
}

/// Not held, or fewer than asked: ITEM_NOT_ENOUGH, no buff, nothing spent.
#[tokio::test]
async fn a_potion_not_held_gives_nothing() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, 481, 1)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    for (item, num) in [(491, 1), (481, 2)] {
        let u = use_potion(&mut c, item, num).await;
        assert_eq!(u.status, Status::ItemNotEnough as i32, "{item} x{num}");
        assert!(u.added.is_empty() && u.buffs.is_empty(), "{item} x{num}");
    }
    drop(c);
    let (_c, main, frames) = login_main(srv.gate, p, token).await;
    assert!(globals(&main).is_empty());
    assert_eq!(crate::common::held(&frames, 481), 1, "nothing spent");
}
