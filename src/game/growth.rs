//! Character growth: levels from EXP books and won fights, and lifting the level cap
//! (gamedata::characters).
//!
//!   A won field fight (game::missions, game::encounters): every team character gains the
//!     player level's [battle] team_exp EXP (no gold; EXP past the cap is lost, as for books),
//!     then TeamCharExpUpdateNotice{charLevels: each one's level and exp} goes out before the
//!     fight's reply, with UPDATE_CHARACTER_LV in its team slot for each that rose a level.
//!     Those at the cap stay at EXP 0. A monster kill gives no EXP, nor any account EXP.
//!   CharacterLevelUpReq{charId, nums} -> {charId, level, exp}, then the bag. `nums` counts
//!     each EXP book (the ExpBook items by id: 190, 191, 192, each worth its RelateID in EXP).
//!     The EXP fills levels up to the cap (maxLevel); EXP past the cap is lost and costs
//!     nothing, and every book sent is used (exp 0 at the cap).  Gold: the EXP added in each
//!     level times its ExpToCoin, rounded up per level.  CharNotExist for a character not owned.
//!     BAD_REQ for no books, more counts than books, or a character at its cap; ITEM_NOT_ENOUGH
//!     short of books or gold.
//!   CharacterLevelBreakReq{charId} -> {charId, level, maxLevel}, then the bag: at the cap, the
//!     LevelRule step from it is paid and the cap is lifted.  BAD_REQ below the cap or past the
//!     last step, CharNotExist, ITEM_NOT_ENOUGH short of its cost.
//!   CharacterStarUpReq{charId} -> {charId, star}, then the bag (no items in the reply): the
//!     next star's Promotion Certificates paid (CharacterStar).  CharNotExist, ITEM_NOT_ENOUGH
//!     short of them; BAD_REQ past the last star. At the last one their own gift, a Mascot Suit
//!     Coupon, comes by mail before the reply.
//!   CharacterSkillLevelUpReq{char_id, skill_id} -> {char_id, items: what is left of each item
//!     paid, skill: its new level}, then the bag: the skill's current level's cost paid (skill
//!     books and gold).  CharacterSkillLvIsMax at its last level, ITEM_NOT_ENOUGH short of the
//!     cost, CharNotExist; BAD_REQ for a skill the character does not have.

use super::{Ctx, HandlerResult, certificates, inventory, mail, quests, refuse, scene};
use crate::ensure;
use crate::gamedata::characters::CharacterCfg;
use crate::gamedata::{GOLD, GameData};
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag, SceneActionType};

/// What a character sends at their last star.
const MASCOT_COUPON: u32 = 114;

/// Where EXP takes a character, and the gold it costs.
struct Grown {
    level: u32,
    exp: u32,
    gold: i64,
}

/// `exp` more EXP for a character at `level` with `have` EXP into it, up to `cap`.
fn grow(cfg: &CharacterCfg, mut level: u32, have: u32, cap: u32, mut exp: i64) -> Grown {
    let (mut have, mut gold) = (i64::from(have), 0);
    while exp > 0 && level < cap {
        let Some(step) = cfg.levels.get(&level) else {
            break;
        };
        let added = exp.min(step.need_exp - have);
        // Rounded up per level; the epsilon keeps a whole product (1000 x 0.02) whole.
        gold += (added as f64 * step.coin_per_exp - 1e-9).ceil() as i64;
        exp -= added;
        have += added;
        if have >= step.need_exp {
            level += 1;
            have = 0;
        }
    }
    let exp = if level >= cap { 0 } else { have as u32 };
    Grown { level, exp, gold }
}

/// The EXP books, in the order the client counts them: (item, EXP each).
fn books(data: &GameData) -> Vec<(u32, i64)> {
    (data.items.of_tag(EBagItemTag::ExpBook as i32).iter())
        .map(|i| (i.id, i64::from(i.relate)))
        .collect()
}

