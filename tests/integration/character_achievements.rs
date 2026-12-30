//! Character achievements and medallions (game::character_achievements) on the tables' own
//! rows: CHAR (101001) has 41010010-41010017, its medallion 51101, and 16 rewards (1-8 free,
//! 9-16 paid: 500 Rhombites at shop 1101001): the lists, medallion and reward claims, FAIL and
//! AlreadyGotReward refusals, CharNotExist for a character not owned.

use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    CHAR, Client, Frame, SECOND, enter_field, game_data, give, held, login, next_named,
    reply_named, server_with,
};

const MEDALLION: u32 = 51_101;
const RHOMBITE: u32 = 108;
/// CHAR's: Reach Level 20 / 40, Unlock Image Slot II (level 60), Collect 4 Briefings (star 5),
/// Unlock Image Slot III (star 3), Breakthrough 2 times, Battle together 100 times, 10 battles as
/// Team Leader.
const LEVEL_20: u32 = 41_010_014;
const LEVEL_40: u32 = 41_010_015;
const LEVEL_60: u32 = 41_010_012;
const STAR_5: u32 = 41_010_010;
const STAR_3: u32 = 41_010_013;
const BREAK_2: u32 = 41_010_011;
const TOGETHER_100: u32 = 41_010_016;
const LEADER_10: u32 = 41_010_017;

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn list(c: &mut Client, character_id: u32) -> pb::GetCharacterAchievementListRsp {
    ask(c, &pb::GetCharacterAchievementListReq { character_id }).await
}

async fn medallion(
    c: &mut Client,
    character_id: u32,
    achievement_id: u32,
) -> pb::GetCharacterAchievementBadgeAwardRsp {
    ask(
        c,
        &pb::GetCharacterAchievementBadgeAwardReq {
            character_id,
            achievement_id,
        },
    )
    .await
}

async fn reward(
    c: &mut Client,
    character_id: u32,
    reward_index: u32,
) -> pb::GetCharacterAchievementAwardRsp {
    ask(
        c,
        &pb::GetCharacterAchievementAwardReq {
            character_id,
            reward_index,
        },
    )
    .await
}

fn counts(l: &[pb::Achieve]) -> Vec<(u32, u64)> {
    let mut v: Vec<_> = l.iter().map(|a| (a.achieve_id, a.count)).collect();
    v.sort();
    v
}

fn amounts(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let mut v: Vec<_> = (items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect();
    v.sort();
    v
}

fn character(db: &Db, pid: u32, character_id: u32, level: u32, max_level: u32, star: u32) {
    let ch = pb::Character {
        character_id,
        level,
        max_level,
        star,
        ..Default::default()
    };
    db.put_character(pid, character_id, &ch.encode_to_vec())
        .unwrap();
}

#[test]
fn the_tables_tracks() {
    let a = &game_data().character_achievements;
    let t = &a.tracks[&CHAR];
    assert_eq!(t.achieves.len(), 8);
    assert!(t.achieves.iter().all(|(_, m)| *m == (MEDALLION, 1)));
    assert_eq!(t.rewards.len(), 16);
    assert!((1..=8).all(|n| !t.rewards[&n].paid) && (9..=16).all(|n| t.rewards[&n].paid));
    assert_eq!(
        t.rewards[&7].item,
        Some((31_101, 1)),
        "a Promotion Certificate"
    );
    let empty = &a.tracks[&102_003].rewards[&9];
    assert!(
        empty.paid && empty.item.is_none(),
        "the table names no item"
    );
    assert_eq!(t.rewards[&9].needs, (MEDALLION, 1));
    assert_eq!(t.shop, 1_101_001);
    let kinds: Vec<u32> = t
        .achieves
        .iter()
        .map(|(id, _)| a.conditions[id].kind)
        .collect();
    assert_eq!(kinds, [87, 90, 35, 87, 35, 35, 88, 89]);
    assert!(a.tracks.len() >= 35, "every character's");
}

/// The list: the achievements with a count only, each count at most its target; a character
/// not owned: CharNotExist with its id.
#[tokio::test]
async fn the_list_reads_the_character() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        character(db, pid, CHAR, 45, 60, 3);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let l = list(&mut c, CHAR).await;
    assert_eq!(
        (l.status, l.character_id, l.is_unlocked_payment),
        (Status::Ok as i32, CHAR, false)
    );
    assert_eq!(
        counts(&l.character_achievement_lst),
        [
            (STAR_5, 3),
            (BREAK_2, 2), // The caps 20 -> 40 -> 60 lifted
            (LEVEL_60, 45),
            (STAR_3, 3),
            (LEVEL_20, 20),
            (LEVEL_40, 40),
        ]
    );
    assert!(l.has_rewarded_ids.is_empty() && l.rewarded_id_lst.is_empty());
    let l = list(&mut c, 101_002).await;
    assert_eq!(
        (l.status, l.character_id),
        (Status::CharNotExist as i32, 101_002)
    );
}

