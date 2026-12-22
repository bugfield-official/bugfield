//! Character growth over the gate, with the request bodies the client sends: level-ups paid in
//! EXP books and gold, EXP from won fights, and lifting the level cap.

use bugfield::proto::pb::{BattleState, SceneActionType};
use bugfield::proto::{Message, Status, pb};

use crate::common::{
    CHAR, Client, Frame, enter_field, give, login, login_main, next_named, server_with,
};

const GOLD: u32 = 101;
/// EXP books: 1000, 5000 and 20000 EXP (Item RelateID), counted in this order.
const BOOKS: [u32; 3] = [190, 191, 192];
/// What lifting the first cap (20 -> 40) costs CHAR (LevelRule 101001).
const BREAK_MATERIAL: u32 = 1000;

fn count(n: &pb::PackNotice, item: u32) -> Option<i64> {
    n.items
        .iter()
        .filter_map(|i| i.main_item.as_ref())
        .find(|m| m.item_id == item)
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => b.num,
            _ => 0,
        })
}

async fn level_up(c: &mut Client, char_id: u32, nums: &[i64]) -> pb::CharacterLevelUpRsp {
    c.send(&pb::CharacterLevelUpReq {
        char_id,
        nums: nums.to_vec(),
    })
    .await;
    next_named(c, "CharacterLevelUpRsp").await.msg()
}

async fn level_break(c: &mut Client, char_id: u32) -> pb::CharacterLevelBreakRsp {
    c.send(&pb::CharacterLevelBreakReq { char_id }).await;
    next_named(c, "CharacterLevelBreakRsp").await.msg()
}

#[tokio::test]
async fn books_level_a_character_up_to_its_cap_then_the_cap_lifts() {
    // CHAR before a level-up: level 3 of 20, 1189 EXP into it.
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        let ch = pb::Character {
            character_id: CHAR,
            level: 3,
            exp: 1189,
            max_level: 20,
            ..Default::default()
        };
        db.put_character(pid, CHAR, &ch.encode_to_vec()).unwrap();
        give(db, pid, GOLD, 100_000);
        give(db, pid, BOOKS[0], 1);
        give(db, pid, BOOKS[2], 10);
        give(db, pid, BREAK_MATERIAL, 2);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    // An empty request names no character: CharNotExist.
    let r = level_up(&mut c, 0, &[]).await;
    assert_eq!(r.status, Status::CharNotExist as i32);
    let r = level_up(&mut c, CHAR, &[0, 0, 0]).await;
    assert_eq!(r.status, Status::BadReq as i32, "no books");

    // One 1000 EXP book gives level 4 with 469 EXP (level 3 needs 1720) for 21 gold, rounded up
    // per level: 531 x 0.02 = 10.62 -> 11, 469 x 0.02 = 9.38 -> 10.
    let r = level_up(&mut c, CHAR, &[1]).await;
    assert_eq!(
        (r.status, r.char_id, r.level, r.exp),
        (Status::Ok as i32, CHAR, 4, 469)
    );
    let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(count(&bag, BOOKS[0]), Some(0));
    assert_eq!(count(&bag, GOLD), Some(100_000 - 21));

    // 10 x 20000 EXP is more than reaching the cap needs: level 20, EXP 0, every book used.
    let r = level_up(&mut c, CHAR, &[0, 0, 10]).await;
    assert_eq!((r.status, r.level, r.exp), (Status::Ok as i32, 20, 0));
    let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(count(&bag, BOOKS[2]), Some(0));
    let r = level_up(&mut c, CHAR, &[1]).await;
    assert_eq!(r.status, Status::BadReq as i32, "at the cap");

    // Lifting the cap from 20 to 40 costs 2 of item 1000 and 2000 gold.
    let r = level_break(&mut c, CHAR).await;
    assert_eq!(
        (r.status, r.char_id, r.level, r.max_level),
        (Status::Ok as i32, CHAR, 20, 40)
    );
    let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(count(&bag, BREAK_MATERIAL), Some(0));
    // Below the cap (20 of 40), BAD_REQ; an unknown character, CharNotExist.
    let r = level_break(&mut c, CHAR).await;
    assert_eq!(r.status, Status::BadReq as i32);
    let r = level_break(&mut c, 0).await;
    assert_eq!(r.status, Status::CharNotExist as i32);
}