fn owned(ctx: &Ctx, char_id: u32) -> Result<(pb::Character, CharacterCfg), super::Refused> {
    match (
        ctx.player.character(char_id),
        ctx.data().characters.get(&char_id),
    ) {
        (Some(ch), Some(cfg)) => Ok((ch.clone(), cfg.clone())),
        _ => refuse(Status::CharNotExist, format!("no character {char_id}")),
    }
}

/// A won field fight's EXP for the team (see the module notes).
pub fn battle_exp(ctx: &mut Ctx) {
    // A battle won: the team's character achievements count it.
    let team = ctx.player.row.team;
    super::character_achievements::won(ctx, &team);
    let exp = i64::from(ctx.shared.settings.battle.team_exp(ctx.player.row.level));
    let mut char_levels = Vec::new();
    let mut risen = Vec::new();
    for id in ctx.player.team() {
        let Ok((mut ch, cfg)) = owned(ctx, id) else {
            continue;
        };
        let grown = grow(&cfg, ch.level, ch.exp, ch.max_level, exp);
        if grown.level > ch.level {
            risen.push(id);
        }
        (ch.level, ch.exp) = (grown.level, grown.exp);
        char_levels.push(pb::CharacterLevelInfo {
            character_id: id,
            level: ch.level,
            exp: ch.exp,
        });
        ctx.player.put_character(ch, &mut ctx.uow);
    }
    ctx.notify(&pb::TeamCharExpUpdateNotice {
        status: Status::Ok as i32,
        char_levels,
    });
    for id in risen {
        let slot = scene::team_slot(ctx, id, |full, sc| sc.char_lv = full.char_lv);
        scene::announce(ctx, SceneActionType::UpdateCharacterLv, slot);
    }
}

pub fn level_up(ctx: &mut Ctx, req: pb::CharacterLevelUpReq) -> HandlerResult {
    let (mut ch, cfg) = owned(ctx, req.char_id)?;
    let books = books(ctx.data());
    ensure!(
        req.nums.len() <= books.len() && req.nums.iter().all(|n| *n >= 0),
        Status::BadReq,
        "book counts {:?} for {} books",
        req.nums,
        books.len()
    );
    let used: Vec<(u32, i64)> = (books.iter().zip(&req.nums))
        .filter(|(_, n)| **n > 0)
        .map(|((book, _), n)| (*book, *n))
        .collect();
    ensure!(!used.is_empty(), Status::BadReq, "no books");
    ensure!(
        ch.level < ch.max_level,
        Status::BadReq,
        "character {} is at its cap {}",
        ch.character_id,
        ch.max_level
    );
    let exp = (books.iter().zip(&req.nums))
        .map(|((_, each), n)| each.saturating_mul(*n))
        .fold(0i64, i64::saturating_add);
    let grown = grow(&cfg, ch.level, ch.exp, ch.max_level, exp);
    let costs: Vec<(u32, i64)> = used
        .into_iter()
        .chain((grown.gold > 0).then_some((GOLD, grown.gold)))
        .collect();
    inventory::spend(ctx, &costs)?;
    log!(
        ctx.shared.log,
        "character-level-up",
        player = ctx.player.id(),
        character = ch.character_id,
        from = ch.level,
        to = grown.level,
        gold = grown.gold
    );
    (ch.level, ch.exp) = (grown.level, grown.exp);
    let rsp = pb::CharacterLevelUpRsp {
        status: Status::Ok as i32,
        char_id: ch.character_id,
        level: ch.level,
        exp: ch.exp,
    };
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&rsp);
    Ok(())
}

