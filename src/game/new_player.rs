//! A new player: the start (gamedata::new_player), choosing a name, and the tutorial field.
//!
//! An account's first login creates its player (store::create_player): no name, level 1, the
//! first team, in the tutorial field (scene 100, its own channel). Its first PlayerLoginReq
//! gives the first characters (inventory::add_character); they reach the client with the
//! login's main data and bag, so no PackNotice is sent for them.
//!
//!   ChangeNickNameReq{nickName, birthday} -> {nickName}: the first name is free, a later one
//!     costs Player_NameChange_CostCurrency; 1..=Player_Name_Max_Length characters, no control
//!     characters, no listed word (BAD_WORD, game::words), and no other player's name
//!     (DUPLICATED_NAME).  The birthday is kept with the first name; one that is not a
//!     YYYY-MM-DD date is BAD_REQ.  The client asks for the first name itself (UILoginSystem
//!     CheckNewNickName) when the login names none.  The new name goes on the player's card
//!     in the scene, and everyone who sees the player gets UPDATE_NICKNAME with it.
//!   TutorialReq{tutorial_id, tutorial_name} -> OK (tutorial steps; nothing kept)
//!   GamePlayRewardReq{rewardId, num} -> a tutorial fight's reward in a dropped box
//!     ({dynamicTreasureBoxInfo}; opened and picked up as any dropped chest, game::chests),
//!     or the initial reward on first reaching the plaza (1003: {items}, into the bag);
//!     NewPlayer::play_reward.  Once per player: GamePlayRewardLimit after that (a replayed
//!     tutorial); an unknown reward is CFG_NOT_FOUND.  Those a dungeon's snowmen drop:
//!     game::snowmen.
//!
//! The first quest (InitialQuest 100011) is accepted by the client (AcceptQuestReq) right
//! after it asks for 1003 (gamedata::new_player), within the quest rules.

use super::chests::{self, Holds};
use super::world::Known;
use super::{Ctx, HandlerResult, inventory, refuse, rolls, scene, snowmen, words};
use crate::ensure;
use crate::gamedata::dungeons::snowman_drop;
use crate::gamedata::new_player::PlayReward;
use crate::gamedata::shop::days_from_civil;
use crate::log;
use crate::log::civil;
use crate::proto::pb::SceneActionType;
use crate::proto::{Status, pb};
use crate::store::System;

/// Kind of the CollectedItems records holding the game-play rewards taken (id = reward id).
const REWARDS_TAKEN: i64 = 200_000;

/// The start of a player who has nothing yet: the first characters and the starting look and
/// settings. The initial reward waits for the plaza (`game_play_reward`).
pub fn start(ctx: &mut Ctx) -> HandlerResult {
    let start = ctx.data().new_player.clone();
    if let Some(head) = start.head {
        ctx.player.set_head(head, &mut ctx.uow);
    }
    let main = &mut ctx.player.profile;
    main.phone_background = start.wallpaper.unwrap_or(0);
    // An (empty) buff list per buff system, as every account has.
    main.player_buffs = [
        pb::player_buff::BuffSystemType::Global,
        pb::player_buff::BuffSystemType::Life,
    ]
    .map(|t| pb::PlayerBuff {
        system_type: t as i32,
        ..Default::default()
    })
    .to_vec();
    ctx.player.save_profile(&mut ctx.uow);
    for &c in &start.characters {
        inventory::add_character(ctx, c)?;
    }
    default_look(ctx)?;
    // The login's main data and bag carry all of it.
    ctx.bag = Default::default();
    log!(
        ctx.shared.log,
        "player-new",
        player = ctx.player.id(),
        characters = start.characters
    );
    Ok(())
}

/// The starting wallpaper and badge as items in the bag (players from before: migration 26).
fn default_look(ctx: &mut Ctx) -> HandlerResult {
    let start = &ctx.data().new_player;
    let missing: Vec<(u32, i64)> = [start.wallpaper, start.badge]
        .into_iter()
        .flatten()
        .filter(|&id| ctx.player.count(id) == 0)
        .map(|id| (id, 1))
        .collect();
    if !missing.is_empty() {
        inventory::grant(ctx, &missing)?;
    }
    Ok(())
}

