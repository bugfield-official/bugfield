//! Character achievements and medallions (gamedata::character_achievements): each character's
//! eight achievements; a finished one is claimed as the character's medallion (a CharacterBadge
//! item), and the medallions held open the character's rewards: Num 1-8 free, 9-16 once their
//! set is bought (500 Rhombites, the character's shop).
//!
//!   GetCharacterAchievementListReq{characterId} -> {characterAchievementLst: each achievement
//!       with a count above 0, hasRewardedIds: the rewards claimed,
//!       isUnlockedPayment, characterId, rewardedIdLst: the achievements whose medallion was
//!       claimed}. A character the player lacks: CharNotExist with its id.
//!   GetCharacterAchievementBadgeAwardReq{characterId, achievementId} -> {updateItems: the
//!       medallion's new total, achieves: the character's list, rewardedAchievementIdLst}.
//!       Not finished FAIL; claimed already AlreadyGotReward; not the character's CFG_NOT_FOUND.
//!   GetCharacterAchievementAwardReq{characterId, rewardIndex: Num} -> {items, rewardedIndexLst:
//!       every reward claimed, characterId}. No Num: every reward the medallions open (claim
//!       all). Too few medallions FAIL, claimed already AlreadyGotReward; for all, none open
//!       FAIL and every open one claimed AlreadyGotReward;
//!       of the paid set not bought FAIL; no such Num CFG_NOT_FOUND.
//!   GetCharacterAchievementUnlockPaymentReq{characterId} -> {updateItem: the Rhombites left,
//!       isUnlock, characterId}: the paid set bought at the character's shop price. Bought
//!       already HasUnlocked; too few Rhombites ITEM_NOT_ENOUGH.
//!   ShopBuyReq at the character's shop (game::shop) -> the same set bought, as the client's
//!       button does; CharacterBpBuyNotice{characterId} opens it there.
//! A bought set is also marked on the character (Character.isUnlockPayment), at the purchase
//!   and at login for sets bought before: the page reads that mark for the set's price and its
//!   red dot.
//! Not owned, for any of them: CharNotExist.
//!
//! Counts: a character's level, stars and level caps lifted (CharacterLv, CharacterStar,
//! CharacterLvBreak) are read from the character; battles won with it in the team, and as its
//! captain (CharacterVictory, CaptainVictory: a field mission or encounter won, a dungeon
//! cleared, a quick raid as game::dungeon has it) are counted. Each stops at its achievement's
//! count; those that moved are told after the reply (AchieveNotice).
//! Records CharacterAchievements: see migration 0028.

use std::collections::BTreeSet;

use super::{Ctx, HandlerResult, PlayerState, Refused, inventory, refuse};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::character_achievements::Track;
use crate::log;
use crate::proto::{Status, pb};
use crate::store::System;

const COUNT: i64 = 0;
const MEDALLION: i64 = 1;
const REWARD: i64 = 2;
const PAID: i64 = 3;

// EAchieveCondition kinds of character achievements: [character] count.
const CHARACTER_LV: u32 = 35;
const CHARACTER_STAR: u32 = 87;
const CHARACTER_VICTORY: u32 = 88;
const CAPTAIN_VICTORY: u32 = 89;
const CHARACTER_LV_BREAK: u32 = 90;

fn reward_key(character: u32, num: u32) -> i64 {
    i64::from(character) * 100 + i64::from(num)
}

/// An achievement's count now, at most its target.
fn count(p: &PlayerState, data: &GameData, achieve: u32) -> u64 {
    let Some(c) = data.character_achievements.conditions.get(&achieve) else {
        return 0;
    };
    let ch = c.params.first().and_then(|&id| p.character(id));
    let n = match (c.kind, ch) {
        (CHARACTER_LV, Some(ch)) => ch.level,
        (CHARACTER_STAR, Some(ch)) => ch.star,
        (CHARACTER_LV_BREAK, Some(ch)) => (data.characters.get(&ch.character_id))
            .map_or(0, |cfg| {
                cfg.breaks.iter().filter(|b| b.to <= ch.max_level).count() as u32
            }),
        (CHARACTER_VICTORY | CAPTAIN_VICTORY, _) => p
            .record::<pb::Achieve>(System::CharacterAchievements, COUNT, achieve.into())
            .map_or(0, |a| a.count as u32),
        _ => 0,
    };
    u64::from(n.min(c.count))
}

/// The character's achievements with a count above 0.
fn listed(p: &PlayerState, data: &GameData, track: &Track) -> Vec<pb::Achieve> {
    (track.achieves.iter())
        .map(|(a, _)| pb::Achieve {
            achieve_id: *a,
            count: count(p, data, *a),
        })
        .filter(|a| a.count > 0)
        .collect()
}

fn ids(p: &PlayerState, kind: i64) -> BTreeSet<i64> {
    p.record_ids(System::CharacterAchievements, kind)
        .into_iter()
        .collect()
}

fn medallions_claimed(p: &PlayerState, track: &Track) -> Vec<u32> {
    let claimed = ids(p, MEDALLION);
    (track.achieves.iter())
        .map(|(a, _)| *a)
        .filter(|a| claimed.contains(&i64::from(*a)))
        .collect()
}