/// A finished achievement's medallion, once; the refusals.
#[tokio::test]
async fn medallions() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        character(db, rows[0].player_id, CHAR, 20, 20, 0);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (char_id, achieve, status, what) in [
        (101_002, LEVEL_20, Status::CharNotExist, "not owned"),
        (CHAR, 42_020_010, Status::CfgNotFound, "another character's"),
        (CHAR, LEVEL_40, Status::Fail, "at 20 of 40"),
    ] {
        let r = medallion(&mut c, char_id, achieve).await;
        assert_eq!(r.status, status as i32, "{what}");
    }
    let r = medallion(&mut c, CHAR, LEVEL_20).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        amounts(&r.update_items),
        [(MEDALLION, 1)],
        "the medallion's total"
    );
    assert_eq!(
        counts(&r.achieves),
        [(LEVEL_60, 20), (LEVEL_20, 20), (LEVEL_40, 20)]
    );
    assert_eq!(r.rewarded_achievement_id_lst, [LEVEL_20]);
    let r = medallion(&mut c, CHAR, LEVEL_20).await;
    assert_eq!(r.status, Status::AlreadyGotReward as i32);
    let l = list(&mut c, CHAR).await;
    assert_eq!(l.rewarded_id_lst, [LEVEL_20]);
}

/// Rewards open on the medallions held, each once; the paid set once bought (500 Rhombites);
/// no Num claims every open one.
#[tokio::test]
async fn rewards_and_the_paid_set() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, MEDALLION, 1);
        give(db, pid, RHOMBITE, 499);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let track = &game_data().character_achievements.tracks[&CHAR];
    let r = reward(&mut c, CHAR, 1).await;
    assert_eq!((r.status, r.character_id), (Status::Ok as i32, CHAR));
    assert_eq!(amounts(&r.items), [track.rewards[&1].item.unwrap()]);
    assert_eq!(r.rewarded_index_lst, [1]);
    for (char_id, num, status, what) in [
        (CHAR, 1, Status::AlreadyGotReward, "claimed"),
        (CHAR, 2, Status::Fail, "needs 2 medallions"),
        (CHAR, 9, Status::Fail, "the paid set not bought"),
        (CHAR, 17, Status::CfgNotFound, "no such reward"),
        (
            CHAR,
            0,
            Status::AlreadyGotReward,
            "all: every open one claimed",
        ),
        (SECOND, 0, Status::Fail, "all: none open (no medallion)"),
        (101_002, 1, Status::CharNotExist, "not owned"),
    ] {
        let r = reward(&mut c, char_id, num).await;
        assert_eq!(r.status, status as i32, "{what}");
    }

    let buy = pb::GetCharacterAchievementUnlockPaymentReq { character_id: CHAR };
    let r: pb::GetCharacterAchievementUnlockPaymentRsp = ask(&mut c, &buy).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32, "499 of 500");
    drop(c);
    drop(srv);

    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, MEDALLION, 3);
        give(db, pid, RHOMBITE, 600);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r: pb::GetCharacterAchievementUnlockPaymentRsp = ask(&mut c, &buy).await;
    assert_eq!(
        (r.status, r.is_unlock, r.character_id),
        (Status::Ok as i32, true, CHAR)
    );
    assert_eq!(amounts(&r.update_item), [(RHOMBITE, 100)], "500 paid");
    let r: pb::GetCharacterAchievementUnlockPaymentRsp = ask(&mut c, &buy).await;
    assert_eq!(r.status, Status::HasUnlocked as i32);
    let l = list(&mut c, CHAR).await;
    assert!(l.is_unlocked_payment);

    // 3 medallions: 1-3 and 9-11 at once.
    let r = reward(&mut c, CHAR, 0).await;
    assert_eq!(r.status, Status::Ok as i32);
    let mut want: Vec<(u32, i64)> = [1, 2, 3, 9, 10, 11]
        .iter()
        .filter_map(|n| track.rewards[n].item)
        .collect();
    want.sort();
    assert_eq!(amounts(&r.items), want);
    assert_eq!(r.rewarded_index_lst, [1, 2, 3, 9, 10, 11]);
    let r = reward(&mut c, CHAR, 12).await;
    assert_eq!(r.status, Status::Fail as i32, "needs 4");
}

