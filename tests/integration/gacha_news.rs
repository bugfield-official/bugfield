//! What an SSR pull tells others (game::gacha_news): SystemNotice to every player online for
//! each SSR; for an SSR Salvager, the luck buff (1000, 900 s) and the puller's glow (status
//! 80001) to the players in the puller's channel within 25 m, never the puller; another SSR
//! starts the buff over.

use std::time::Duration;

use bugfield::log::unix_now;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, PityRow, System};

use crate::common::{
    Client, Frame, enter_field, game_data, give, login, login_main, moving, reply_named,
    server_with, update,
};

const TICKET: u32 = 104;
const REGULAR: u32 = 2000;
const LUCK: u32 = 1000;
const GLOW: u32 = 80001;
const GLOBAL: i64 = pb::player_buff::BuffSystemType::Global as i64;

/// The next pull is an SSR Salvager (the pity at its last pull).
fn ssr_next(db: &Db, pid: u32) {
    give(db, pid, TICKET, 10);
    let pity = PityRow {
        grp: 2,
        ssr_left: 1,
        sr_since: 0,
    };
    db.put_gacha_pity(pid, &pity).unwrap();
}

/// Stand at x (cm; y and z as common::moving's), once the world has it.
async fn stand(c: &mut Client, x: i32) {
    c.send(&pb::PlayerSceneRecordReq {
        data: Some(moving(x)),
    })
    .await;
    loop {
        if c.recv_one().await.name == "PlayerSceneSyncDataNotice" {
            return;
        }
    }
}