pub fn level_break(ctx: &mut Ctx, req: pb::CharacterLevelBreakReq) -> HandlerResult {
    let (mut ch, cfg) = owned(ctx, req.char_id)?;
    let Some(step) = cfg.breaks.iter().find(|b| b.from == ch.max_level) else {
        return refuse(
            Status::BadReq,
            format!(
                "character {}: no cap past {}",
                ch.character_id, ch.max_level
            ),
        );
    };
    ensure!(
        ch.level == ch.max_level,
        Status::BadReq,
        "character {} at level {}, below its cap {}",
        ch.character_id,
        ch.level,
        ch.max_level
    );
    inventory::spend(ctx, &step.cost)?;
    log!(
        ctx.shared.log,
        "character-level-break",
        player = ctx.player.id(),
        character = ch.character_id,
        cap = step.to
    );
    ch.max_level = step.to;
    let rsp = pb::CharacterLevelBreakRsp {
        status: Status::Ok as i32,
        char_id: ch.character_id,
        level: ch.level,
        exp: ch.exp,
        max_level: ch.max_level,
    };
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&rsp);
    quests::on(ctx, quests::Event::LevelBreak);
    Ok(())
}

pub fn star_up(ctx: &mut Ctx, req: pb::CharacterStarUpReq) -> HandlerResult {
    let (mut ch, cfg) = owned(ctx, req.char_id)?;
    let star = ch.star + 1;
    let Some(cost) = cfg.stars.get(&star) else {
        return refuse(
            Status::BadReq,
            format!("character {}: no star {star}", cfg.id),
        );
    };
    inventory::spend(ctx, cost)?;
    log!(
        ctx.shared.log,
        "character-star-up",
        player = ctx.player.id(),
        character = cfg.id,
        star = star
    );
    ch.star = star;
    ctx.player.put_character(ch, &mut ctx.uow);
    if !cfg.stars.contains_key(&(star + 1)) {
        // Their last star: a gift from them, in the mail of their id with a 1 behind it.
        let gift = [(MASCOT_COUPON, 1)];
        mail::send_template(ctx, cfg.id * 10 + 1, &gift, unix_now());
    }
    let items = certificates::settle(ctx, cfg.id)?;
    ctx.reply(&pb::CharacterStarUpRsp {
        status: Status::Ok as i32,
        char_id: cfg.id,
        star,
        items,
    });
    Ok(())
}

pub fn skill_level_up(ctx: &mut Ctx, req: pb::CharacterSkillLevelUpReq) -> HandlerResult {
    let (mut ch, cfg) = owned(ctx, req.char_id)?;
    let skill_id = req.skill_id;
    let Some(costs) = cfg.skill_costs.get(&skill_id) else {
        return refuse(
            Status::BadReq,
            format!("character {} has no skill {skill_id}", cfg.id),
        );
    };
    let level = (ch.character_skill_list.iter())
        .find(|s| s.skill_id == skill_id)
        .map_or(1, |s| s.skill_level.max(1));
    ensure!(
        (level as usize) < costs.len(),
        Status::CharacterSkillLvIsMax,
        "character {} skill {skill_id} at its last level {level}",
        cfg.id
    );
    let cost = &costs[level as usize - 1];
    inventory::spend(ctx, cost)?;
    let skill = pb::CharacterSkill {
        skill_id,
        skill_level: level + 1,
    };
    match ch
        .character_skill_list
        .iter_mut()
        .find(|s| s.skill_id == skill_id)
    {
        Some(s) => *s = skill,
        None => ch.character_skill_list.push(skill),
    }
    log!(
        ctx.shared.log,
        "character-skill-up",
        player = ctx.player.id(),
        character = cfg.id,
        skill = skill_id,
        level = skill.skill_level
    );
    let items = left(ctx, cost);
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&pb::CharacterSkillLevelUpRsp {
        status: Status::Ok as i32,
        char_id: cfg.id,
        items,
        skill: Some(skill),
    });
    let ultimate = cfg.ultimates.contains(&skill_id);
    quests::on(ctx, quests::Event::SkillUp { ultimate });
    Ok(())
}

/// What is left of each item paid, as the skill level-up reply lists it.
fn left(ctx: &Ctx, paid: &[(u32, i64)]) -> Vec<pb::ItemDetail> {
    (paid.iter())
        .map(|&(item, _)| {
            let tag = ctx.data().items.tag(item).unwrap_or_default();
            inventory::detail(inventory::stack_info(
                item,
                tag,
                inventory::count(ctx, item),
            ))
        })
        .collect()
}