/// Every character's shop sells their paid set and nothing else.
#[test]
fn each_characters_shop_sells_their_paid_set() {
    let data = game_data();
    let tracks = &data.character_achievements.tracks;
    assert!(!tracks.is_empty());
    for (&id, track) in tracks {
        assert_eq!(data.character_achievements.sold_by(track.shop), Some(id));
        let [grid] = &data.shops.shops[&track.shop].grids[..] else {
            panic!("character {id}: one offer");
        };
        let [offer] = &data.shops.pools[&grid.pool_id][..] else {
            panic!("character {id}: one item");
        };
        assert_eq!(
            (offer.item_id, offer.currency, offer.price, grid.max),
            (0, Some(RHOMBITE), 500, Some(1)),
            "character {id}"
        );
    }
    assert_eq!(data.character_achievements.sold_by(600), None);
}

/// What the client's button sends: a purchase at the character's shop, without an item.
async fn buy_at_shop(c: &mut Client, character_id: u32) -> pb::ShopBuyRsp {
    let shop_id = game_data().character_achievements.tracks[&character_id].shop;
    let buy = pb::ShopBuyReq {
        shop_id,
        grid_id: 1,
        buy_times: 1,
        item_id: 0,
    };
    ask(c, &buy).await
}

/// The paid set bought at the character's shop: 500 Rhombites, no item, CharacterBpBuyNotice;
/// once, and only for a character the player has.
#[tokio::test]
async fn the_paid_set_is_bought_at_the_characters_shop() {
    let (srv, players) = server_with(&["poor", "a"], |db, rows| {
        give(db, rows[0].player_id, RHOMBITE, 499);
        give(db, rows[1].player_id, RHOMBITE, 1100);
        give(db, rows[1].player_id, MEDALLION, 1);
    })
    .await;
    let (mut poor, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = buy_at_shop(&mut poor, CHAR).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32, "499 of 500");
    assert!(!list(&mut poor, CHAR).await.is_unlocked_payment);

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let r = buy_at_shop(&mut c, 101_002).await;
    assert_eq!(r.status, Status::CharNotExist as i32, "not owned");
    let r = buy_at_shop(&mut c, CHAR).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert!(r.items.is_empty(), "{:?}", r.items);
    assert_eq!(r.grids.unwrap().buy_times, 1);
    let opened: pb::CharacterBpBuyNotice = next_named(&mut c, "CharacterBpBuyNotice").await.msg();
    assert_eq!(
        (opened.status, opened.character_id),
        (Status::Ok as i32, CHAR)
    );
    let r = reward(&mut c, CHAR, 9).await;
    assert_eq!(r.status, Status::Ok as i32, "open at once");
    let again = buy_at_shop(&mut c, CHAR).await;
    assert_eq!(again.status, Status::ShopGridBuyNumLimit as i32);
    drop(c);

    let (mut c, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(held(&frames, RHOMBITE), 600);
    assert!(list(&mut c, CHAR).await.is_unlocked_payment);
    assert!(!list(&mut c, SECOND).await.is_unlocked_payment);
    assert_eq!(marked(&mut c).await, [CHAR], "the character carries it too");

    // Bought by the other request, the shop does not sell it again.
    let other = pb::GetCharacterAchievementUnlockPaymentReq {
        character_id: SECOND,
    };
    let r: pb::GetCharacterAchievementUnlockPaymentRsp = ask(&mut c, &other).await;
    assert_eq!(r.status, Status::Ok as i32);
    let r = buy_at_shop(&mut c, SECOND).await;
    assert_eq!(r.status, Status::HasUnlocked as i32);
    assert_eq!(marked(&mut c).await, [CHAR, SECOND]);
}

/// The characters whose paid set is marked bought on the character itself
/// (Character.isUnlockPayment), as the login data has them.
async fn marked(c: &mut Client) -> Vec<u32> {
    let main: pb::PlayerMainDataRsp = ask(c, &pb::PlayerMainDataReq {}).await;
    let mut ids: Vec<u32> = (main.characters.iter())
        .filter(|ch| ch.is_unlock_payment)
        .map(|ch| ch.character_id)
        .collect();
    ids.sort_unstable();
    ids
}

/// A set bought before the character carried the mark: the login marks it, once, and no other.
#[tokio::test]
async fn a_set_bought_before_is_marked_at_login() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        let paid = pb::Achieve::default().encode_to_vec();
        db.put_record(pid, System::CharacterAchievements, 3, CHAR.into(), &paid)
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(marked(&mut c).await, [CHAR]);
    assert!(list(&mut c, CHAR).await.is_unlocked_payment);
    assert!(!list(&mut c, SECOND).await.is_unlocked_payment);
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        marked(&mut c).await,
        [CHAR],
        "a second login changes nothing"
    );
}