/// Stars and skill levels.
///
/// 102002 goes to star 2 for 3 of its 5 Promotion Certificates, and its skill 1020420 goes up
/// from level 1 for one skill book and 1250 gold, leaving 2 books and 28801 gold, listed in the
/// reply. Short of either: ITEM_NOT_ENOUGH.
#[tokio::test]
async fn stars_and_skill_levels_cost_their_items() {
    const CHAR2: u32 = 102_002;
    const CERTIFICATE: u32 = 31_202;
    const SKILL: u32 = 1_020_420;
    const ULTIMATE: u32 = 1_020_411;
    const BOOK: u32 = 1101;
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        let skill = |skill_id, skill_level| pb::CharacterSkill {
            skill_id,
            skill_level,
        };
        let ch = pb::Character {
            character_id: CHAR2,
            level: 1,
            max_level: 20,
            star: 1,
            character_skill_list: vec![skill(SKILL, 1), skill(ULTIMATE, 10)],
            ..Default::default()
        };
        db.put_character(pid, CHAR2, &ch.encode_to_vec()).unwrap();
        give(db, pid, CERTIFICATE, 5);
        give(db, pid, BOOK, 3);
        give(db, pid, GOLD, 30_051);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let ok = Status::Ok as i32;

    let r = star_up(&mut c, CHAR2).await;
    assert_eq!((r.status, r.char_id, r.star), (ok, CHAR2, 2));
    assert!(r.items.is_empty(), "no items in the reply");
    let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(count(&bag, CERTIFICATE), Some(2));
    assert_eq!(
        star_up(&mut c, CHAR2).await.status,
        Status::ItemNotEnough as i32,
        "star 3 takes 5"
    );
    assert_eq!(
        star_up(&mut c, 999_999).await.status,
        Status::CharNotExist as i32
    );

    let r = skill_up(&mut c, CHAR2, SKILL).await;
    assert_eq!(r.status, ok);
    let skill = r.skill.unwrap();
    assert_eq!((skill.skill_id, skill.skill_level), (SKILL, 2));
    let left = pb::PackNotice {
        items: r.items,
        ..Default::default()
    };
    assert_eq!(
        (count(&left, BOOK), count(&left, GOLD)),
        (Some(2), Some(28_801))
    );
    next_named(&mut c, "PackNotice").await;
    for (skill, status, what) in [
        (SKILL, Status::ItemNotEnough, "level 2 takes 3 books"),
        (ULTIMATE, Status::CharacterSkillLvIsMax, "at its last level"),
        (2_020_500, Status::BadReq, "another character's skill"),
    ] {
        let r = skill_up(&mut c, CHAR2, skill).await;
        assert_eq!(r.status, status as i32, "{what}");
    }
}

async fn star_up(c: &mut Client, char_id: u32) -> pb::CharacterStarUpRsp {
    c.send(&pb::CharacterStarUpReq { char_id }).await;
    next_named(c, "CharacterStarUpRsp").await.msg()
}

async fn skill_up(c: &mut Client, char_id: u32, skill_id: u32) -> pb::CharacterSkillLevelUpRsp {
    c.send(&pb::CharacterSkillLevelUpReq { char_id, skill_id })
        .await;
    next_named(c, "CharacterSkillLevelUpRsp").await.msg()
}