fn rewards_claimed(p: &PlayerState, character: u32, track: &Track) -> Vec<u32> {
    let claimed = ids(p, REWARD);
    (track.rewards.keys().copied())
        .filter(|n| claimed.contains(&reward_key(character, *n)))
        .collect()
}

fn paid(p: &PlayerState, character: u32) -> bool {
    ids(p, PAID).contains(&i64::from(character))
}

/// The character's track, if the player has the character.
fn track_of(ctx: &Ctx, character: u32) -> Result<Track, Refused> {
    let track = ctx
        .data()
        .character_achievements
        .tracks
        .get(&character)
        .cloned();
    match track.filter(|_| ctx.player.character(character).is_some()) {
        Some(t) => Ok(t),
        None => refuse(
            Status::CharNotExist,
            format!("no character {character} (or none of its achievements)"),
        ),
    }
}

pub fn list(ctx: &mut Ctx, req: pb::GetCharacterAchievementListReq) -> HandlerResult {
    let id = req.character_id;
    let track = match track_of(ctx, id) {
        Ok(t) => t,
        Err(r) => {
            ctx.refused("GetCharacterAchievementListReq", r, |status| {
                pb::GetCharacterAchievementListRsp {
                    status,
                    character_id: id,
                    ..Default::default()
                }
            });
            return Ok(());
        }
    };
    let p = &ctx.player;
    let rsp = pb::GetCharacterAchievementListRsp {
        status: Status::Ok as i32,
        character_achievement_lst: listed(p, ctx.data(), &track),
        has_rewarded_ids: rewards_claimed(p, id, &track),
        is_unlocked_payment: paid(p, id),
        character_id: id,
        rewarded_id_lst: medallions_claimed(p, &track),
    };
    ctx.reply(&rsp);
    Ok(())
}

pub fn claim_medallion(
    ctx: &mut Ctx,
    req: pb::GetCharacterAchievementBadgeAwardReq,
) -> HandlerResult {
    let (id, achieve) = (req.character_id, req.achievement_id);
    let track = track_of(ctx, id)?;
    let Some(medallion) = track.medallion_of(achieve) else {
        return refuse(
            Status::CfgNotFound,
            format!("{achieve} is not an achievement of character {id}"),
        );
    };
    ensure!(
        !ids(ctx.player, MEDALLION).contains(&i64::from(achieve)),
        Status::AlreadyGotReward,
        "the medallion of {achieve} was claimed"
    );
    let target = ctx.data().character_achievements.conditions[&achieve].count;
    let n = count(ctx.player, ctx.data(), achieve);
    ensure!(
        n >= u64::from(target),
        Status::Fail,
        "achievement {achieve} at {n} of {target}"
    );
    let update_items = inventory::grant(ctx, &[medallion])?;
    ctx.player.put_record(
        System::CharacterAchievements,
        MEDALLION,
        achieve.into(),
        &pb::Achieve::default(),
        &mut ctx.uow,
    );
    let rsp = pb::GetCharacterAchievementBadgeAwardRsp {
        status: Status::Ok as i32,
        update_items,
        achieves: listed(ctx.player, ctx.data(), &track),
        rewarded_achievement_id_lst: medallions_claimed(ctx.player, &track),
    };
    ctx.reply(&rsp);
    Ok(())
}

pub fn claim_reward(ctx: &mut Ctx, req: pb::GetCharacterAchievementAwardReq) -> HandlerResult {
    let id = req.character_id;
    let track = track_of(ctx, id)?;
    let claimed = rewards_claimed(ctx.player, id, &track);
    let bought = paid(ctx.player, id);
    let open = |num: &u32| {
        let r = &track.rewards[num];
        (!r.paid || bought) && ctx.player.count(r.needs.0) >= r.needs.1
    };
    let nums: Vec<u32> = match req.reward_index {
        0 => {
            let opened: Vec<u32> = track.rewards.keys().copied().filter(open).collect();
            ensure!(
                !opened.is_empty(),
                Status::Fail,
                "character {id}: no reward open"
            );
            let left: Vec<u32> = opened
                .into_iter()
                .filter(|n| !claimed.contains(n))
                .collect();
            ensure!(
                !left.is_empty(),
                Status::AlreadyGotReward,
                "character {id}: every open reward claimed"
            );
            left
        }
        num => {
            let Some(r) = track.rewards.get(&num) else {
                return refuse(
                    Status::CfgNotFound,
                    format!("character {id} has no reward {num}"),
                );
            };
            ensure!(
                !claimed.contains(&num),
                Status::AlreadyGotReward,
                "character {id} reward {num} claimed"
            );
            ensure!(
                !r.paid || bought,
                Status::Fail,
                "character {id} reward {num}: the paid set is not bought"
            );
            ensure!(
                open(&num),
                Status::Fail,
                "character {id} reward {num} needs {} of {}",
                r.needs.1,
                r.needs.0
            );
            vec![num]
        }
    };
    // A reward the table names no item for is claimed, giving nothing.
    let gains: Vec<(u32, i64)> = nums.iter().filter_map(|n| track.rewards[n].item).collect();
    let items = inventory::grant(ctx, &gains)?;
    for &num in &nums {
        ctx.player.put_record(
            System::CharacterAchievements,
            REWARD,
            reward_key(id, num),
            &pb::Achieve::default(),
            &mut ctx.uow,
        );
    }
    let rsp = pb::GetCharacterAchievementAwardRsp {
        status: Status::Ok as i32,
        items,
        rewarded_index_lst: rewards_claimed(ctx.player, id, &track),
        character_id: id,
    };
    ctx.reply(&rsp);
    Ok(())
}