/// A won field encounter counts for each team member's "Battle together" and the captain's
/// "battles as Team Leader".
#[tokio::test]
async fn won_battles_count_for_the_team_and_its_captain() {
    // A character's achievement of this kind (88 battles together, 89 as Team Leader).
    let of_kind = |char_id, kind| {
        let a = &game_data().character_achievements;
        a.tracks[&char_id]
            .achieves
            .iter()
            .map(|(id, _)| *id)
            .find(|id| a.conditions[id].kind == kind)
            .unwrap()
    };
    let (srv, players) = server_with(&["a"], |db, rows| {
        db.set_team(rows[0].player_id, [CHAR, SECOND, 0]).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let encounter = |battle_state: pb::BattleState| pb::BattleEncounterStateUpdateReq {
        encounter_id: 1001,
        battle_state: battle_state as i32,
    };
    let r: pb::BattleEncounterStateUpdateRsp =
        ask(&mut c, &encounter(pb::BattleState::Start)).await;
    assert_eq!(r.status, Status::Ok as i32);
    let r: pb::BattleEncounterStateUpdateRsp =
        ask(&mut c, &encounter(pb::BattleState::Finish)).await;
    assert_eq!(r.status, Status::Ok as i32);
    let l = list(&mut c, CHAR).await;
    let got = counts(&l.character_achievement_lst);
    assert!(
        got.contains(&(TOGETHER_100, 1)) && got.contains(&(LEADER_10, 1)),
        "{got:?}"
    );
    assert_eq!(
        (of_kind(CHAR, 88), of_kind(CHAR, 89)),
        (TOGETHER_100, LEADER_10)
    );
    let l = list(&mut c, SECOND).await;
    let got = counts(&l.character_achievement_lst);
    assert!(got.contains(&(of_kind(SECOND, 88), 1)), "{got:?}");
    assert!(
        !got.iter().any(|(id, _)| *id == of_kind(SECOND, 89)),
        "not the captain: {got:?}"
    );
}

/// A stage of a Sequence Field that can be swept, and one more.
const STAGE: u32 = 120_101;
const OTHER_STAGE: u32 = 120_201;

/// The battle goals a frame moved: (achievement, count).
fn moved(frames: &[Frame]) -> Vec<(u32, u64)> {
    let mut all: Vec<(u32, u64)> = (frames.iter())
        .filter(|f| f.name == "AchieveNotice")
        .flat_map(|f| f.msg::<pb::AchieveNotice>().achieves)
        .filter(|a| {
            let goal = game_data()
                .character_achievements
                .conditions
                .get(&a.achieve_id);
            goal.is_some_and(|g| [88, 89].contains(&g.kind))
        })
        .map(|a| (a.achieve_id, a.count))
        .collect();
    all.sort_unstable();
    all
}

/// Every battle goal of a character: those won together, and those as captain.
fn goals(char_id: u32, kinds: &[u32]) -> Vec<u32> {
    let a = &game_data().character_achievements;
    (a.tracks[&char_id].achieves.iter())
        .map(|(id, _)| *id)
        .filter(|id| kinds.contains(&a.conditions[id].kind))
        .collect()
}

async fn after<Q: MsgId>(c: &mut Client, req: &Q, reply: &str) -> Vec<Frame> {
    c.send(req).await;
    let mut frames = vec![next_named(c, reply).await];
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        frames.push(f);
    }
    frames
}

/// A quick raid is a win of the team of the moment, though nobody fought, but only while its
/// leader led the stage's last battle: the leader's as captain too, the others' together.
#[tokio::test]
async fn a_quick_raid_counts_while_the_leader_led_the_stages_last_battle() {
    let cases = [
        // The team now, who led the stage last, whether it counts
        ("led it", [CHAR, SECOND, 0], CHAR, true),
        ("alone", [CHAR, 0, 0], CHAR, true),
        ("fought beside", [SECOND, CHAR, 0], CHAR, false),
        ("another led", [CHAR, SECOND, 0], SECOND, false),
        ("not known", [CHAR, SECOND, 0], 0, false),
    ];
    let names: Vec<String> = (0..cases.len()).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for (row, (_, team, led, _)) in rows.iter().zip(cases) {
            let p = row.player_id;
            db.set_team(p, team).unwrap();
            give(db, p, 10, 200);
            let fought = pb::DungeonData {
                dungeon_id: STAGE,
                finish_times: 1,
                char1: led,
                char2: if led == CHAR { SECOND } else { CHAR },
                ..Default::default()
            };
            db.put_dungeon(p, STAGE, &fought.encode_to_vec()).unwrap();
        }
    })
    .await;
    for ((name, token), (case, team, _, counts)) in players.iter().zip(cases) {
        let (mut c, _) = login(srv.gate, name, token).await;
        for time in 1..=2 {
            let raid = pb::DungeonSweepReq { dungeon_id: STAGE };
            let frames = after(&mut c, &raid, "DungeonSweepRsp").await;
            let r: pb::DungeonSweepRsp = frames[0].msg();
            assert_eq!(r.status, Status::Ok as i32, "{case}");
            let mut want: Vec<(u32, u64)> = vec![];
            if counts {
                want.extend(goals(team[0], &[88, 89]).iter().map(|g| (*g, time)));
                if team[1] != 0 {
                    want.extend(goals(team[1], &[88]).iter().map(|g| (*g, time)));
                }
                want.sort_unstable();
            }
            assert_eq!(moved(&frames), want, "{case}, raid {time}");
        }
        // One that is refused counts for nobody: a stage never cleared
        let raid = pb::DungeonSweepReq {
            dungeon_id: OTHER_STAGE,
        };
        let frames = after(&mut c, &raid, "DungeonSweepRsp").await;
        let r: pb::DungeonSweepRsp = frames[0].msg();
        assert_eq!(r.status, Status::Fail as i32, "{case}");
        assert_eq!(moved(&frames), [], "{case}");
    }
}