/// A won fight gives each team character its player level's EXP (225 at player level 8).
///
/// Field mission 110250, won as the client sends it (battle id and Finish, no type), raises
/// 102001 and 401001 (level 20 of 40) from 1225 to 1450 EXP, and 202001 from level 3 with 1504
/// EXP to level 4 with 9. They are listed before the fight's reply, and the level-up is shown in
/// its team slot. A won encounter gives the same.
#[tokio::test]
async fn a_won_fight_gives_the_team_its_exp() {
    const TEAM: [u32; 3] = [102_001, 401_001, 202_001];
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        for (character_id, level, exp, max_level) in [
            (TEAM[0], 20, 1225, 40),
            (TEAM[1], 20, 1225, 40),
            (TEAM[2], 3, 1504, 20),
        ] {
            let ch = pb::Character {
                character_id,
                level,
                exp,
                max_level,
                ..Default::default()
            };
            db.put_character(pid, character_id, &ch.encode_to_vec())
                .unwrap();
        }
        db.set_team(pid, TEAM).unwrap();
        db.set_level_exp(pid, 8, 155).unwrap();
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;

    c.send(&pb::FlagBattleStateUpdateReq {
        battle_id: 110_250,
        battle_state: BattleState::Finish as i32,
        mission_type: 0,
    })
    .await;
    let mut frames = Vec::new();
    while frames
        .last()
        .is_none_or(|f: &Frame| f.name != "FlagBattleStateUpdateRsp")
    {
        frames.push(c.recv_one().await);
    }
    let named = |name| frames.iter().find(|f| f.name == name);
    let levels = named("TeamCharExpUpdateNotice").map(|f| team_levels(f.msg()));
    assert_eq!(
        levels.expect("before the reply"),
        [(TEAM[0], 20, 1450), (TEAM[1], 20, 1450), (TEAM[2], 4, 9)]
    );
    let shown = named("ServerSceneSyncDataNotice").and_then(|f| level_shown(f.msg()));
    assert_eq!(shown, Some((TEAM[2], 4)), "in slot char3");

    let encounter = |battle_state: BattleState| pb::BattleEncounterStateUpdateReq {
        encounter_id: 1001,
        battle_state: battle_state as i32,
    };
    c.send(&encounter(BattleState::Start)).await;
    c.send(&encounter(BattleState::Finish)).await;
    let n = next_named(&mut c, "TeamCharExpUpdateNotice").await.msg();
    assert_eq!(
        team_levels(n),
        [(TEAM[0], 20, 1675), (TEAM[1], 20, 1675), (TEAM[2], 4, 234)]
    );

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, main, _) = login_main(srv.gate, row, token).await;
    let kept: Vec<(u32, u32, u32)> = TEAM
        .iter()
        .filter_map(|id| main.characters.iter().find(|ch| ch.character_id == *id))
        .map(|ch| (ch.character_id, ch.level, ch.exp))
        .collect();
    assert_eq!(
        kept,
        [(TEAM[0], 20, 1675), (TEAM[1], 20, 1675), (TEAM[2], 4, 234)]
    );
}

/// At player level 50 a win gives 1012, and a character at its cap gets nothing (402003 at 90
/// of 100 gains 1012; 401002 at 100 of 100 and 403002 at 80 of 80, waiting for its cap to be
/// lifted, stay at EXP 0).
#[tokio::test]
async fn at_level_50_a_win_gives_1012_and_none_at_the_cap() {
    const TEAM: [u32; 3] = [402_003, 401_002, 403_002];
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        for (character_id, level, max_level) in
            [(TEAM[0], 90, 100), (TEAM[1], 100, 100), (TEAM[2], 80, 80)]
        {
            let ch = pb::Character {
                character_id,
                level,
                max_level,
                ..Default::default()
            };
            db.put_character(pid, character_id, &ch.encode_to_vec())
                .unwrap();
        }
        db.set_team(pid, TEAM).unwrap();
        db.set_level_exp(pid, 50, 0).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    c.send(&pb::BattleEncounterStateUpdateReq {
        encounter_id: 1001,
        battle_state: BattleState::Start as i32,
    })
    .await;
    c.send(&pb::BattleEncounterStateUpdateReq {
        encounter_id: 1001,
        battle_state: BattleState::Finish as i32,
    })
    .await;
    let n = next_named(&mut c, "TeamCharExpUpdateNotice").await.msg();
    assert_eq!(
        team_levels(n),
        [(TEAM[0], 90, 1012), (TEAM[1], 100, 0), (TEAM[2], 80, 0)]
    );
}

fn team_levels(n: pb::TeamCharExpUpdateNotice) -> Vec<(u32, u32, u32)> {
    (n.char_levels.iter())
        .map(|l| (l.character_id, l.level, l.exp))
        .collect()
}

/// An UPDATE_CHARACTER_LV of the team's slot char3: (character, its level).
fn level_shown(n: pb::ServerSceneSyncDataNotice) -> Option<(u32, u32)> {
    let change = (n.data.into_iter())
        .flat_map(|d| d.server_data)
        .find(|s| s.action_type == SceneActionType::UpdateCharacterLv as i32)?;
    let slot = change.player?.team?.char3?;
    Some((slot.char_id, slot.char_lv))
}
