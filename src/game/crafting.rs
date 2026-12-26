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
//! The craft's life skills (`Skills`; a recipe either processes a material or makes a thing):
//!   - chance: one skill adds to making, another to processing (handicraft, sewing, cooking);
//!   - saving: making takes less of every ingredient, rounded up as the client shows it (3 of 10%
//!     less stay 3); the recipe's cost in Energy stays;
//!   - a success may give back some of the ingredients it took, drawn at random: sewing always,
//!     handicraft when it makes. They are in skillReturnItems, and isLuckyReturn is set;
//!   - a success gives Energy back, up to the cap: only the bag's notice shows it;
//!   - cooking a dish may give a second one, and the player's own dishes last longer
//!     (`food_time`, when eaten).

use super::{
    Ctx, HandlerResult, campfires, collection, dye, inventory, life, pets, quests, refuse, stamina,
};
use crate::ensure;
use crate::gamedata::life::Recipe;
use crate::gamedata::pets::Trait;
use crate::log::unix_now;
use crate::proto::pb::{EBagItemTag, LifeType};
use crate::proto::{Status, pb};

/// The cooking skill effect that adds chance near a campfire (its SpellParam1: how much).
const NEAR_FIRE: u32 = 5;
/// The one that makes food last longer (a share of its time).
const FOOD_TIME: u32 = 2;

/// Which effects (ELifeSpellEffectType) do what for a craft.
#[derive(Default)]
struct Effects {
    make_chance: Option<u32>,
    process_chance: Option<u32>,
    saving: Option<u32>,
    /// Ingredients back, and whether a processed material gives them too.
    back: Option<(u32, bool)>,
    energy: Option<u32>,
    second: Option<u32>,
}

fn effects(t: LifeType) -> Effects {
    match t {
        LifeType::Cooking => Effects {
            make_chance: Some(0),
            process_chance: Some(1),
            saving: Some(4),
            second: Some(3),
            ..Default::default()
        },
        LifeType::Sewing => Effects {
            make_chance: Some(7),
            process_chance: Some(6),
            saving: Some(8),
            back: Some((9, true)),
            energy: Some(10),
            ..Default::default()
        },
        LifeType::Handicraft => Effects {
            make_chance: Some(17),
            process_chance: Some(21),
            saving: Some(22),
            back: Some((24, false)),
            energy: Some(23),
            ..Default::default()
        },
        LifeType::Making => Effects {
            make_chance: Some(18),
            saving: Some(25),
            energy: Some(26),
            ..Default::default()
        },
        _ => Effects::default(),
    }
}

/// What the player's skills do for one recipe.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Skills {
    /// Added to the chance.
    chance: f64,
    /// The share of every ingredient that is not taken.
    saving: f64,
    /// The chance to get ingredients back, and how many.
    back: (f64, usize),
    energy: i64,
    /// The chance of a second one.
    second: f64,
}

impl Skills {
    /// `learned`: the effects of the player's skills with their parameters.
    fn of(t: LifeType, processing: bool, learned: &[(u32, [f64; 2])]) -> Skills {
        let e = effects(t);
        let value = |effect: Option<u32>| {
            let found = effect.and_then(|e| learned.iter().find(|l| l.0 == e));
            found.map_or([0.0; 2], |l| l.1)
        };
        let making = |effect: Option<u32>| value(effect.filter(|_| !processing));
        let back = value(e.back.filter(|b| b.1 || !processing).map(|b| b.0));
        Skills {
            chance: match processing {
                true => value(e.process_chance)[0],
                false => value(e.make_chance)[0],
            },
            saving: making(e.saving)[0],
            back: (back[0], back[1] as usize),
            energy: value(e.energy)[0] as i64,
            second: making(e.second)[0],
        }
    }

    /// What `n` of an ingredient come to, reckoned as the client does (single precision, up).
    fn needed(&self, n: i64) -> i64 {
        f64::from(n as f32 * (1.0 - self.saving as f32)).ceil() as i64
    }
}

/// Up to `count` of the things in `used`, each drawn at random from what is left of them.
fn drawn(used: &[(u32, i64)], count: usize) -> Vec<(u32, i64)> {
    let mut left = used.to_vec();
    let mut out: Vec<(u32, i64)> = vec![];
    for _ in 0..count {
        let total: i64 = left.iter().map(|l| l.1).sum();
        if total <= 0 {
            break;
        }
        let mut at = rand::random_range(0..total);
        for (item, n) in &mut left {
            if at < *n {
                *n -= 1;
                match out.iter_mut().find(|o| o.0 == *item) {
                    Some(o) => o.1 += 1,
                    None => out.push((*item, 1)),
                }
                break;
            }
            at -= *n;
        }
    }
    out
}