/// A stage fought tells the goals it moved, and makes its leader the one quick raids go by.
#[tokio::test]
async fn a_stage_fought_counts_and_sets_the_leader_for_quick_raids() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let p = rows[0].player_id;
        db.set_team(p, [CHAR, SECOND, 0]).unwrap();
        give(db, p, 10, 200);
        let before = pb::DungeonData {
            dungeon_id: STAGE,
            finish_times: 1,
            char1: SECOND,
            ..Default::default()
        };
        db.put_dungeon(p, STAGE, &before.encode_to_vec()).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let raid = pb::DungeonSweepReq { dungeon_id: STAGE };
    let frames = after(&mut c, &raid, "DungeonSweepRsp").await;
    assert_eq!(moved(&frames), [], "SECOND led the last battle");
    let enter = pb::DungeonEnterReq {
        dungeon_id: STAGE,
        char1: CHAR,
        ..Default::default()
    };
    after(&mut c, &enter, "DungeonEnterRsp").await;
    let frames = after(&mut c, &pb::DungeonFinishReq::default(), "DungeonFinishRsp").await;
    let mut first: Vec<(u32, u64)> = goals(CHAR, &[88, 89]).iter().map(|g| (*g, 1)).collect();
    first.sort_unstable();
    assert_eq!(moved(&frames), first, "CHAR fought it alone");
    after(&mut c, &pb::DungeonExitReq::default(), "DungeonExitRsp").await;
    let frames = after(&mut c, &raid, "DungeonSweepRsp").await;
    let mut second: Vec<(u32, u64)> = goals(CHAR, &[88, 89]).iter().map(|g| (*g, 2)).collect();
    second.extend(goals(SECOND, &[88]).iter().map(|g| (*g, 1)));
    second.sort_unstable();
    assert_eq!(
        moved(&frames),
        second,
        "now CHAR's, with the team of the moment"
    );
}