/// Whether a birthday is a real date written YYYY-MM-DD (as the client's picker sends it).
pub fn is_birthday(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !digits(0..4) {
        return false;
    }
    if !digits(5..7) || !digits(8..10) {
        return false;
    }
    let (y, m, d) = (s[..4].parse(), s[5..7].parse(), s[8..].parse());
    let (Ok(y), Ok(m), Ok(d)) = (y, m, d) else {
        return false;
    };
    (1..=12).contains(&m) && d >= 1 && civil(days_from_civil(y, m, d)) == (y, m, d)
}

pub fn change_nick_name(ctx: &mut Ctx, req: pb::ChangeNickNameReq) -> HandlerResult {
    ensure!(
        req.birthday.is_empty() || is_birthday(&req.birthday),
        Status::BadReq,
        "birthday {:?} is no YYYY-MM-DD date",
        req.birthday
    );
    let name = req.nick_name.trim().to_string();
    let max = ctx.data().new_player.name_max;
    let n = name.chars().count();
    ensure!(
        (1..=max).contains(&n),
        Status::IllegalLen,
        "a name of {n} characters (1 to {max})"
    );
    ensure!(
        !name.chars().any(char::is_control),
        Status::IllegalChar,
        "a name with control characters"
    );
    words::allowed(ctx, "name", &name)?;
    // Names are unique: DUPLICATED_NAME ("Duplicate name").
    ensure!(
        !ctx.world.name_taken(&name, ctx.player.id()),
        Status::DuplicatedName,
        "another player is already called {name:?}"
    );
    let first = ctx.player.row.name.is_empty();
    if !first && let Some(cost) = ctx.data().new_player.rename_cost {
        inventory::spend(ctx, &[cost])?; // Shown by the PackNotice
    }
    ctx.player.set_name(&name, &mut ctx.uow);
    if first && !req.birthday.is_empty() {
        ctx.player.profile.birthday = req.birthday.clone();
        ctx.player.save_profile(&mut ctx.uow);
    }
    ctx.world.add_known(Known {
        player_id: ctx.player.id(),
        label: ctx.player.row.label,
        name: name.clone(),
    });
    ctx.reply(&pb::ChangeNickNameRsp {
        status: Status::Ok as i32,
        nick_name: name.clone(),
        items: vec![],
        rename_allow_time: 0,
    });
    let shown = pb::ScenePlayer {
        player_name: name,
        ..Default::default()
    };
    scene::announce_change(ctx, SceneActionType::UpdateNickname, shown);
    Ok(())
}

pub fn tutorial(ctx: &mut Ctx, _req: pb::TutorialReq) -> HandlerResult {
    ctx.reply(&pb::TutorialRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

pub fn game_play_reward(ctx: &mut Ctx, req: pb::GamePlayRewardReq) -> HandlerResult {
    let id = req.reward_id;
    if let Some(pool) = snowman_drop(id) {
        return snowmen::collect(ctx, pool, req.num);
    }
    let Some(reward) = ctx.data().new_player.play_reward(id) else {
        return refuse(Status::CfgNotFound, format!("no known reward {id}"));
    };
    let taken = ctx
        .player
        .record::<()>(System::CollectedItems, REWARDS_TAKEN, id.into())
        .is_some();
    ensure!(!taken, Status::GamePlayRewardLimit, "reward {id} was taken");
    let reply = match reward {
        PlayReward::Box(pool) => pb::GamePlayRewardRsp {
            status: Status::Ok as i32,
            dynamic_treasure_box_info: Some(chests::drop_chest(ctx, Holds::Reward(pool))?),
            items: vec![],
        },
        PlayReward::Bag(pool) => {
            // The initial reward's unlock items go in the bag; the client opens a feature
            // when its item reaches the bag (BagModel::AddItemModels -> UpdateFunction).
            let gains = rolls::reward(ctx, pool);
            pb::GamePlayRewardRsp {
                status: Status::Ok as i32,
                dynamic_treasure_box_info: None,
                items: inventory::grant(ctx, &gains)?,
            }
        }
    };
    ctx.player.put_record(
        System::CollectedItems,
        REWARDS_TAKEN,
        id.into(),
        &(),
        &mut ctx.uow,
    );
    ctx.reply(&reply);
    Ok(())
}