/// How long food lasts for this player: their cooking skill adds its share.
pub fn food_time(ctx: &Ctx, seconds: i64) -> i64 {
    let more: f64 = (life::skill_effects(ctx.player, ctx.data(), LifeType::Cooking).iter())
        .filter(|e| e.0 == FOOD_TIME)
        .map(|e| e.1)
        .sum();
    (seconds as f64 * (1.0 + more)).round() as i64
}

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
    let learned = life::skill_params(ctx.player, ctx.data(), t);
    let skills = Skills::of(t, recipe.processing, &learned);
    let taken: Vec<(u32, i64)> = (recipe.ingredients.iter())
        .map(|&(item, n)| (item, skills.needed(n)))
        .collect();
    let costs: Vec<(u32, i64)> = recipe
        .cost
        .into_iter()
        .chain(taken.iter().copied())
        .collect();
    inventory::spend(ctx, &costs)?;
    let ok = rand::random::<f64>() < recipe.chance + bonus + skills.chance;
    let tag = ctx.data().items.tag(recipe.result);
    // Sewing an outfit already owned gives its coupons too.
    let sewn_again =
        ok && tag == Some(EBagItemTag::Fashion as i32) && ctx.player.count(recipe.result) > 0;
    let number = 1 + i64::from(ok && rand::random::<f64>() < skills.second);
    let mut result_items = match ok {
        true => inventory::grant(ctx, &[(recipe.result, number)])?,
        false => vec![],
    };
    if sewn_again {
        result_items.extend(dye::sewn_duplicate(ctx)?);
    }
    let back = match ok && rand::random::<f64>() < skills.back.0 {
        true => drawn(&taken, skills.back.1),
        false => vec![],
    };
    inventory::grant(ctx, &back)?;
    if ok {
        stamina::restore_energy(ctx, skills.energy)?;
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
        is_lucky_return: !back.is_empty(),
        skill_return_items: (back.into_iter())
            .map(|(item_id, num)| pb::BaseItem { item_id, num })
            .collect(),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Every effect there is, each with a size of its own (effect e: e hundredths, and e).
    fn all() -> Vec<(u32, [f64; 2])> {
        (0..27)
            .map(|e| (e, [f64::from(e) / 100.0, f64::from(e)]))
            .collect()
    }

    #[test]
    fn each_skill_counts_for_its_own_recipes() {
        let of = |t, processing| {
            let s = Skills::of(t, processing, &all());
            let hundredths = |x: f64| (x * 100.0).round() as i64;
            let back = (hundredths(s.back.0), s.back.1);
            (
                hundredths(s.chance),
                hundredths(s.saving),
                back,
                hundredths(s.second),
            )
        };
        let none = (0, 0);
        assert_eq!(of(LifeType::Cooking, false), (0, 4, none, 3));
        assert_eq!(of(LifeType::Cooking, true), (1, 0, none, 0));
        assert_eq!(of(LifeType::Sewing, false), (7, 8, (9, 9), 0));
        assert_eq!(of(LifeType::Sewing, true), (6, 0, (9, 9), 0));
        assert_eq!(of(LifeType::Handicraft, false), (17, 22, (24, 24), 0));
        assert_eq!(of(LifeType::Handicraft, true), (21, 0, none, 0));
        assert_eq!(of(LifeType::Making, false), (18, 25, none, 0));
        assert_eq!(of(LifeType::Fishing, false), (0, 0, none, 0));
        assert_eq!(of(LifeType::Gathering, false), (0, 0, none, 0));
    }

    #[test]
    fn energy_comes_from_the_crafts_own_skill() {
        for (t, effect) in [
            (LifeType::Sewing, 10),
            (LifeType::Handicraft, 23),
            (LifeType::Making, 26),
        ] {
            for processing in [true, false] {
                let energy = |e| Skills::of(t, processing, &[(e, [7.0, 0.0])]).energy;
                assert_eq!((energy(effect), energy(effect + 1)), (7, 0), "{t:?}");
            }
        }
        let cooking = Skills::of(LifeType::Cooking, false, &[(10, [7.0, 0.0])]);
        assert_eq!(cooking.energy, 0);
    }

    #[test]
    fn without_skills_nothing_changes() {
        for t in [
            LifeType::Cooking,
            LifeType::Sewing,
            LifeType::Handicraft,
            LifeType::Making,
        ] {
            for processing in [true, false] {
                let s = Skills::of(t, processing, &[]);
                assert_eq!(s, Skills::default());
                assert_eq!([1, 2, 3, 50, 999].map(|n| s.needed(n)), [1, 2, 3, 50, 999]);
            }
        }
    }

    #[test]
    fn saved_ingredients_are_rounded_up() {
        let needed = |saving, n| {
            let s = Skills {
                saving,
                ..Default::default()
            };
            s.needed(n)
        };
        assert_eq!([2, 4].map(|n| needed(0.04, n)), [2, 4], "as recorded");
        assert_eq!([1, 3, 5, 11].map(|n| needed(0.2, n)), [1, 3, 4, 9]);
        assert_eq!([1, 2, 3, 20].map(|n| needed(0.5, n)), [1, 1, 2, 10]);
        for n in 1..500_i64 {
            for percent in 1..=50 {
                let left = needed(f64::from(percent) / 100.0, n) as f64;
                let exact = n as f64 * f64::from(100 - percent) / 100.0;
                assert!(left >= 1.0 && left > exact - 0.001 && left < exact + 1.001);
            }
        }
    }

    #[test]
    fn what_comes_back_is_some_of_what_was_taken() {
        let used = [(1, 3), (2, 1), (3, 40)];
        for count in [0, 1, 5, 44, 100] {
            for _ in 0..200 {
                let back = drawn(&used, count);
                assert_eq!(
                    back.iter().map(|b| b.1).sum::<i64>(),
                    (count as i64).min(44)
                );
                for (item, n) in back {
                    assert!(used.iter().any(|u| u.0 == item && (1..=u.1).contains(&n)));
                }
            }
        }
        assert!(drawn(&[], 3).is_empty());
        let one = || drawn(&used, 1)[0].0;
        let seen: std::collections::BTreeSet<u32> = (0..2000).map(|_| one()).collect();
        assert_eq!(seen.len(), 3, "each of them can come");
    }
}