/// The paid set's price: the one item of the character's shop.
fn price(data: &GameData, track: &Track) -> Option<(u32, i64)> {
    let grid = data.shops.shops.get(&track.shop)?.grids.first()?;
    let item = data.shops.pools.get(&grid.pool_id)?.first()?;
    Some((item.currency?, i64::from(item.price)))
}

/// The character whose paid set this shop sells; refused if the player lacks the character or has
/// bought the set.
pub fn sold_by(ctx: &Ctx, shop: u32) -> Result<Option<u32>, Refused> {
    let Some(id) = ctx.data().character_achievements.sold_by(shop) else {
        return Ok(None);
    };
    track_of(ctx, id)?;
    ensure!(
        !paid(ctx.player, id),
        Status::HasUnlocked,
        "character {id}: the paid set was bought"
    );
    Ok(Some(id))
}

/// The paid set, once it is paid for.
pub fn open_paid_set(ctx: &mut Ctx, id: u32) {
    ctx.player.put_record(
        System::CharacterAchievements,
        PAID,
        id.into(),
        &pb::Achieve::default(),
        &mut ctx.uow,
    );
    mark_paid(ctx, id);
    log!(
        ctx.shared.log,
        "character-paid-set",
        player = ctx.player.id(),
        character = id
    );
}

/// The character's own mark that its paid set is bought (Character.isUnlockPayment): the
/// achievement page shows the set's price and keeps its red dot without it.
fn mark_paid(ctx: &mut Ctx, id: u32) {
    if let Some(ch) = ctx.player.character(id).filter(|c| !c.is_unlock_payment) {
        let mut ch = ch.clone();
        ch.is_unlock_payment = true;
        ctx.player.put_character(ch, &mut ctx.uow);
    }
}

/// At login: every bought paid set marked on its character, for sets bought before the mark was
/// kept.
pub fn mark_bought_sets(ctx: &mut Ctx) {
    for id in ids(ctx.player, PAID) {
        if let Ok(id) = u32::try_from(id) {
            mark_paid(ctx, id);
        }
    }
}

pub fn buy_paid_set(
    ctx: &mut Ctx,
    req: pb::GetCharacterAchievementUnlockPaymentReq,
) -> HandlerResult {
    let id = req.character_id;
    let track = track_of(ctx, id)?;
    ensure!(
        !paid(ctx.player, id),
        Status::HasUnlocked,
        "character {id}: the paid set was bought"
    );
    let Some((currency, cost)) = price(ctx.data(), &track) else {
        return refuse(
            Status::CfgNotFound,
            format!("character {id}: shop {} sells no unlock", track.shop),
        );
    };
    let pay = inventory::payment(ctx, currency, cost);
    inventory::spend(ctx, &pay)?;
    open_paid_set(ctx, id);
    let left = inventory::count(ctx, currency);
    let tag = ctx.data().items.tag(currency).unwrap_or_default();
    ctx.reply(&pb::GetCharacterAchievementUnlockPaymentRsp {
        status: Status::Ok as i32,
        update_item: vec![inventory::detail(inventory::stack_info(
            currency, tag, left,
        ))],
        is_unlock: true,
        character_id: id,
    });
    Ok(())
}

/// A battle won by this team (its first member the captain): one more on each member's
/// CharacterVictory and the captain's CaptainVictory.
pub fn won(ctx: &mut Ctx, team: &[u32]) {
    let data = ctx.shared.data.clone();
    let mut achieves = vec![];
    for (i, &char_id) in team.iter().enumerate().filter(|(_, c)| **c != 0) {
        let Some(track) = data.character_achievements.tracks.get(&char_id) else {
            continue;
        };
        for (achieve, _) in &track.achieves {
            let Some(c) = data.character_achievements.conditions.get(achieve) else {
                continue;
            };
            let counts = c.kind == CHARACTER_VICTORY || (c.kind == CAPTAIN_VICTORY && i == 0);
            if !counts || c.params.first() != Some(&char_id) {
                continue;
            }
            let mut a = (ctx.player)
                .record::<pb::Achieve>(System::CharacterAchievements, COUNT, (*achieve).into())
                .unwrap_or(pb::Achieve {
                    achieve_id: *achieve,
                    count: 0,
                });
            if a.count >= u64::from(c.count) {
                continue;
            }
            a.count += 1;
            ctx.player.put_record(
                System::CharacterAchievements,
                COUNT,
                (*achieve).into(),
                &a,
                &mut ctx.uow,
            );
            achieves.push(a);
        }
    }
    ctx.goals.add(achieves);
}