async fn pull(c: &mut Client, is_single: bool) -> pb::GachaRsp {
    c.send(&pb::GachaReq {
        gacha_id: REGULAR,
        is_single,
    })
    .await;
    let r: pb::GachaRsp = reply_named(c, "GachaRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    r
}

/// Every frame until the client has been quiet for a moment.
async fn drain(c: &mut Client) -> Vec<Frame> {
    let mut got = vec![];
    while let Some(f) = c.try_recv(Duration::from_millis(400)).await {
        got.push(f);
    }
    got
}

/// What a client was told: SystemNotices, glows (from whom), luck buffs (their end times), and
/// whose ADD_GOLBAL_BUFF it saw.
#[derive(Debug, Default)]
struct Told {
    notices: Vec<pb::SystemNoticeData>,
    glows: Vec<(u32, i64)>,
    buffs: Vec<i64>,
    added: Vec<u32>,
}

fn told(frames: &[Frame]) -> Told {
    let mut t = Told::default();
    for f in frames {
        match f.name {
            "SystemNotice" => t.notices.extend(f.msg::<pb::SystemNotice>().notice),
            "SceneInterActionPlayStatusNotice" => {
                let n = f.msg::<pb::SceneInterActionPlayStatusNotice>();
                let s = n.action_status.unwrap_or_default();
                if s.id == GLOW {
                    assert_eq!(n.push_type, pb::InterActionPushType::Immediately as i32);
                    t.glows.push((n.player_id, s.value3));
                }
            }
            "PlayerBuffNotice" => {
                for pb in f.msg::<pb::PlayerBuffNotice>().player_buffs {
                    assert_eq!(pb.system_type, GLOBAL as i32);
                    let ends = pb.buff_lst.iter().filter(|b| b.buff_id == LUCK);
                    t.buffs.extend(ends.map(|b| b.end_time));
                }
            }
            "ServerSceneSyncDataNotice" => {
                for d in f.msg::<pb::ServerSceneSyncDataNotice>().data {
                    for s in d.server_data {
                        let global = s.player.map(|p| p.global_buff_ids).unwrap_or_default();
                        if s.action_type == pb::SceneActionType::AddGolbalBuff as i32 {
                            assert_eq!(global, [LUCK]);
                            t.added.push(d.player_id);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    t
}

/// The luck buffs main data lists: (buff, end).
fn luck_in(main: &pb::PlayerMainDataRsp) -> Vec<(u32, i64)> {
    (main.player_buffs.iter())
        .filter(|p| p.system_type == GLOBAL as i32)
        .flat_map(|p| p.buff_lst.iter().map(|b| (b.buff_id, b.end_time)))
        .collect()
}

#[test]
fn the_tables_say_what_is_announced_and_how_far_luck_reaches() {
    use bugfield::game::gacha_news::notice_id;
    let data = game_data();
    let luck = data.gacha.luck.expect("Player_GachaRate_Up");
    assert_eq!((luck.buff, luck.reach, luck.seconds), (LUCK, 2500, 900));
    let pick = |tag: pb::EBagItemTag, quality: u32| {
        let mut ids: Vec<u32> = (data.items.items.keys().copied())
            .filter(|id| data.items.tag(*id) == Some(tag as i32))
            .filter(|id| data.items.quality(*id) == quality)
            .collect();
        ids.sort();
        *ids.first()
            .unwrap_or_else(|| panic!("{tag:?} of quality {quality}"))
    };
    let card = pb::EBagItemTag::Card;
    let poster = pb::EBagItemTag::Poster;
    assert_eq!(notice_id(data, pick(card, 4)), Some(1), "SSR Salvager");
    assert_eq!(notice_id(data, pick(poster, 4)), Some(2), "SSR Footage");
    assert_eq!(notice_id(data, pick(card, 3)), None, "SR Salvager");
    assert_eq!(notice_id(data, pick(poster, 3)), None, "SR Footage");
    assert_eq!(notice_id(data, 101), None, "gold");
    assert_eq!(notice_id(data, 999_999_999), None, "no such item");
}

/// An SSR Salvager: every player online is told (the puller too, and one in another scene), with
/// the puller's name, the Salvager and the puller's scene and channel; only the player 24 m
/// away gets the glow and the buff, not the one 26 m away nor the puller; kept over a login.
#[tokio::test]
async fn an_ssr_salvager_is_announced_and_lucks_those_near() {
    let (srv, players) = server_with(&["puller", "near", "far", "home"], |db, p| {
        ssr_next(db, p[0].player_id);
    })
    .await;
    let mut cs = Vec::new();
    for (p, token) in &players {
        cs.push(login(srv.gate, p, token).await.0);
    }
    let mut channel = None;
    for (c, x) in cs.iter_mut().zip([0, 2400, 2600]) {
        let (ch, _) = enter_field(c).await;
        assert!(channel.is_none_or(|c| c == ch), "one channel");
        channel = Some(ch);
        stand(c, x).await;
    }
    for c in cs.iter_mut() {
        drain(c).await;
    }
    let before = unix_now();
    let rsp = pull(&mut cs[0], true).await;
    let ssr = rsp.items[0].main_item.as_ref().unwrap().item_id;
    assert_eq!(game_data().items.quality(ssr), 4, "the pity's SSR");
    let puller = players[0].0.player_id;
    let near_id = players[1].0.player_id;
    let mut all = Vec::new();
    for c in cs.iter_mut() {
        all.push(told(&drain(c).await));
    }
    for (t, (p, _)) in all.iter().zip(&players) {
        assert_eq!(t.notices.len(), 1, "{}: one notice", p.name);
        let n = &t.notices[0];
        assert_eq!(n.notice_id, 1, "{}", p.name);
        assert_eq!(n.param, [players[0].0.name.clone(), ssr.to_string()]);
        assert_eq!(
            (n.scene_id, n.channel_id),
            (1, channel.unwrap()),
            "where it was pulled"
        );
    }
    let [me, near, far, home] = &all[..] else {
        unreachable!()
    };
    assert_eq!(
        near.glows,
        [(puller, i64::from(puller))],
        "the puller's glow"
    );
    assert_eq!(near.buffs.len(), 1);
    assert!(
        (before + 900..=unix_now() + 900).contains(&near.buffs[0]),
        "900 s"
    );
    assert_eq!(near.added, [near_id], "ADD_GOLBAL_BUFF for the one buffed");
    assert_eq!(me.added, [near_id], "the puller sees it on them");
    assert!(me.glows.is_empty() && me.buffs.is_empty(), "not the puller");
    assert!(
        far.glows.is_empty() && far.buffs.is_empty(),
        "26 m: too far"
    );
    assert!(
        home.glows.is_empty() && home.buffs.is_empty(),
        "another scene"
    );
    for (i, want) in [(1, 1), (0, 0), (2, 0), (3, 0)] {
        drop(std::mem::replace(
            &mut cs[i],
            Client::connect(srv.gate).await,
        ));
        let (p, token) = &players[i];
        let (_c, main, _) = login_main(srv.gate, p, token).await;
        assert_eq!(luck_in(&main).len(), want, "{}: kept over a login", p.name);
    }
}

/// The notices match the pull, whatever it gave: one per SSR item (Salvager 1, Footage 2), none
/// for the others; luck only when an SSR Salvager came.
#[tokio::test]
async fn notices_follow_every_ssr_of_a_ten_pull_and_nothing_else() {
    let (srv, players) = server_with(&["puller", "near"], |db, p| {
        give(db, p[0].player_id, TICKET, 30);
    })
    .await;
    let mut cs = Vec::new();
    for (p, token) in &players {
        let (mut c, _) = login(srv.gate, p, token).await;
        enter_field(&mut c).await;
        stand(&mut c, 0).await;
        cs.push(c);
    }
    for c in cs.iter_mut() {
        drain(c).await;
    }
    use bugfield::game::gacha_news::notice_id;
    for _ in 0..3 {
        let rsp = pull(&mut cs[0], false).await;
        let got: Vec<u32> = (rsp.items.iter())
            .map(|d| d.main_item.as_ref().unwrap().item_id)
            .collect();
        let want: Vec<(u32, String)> = (got.iter())
            .filter_map(|id| Some((notice_id(game_data(), *id)?, id.to_string())))
            .collect();
        let near = told(&drain(&mut cs[1]).await);
        told(&drain(&mut cs[0]).await);
        let notices: Vec<(u32, String)> = (near.notices.iter())
            .map(|n| (n.notice_id, n.param[1].clone()))
            .collect();
        assert_eq!(notices, want, "pulled {got:?}");
        let salvager = want.iter().any(|(n, _)| *n == 1);
        assert_eq!(
            near.buffs.len(),
            usize::from(salvager),
            "luck iff an SSR Salvager"
        );
    }
}

/// Another SSR while the buff lasts starts it over from then: one buff, the later end; a puller
/// gets the buff from another player's SSR, not their own.
#[tokio::test]
async fn another_ssr_starts_the_luck_over() {
    let (srv, players) = server_with(&["first", "second", "near"], |db, p| {
        ssr_next(db, p[0].player_id);
        ssr_next(db, p[1].player_id);
    })
    .await;
    let mut cs = Vec::new();
    for (p, token) in &players {
        let (mut c, _) = login(srv.gate, p, token).await;
        enter_field(&mut c).await;
        stand(&mut c, 100).await;
        cs.push(c);
    }
    for c in cs.iter_mut() {
        drain(c).await;
    }
    pull(&mut cs[0], true).await;
    let first_end = told(&drain(&mut cs[2]).await).buffs;
    let second_was = told(&drain(&mut cs[1]).await).buffs;
    told(&drain(&mut cs[0]).await);
    assert_eq!((first_end.len(), second_was.len()), (1, 1));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    pull(&mut cs[1], true).await;
    let near = told(&drain(&mut cs[2]).await);
    let first = told(&drain(&mut cs[0]).await);
    let second = told(&drain(&mut cs[1]).await);
    assert_eq!(near.buffs.len(), 1);
    assert!(near.buffs[0] > first_end[0], "started over, later");
    assert!(near.buffs[0] <= unix_now() + 900, "not added on top");
    assert_eq!(first.buffs.len(), 1, "the first puller, near the second");
    assert!(second.buffs.is_empty(), "not the puller");
    drop(std::mem::replace(
        &mut cs[2],
        Client::connect(srv.gate).await,
    ));
    let (p, token) = &players[2];
    let (_c, main, _) = login_main(srv.gate, p, token).await;
    assert_eq!(
        luck_in(&main),
        [(LUCK, near.buffs[0])],
        "one buff, the later end"
    );
}

/// At its end the buff goes, told as REMOVE_GOLBAL_BUFF; one that ended while away is gone at
/// login, untold.
#[tokio::test]
async fn the_luck_ends_with_remove_global_buff() {
    let (srv, players) = server_with(&["ending", "ended"], |db, p| {
        for (r, end) in p.iter().zip([unix_now() + 2, unix_now() - 5]) {
            let b = pb::Buff {
                buff_id: LUCK,
                end_time: end,
            };
            db.put_record(
                r.player_id,
                System::Buffs,
                GLOBAL,
                LUCK.into(),
                &b.encode_to_vec(),
            )
            .unwrap();
        }
    })
    .await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(luck_in(&main).len(), 1);
    let (who, change) = update(&mut c).await;
    assert_eq!(who, players[0].0.player_id);
    assert_eq!(
        (change.action_type, change.player.unwrap().global_buff_ids),
        (pb::SceneActionType::RemoveGolbalBuff as i32, vec![LUCK])
    );
    drop(c);
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert!(luck_in(&main).is_empty());
    let (_c, main, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    assert!(luck_in(&main).is_empty(), "ended while away");
}
