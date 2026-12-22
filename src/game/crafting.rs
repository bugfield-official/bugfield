//! Making things with a life skill: cooking, making (decorations), handicraft and sewing.
//!
//!   CookingFoodReq{food_id} / MakePropReq{make_id} / HandicraftReq{handicraft_id} /
//!   SewingReq{sewing_id}  -> the recipe (gamedata::life) made once: its cost and ingredients
//!                            taken, its chance rolled, on success its thing given;
//!                            LifeCommonResult{resultItems, isSuccess, lifeType}. The life event
//!                            counts (proficiency, LifeProficiencyNotice before the reply), the
//!                            bag's PackNotice follows the reply.
//!
//! Refused: CFG_NOT_FOUND for no such recipe or one out of its event dates;
//! LifeLvNotEnough below its level; ITEM_NOT_ENOUGH without its ingredients or cost, or when
//! the player never had the thing that opens it (the fish of a dish, the decoration or outfit
//! part a copy is made of).
//!
//! Cooking with has_camp_fire and a campfire near (game::campfires) adds the cooking skills'
//! near-a-fire chance (effect `NEAR_FIRE`: "Increases cooking success rate by N% when near a
//! campfire", 30601..).
//!
//! A recipe made moves quest conditions (game::quests): CookingNum (168; story 100086), and the
//! part-time jobs' [item] made (CookingNum01, MakeNum01, HandicraftNum01, SpinNum01).
//!
//! Handicraft: the nature of the pet that follows adds to the chance or takes from it
//! (game::pets).
//!
//! Not built: the skills' other effects (success, returns, lucky results).

use super::{
    Ctx, HandlerResult, campfires, collection, dye, inventory, life, pets, quests, refuse,
};
use crate::ensure;
use crate::gamedata::life::Recipe;
use crate::gamedata::pets::Trait;
use crate::log::unix_now;
use crate::proto::pb::{EBagItemTag, LifeType};
use crate::proto::{Status, pb};

/// The cooking skill effect that adds chance near a campfire (its SpellParam1: how much).
const NEAR_FIRE: u32 = 5;

pub fn cook(ctx: &mut Ctx, req: pb::CookingFoodReq) -> HandlerResult {
    let bonus = match req.has_camp_fire && campfires::near(ctx) {
        true => life::skill_effects(ctx.player, ctx.data(), LifeType::Cooking)
            .iter()
            .filter(|e| e.0 == NEAR_FIRE)
            .map(|e| e.1)
            .sum(),
        false => 0.0,
    };
    let result = make(ctx, LifeType::Cooking, req.food_id, bonus)?;
    ctx.reply(&pb::CookingFoodRsp {
        status: Status::Ok as i32,
        life_common_result: Some(result),
    });
    Ok(())
}

pub fn make_prop(ctx: &mut Ctx, req: pb::MakePropReq) -> HandlerResult {
    let result = make(ctx, LifeType::Making, req.make_id, 0.0)?;
    ctx.reply(&pb::MakePropRsp {
        status: Status::Ok as i32,
        life_common_result: Some(result),
    });
    Ok(())
}

pub fn handicraft(ctx: &mut Ctx, req: pb::HandicraftReq) -> HandlerResult {
    let bonus = pets::change(ctx.player, ctx.data(), Trait::HandicraftChance);
    let result = make(ctx, LifeType::Handicraft, req.handicraft_id, bonus.into())?;
    ctx.reply(&pb::HandicraftRsp {
        status: Status::Ok as i32,
        life_common_result: Some(result),
    });
    Ok(())
}

pub fn sewing(ctx: &mut Ctx, req: pb::SewingReq) -> HandlerResult {
    let result = make(ctx, LifeType::Sewing, req.sewing_id, 0.0)?;
    ctx.reply(&pb::SewingRsp {
        status: Status::Ok as i32,
        life_common_result: Some(result),
    });
    Ok(())
}

/// One making of recipe `id` of skill `t`, `bonus` more likely than its chance (less, below 0).
fn make(
    ctx: &mut Ctx,
    t: LifeType,
    id: u32,
    bonus: f64,
) -> Result<pb::LifeCommonResult, super::Refused> {
    let recipe = recipe(ctx, t, id)?;
    let level = life::base(ctx.player, t).level;
    ensure!(
        level >= recipe.level,
        Status::LifeLvNotEnough,
        "{t:?} {id} needs level {}, has {level}",
        recipe.level
    );
    if let Some(item) = recipe.needs {
        ensure!(
            collection::ever_had(ctx.player, item),
            Status::ItemNotEnough,
            "{t:?} {id} opens with item {item}, never had"
        );
    }
    let costs: Vec<(u32, i64)> = recipe
        .cost
        .into_iter()
        .chain(recipe.ingredients.iter().copied())
        .collect();
    inventory::spend(ctx, &costs)?;
    let ok = rand::random::<f64>() < recipe.chance + bonus;
    let tag = ctx.data().items.tag(recipe.result);
    // Sewing an outfit already owned gives its coupons too.
    let sewn_again =
        ok && tag == Some(EBagItemTag::Fashion as i32) && ctx.player.count(recipe.result) > 0;
    let mut result_items = match ok {
        true => inventory::grant(ctx, &[(recipe.result, 1)])?,
        false => vec![],
    };
    if sewn_again {
        result_items.extend(dye::sewn_duplicate(ctx)?);
    }
    let material = ok && tag == Some(EBagItemTag::Material as i32);
    if ok {
        quests::on(ctx, quests::Event::Made(t, recipe.result));
    } else if t == LifeType::Cooking {
        quests::on(ctx, quests::Event::CookingFailed);
    }
    life::on(
        ctx,
        t,
        life::Event::Made {
            recipe: &recipe,
            ok,
            material,
        },
    );
    Ok(pb::LifeCommonResult {
        result_items,
        is_success: ok,
        life_type: t as i32,
        ..Default::default()
    })
}

fn recipe(ctx: &Ctx, t: LifeType, id: u32) -> Result<Recipe, super::Refused> {
    let found = ctx
        .data()
        .life
        .skill(t)
        .and_then(|s| s.recipes.get(&id))
        .filter(|r| r.open_at(unix_now()));
    match found {
        Some(r) => Ok(r.clone()),
        None => refuse(
            Status::CfgNotFound,
            format!("{t:?} has no recipe {id} open"),
        ),
    }
}
