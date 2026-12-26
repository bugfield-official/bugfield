//! What the learned life skills do when a thing is made: chance, less material, material and
//! Energy back, a second dish.

use std::collections::HashMap;

use bugfield::game::collection::EVER;
use bugfield::game::life::{BASE, SKILLS};
use bugfield::game::stamina::ENERGY;
use bugfield::gamedata::life::Recipe;
use bugfield::proto::pb::LifeType::{self, Cooking, Handicraft, Making, Sewing};
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{Client, game_data, give, held, held_in, login, next_named, server_with};

/// A processed material and a made thing of each craft (making only makes).
const YARN: (LifeType, u32) = (Sewing, 5_032_001);
const OUTFIT: (LifeType, u32) = (Sewing, 4_011_012);
const CATCHER: (LifeType, u32) = (Handicraft, 2_001_000_010);
const BUILT: (LifeType, u32) = (Handicraft, 5_052_001);
const COOKED: (LifeType, u32) = (Cooking, 5_012_001);
const DISH: (LifeType, u32) = (Cooking, 5_013_007);
const DECORATION: (LifeType, u32) = (Making, 5_042_604);
/// The Energy a level 1 player is refilled to.
const CAP: i64 = 600;

fn recipe((t, id): (LifeType, u32)) -> &'static Recipe {
    &game_data().life.skill(t).unwrap().recipes[&id]
}

/// Skills of a craft by their effect, each learned up to a level.
fn learned(t: LifeType, skills: &[(u32, u32)]) -> pb::LifeSkill {
    let table = &game_data().life.skill(t).unwrap().skills;
    let id = |effect| {
        let of = |levels: &[_]| -> bool {
            let first: Option<&bugfield::gamedata::life::SkillLevel> = levels.first();
            first.is_some_and(|l| l.effect == effect)
        };
        *table.iter().find(|(_, levels)| of(levels)).unwrap().0
    };
    pb::LifeSkill {
        life_type: t as i32,
        life_skill_info: (skills.iter())
            .map(|&(effect, lv)| pb::SingleLifeSkillInfo {
                skill_id: id(effect),
                lv,
                start_study_time: -1,
            })
            .collect(),
    }
}

/// A player who can make this `times` over: its level, what opens it and its ingredients.
fn ready(db: &Db, pid: u32, what: (LifeType, u32), times: i64, skills: &pb::LifeSkill) {
    let (r, t) = (recipe(what), what.0);
    let level = pb::LifeBaseInfo {
        life_type: t as i32,
        level: r.level,
        proficiency_value: 0,
    };
    let put = |kind, bytes: Vec<u8>| {
        db.put_record(pid, System::Life, kind, t as i64, &bytes)
            .unwrap();
    };
    put(BASE, level.encode_to_vec());
    put(SKILLS, skills.encode_to_vec());
    if let Some(item) = r.needs {
        db.put_record(pid, System::CollectedItems, EVER, item.into(), &[])
            .unwrap();
    }
    for (item, n) in &r.ingredients {
        give(db, pid, *item, n * times);
    }
}

async fn ask<Q: MsgId>(c: &mut Client, req: &Q, reply: &str) -> crate::common::Frame {
    c.send(req).await;
    next_named(c, reply).await
}

/// Makes it once: the result and the bag's notice after it.
async fn make(c: &mut Client, (t, id): (LifeType, u32)) -> (pb::LifeCommonResult, pb::PackNotice) {
    let (status, result) = match t {
        Cooking => {
            let req = pb::CookingFoodReq {
                food_id: id,
                ..Default::default()
            };
            let r: pb::CookingFoodRsp = ask(c, &req, "CookingFoodRsp").await.msg();
            (r.status, r.life_common_result)
        }
        Sewing => {
            let req = pb::SewingReq { sewing_id: id };
            let r: pb::SewingRsp = ask(c, &req, "SewingRsp").await.msg();
            (r.status, r.life_common_result)
        }
        Handicraft => {
            let req = pb::HandicraftReq { handicraft_id: id };
            let r: pb::HandicraftRsp = ask(c, &req, "HandicraftRsp").await.msg();
            (r.status, r.life_common_result)
        }
        _ => {
            let req = pb::MakePropReq { make_id: id };
            let r: pb::MakePropRsp = ask(c, &req, "MakePropRsp").await.msg();
            (r.status, r.life_common_result)
        }
    };
    assert_eq!(status, Status::Ok as i32, "{t:?} {id}");
    (result.unwrap(), next_named(c, "PackNotice").await.msg())
}

/// What a number of makings came to.
#[derive(Debug, Default)]
struct Tally {
    made: i64,
    failed: i64,
    second: i64,
    returned: i64,
}

/// Makes it `times` over, checking each time that the bag holds what the result says: every
/// ingredient less `saving`, plus what came back.
async fn tally(what: (LifeType, u32), skills: &[(u32, u32)], saving: f64, times: i64) -> Tally {
    let r = recipe(what);
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        ready(db, pid, what, times, &learned(what.0, skills));
        give(db, pid, ENERGY, 1_000_000);
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut bag: HashMap<u32, i64> = (r.ingredients.iter())
        .map(|(item, _)| (*item, held(&frames, *item)))
        .collect();
    let mut energy = held(&frames, ENERGY);
    let mut sum = Tally::default();
    for _ in 0..times {
        let (result, pack) = make(&mut c, what).await;
        let back = &result.skill_return_items;
        assert_eq!(result.is_lucky_return, !back.is_empty(), "{what:?}");
        for (item, n) in &r.ingredients {
            let taken = (*n as f64 * (1.0 - saving) - 1e-6).ceil() as i64;
            let came: i64 = (back.iter().filter(|b| b.item_id == *item))
                .map(|b| b.num)
                .sum();
            assert!((0..=taken).contains(&came), "{what:?} {item}: {came}");
            let had = bag.get_mut(item).unwrap();
            *had += came - taken;
            assert_eq!(held_in(&pack, *item), *had, "{what:?} {item}");
        }
        let known = |b: &pb::BaseItem| r.ingredients.iter().any(|i| i.0 == b.item_id);
        assert!(back.iter().all(known), "only its ingredients: {back:?}");
        energy -= r.cost.unwrap().1;
        assert_eq!(held_in(&pack, ENERGY), energy, "none back above the cap");
        if !result.is_success {
            assert!(result.result_items.is_empty() && back.is_empty());
            sum.failed += 1;
            continue;
        }
        sum.made += 1;
        sum.returned += back.iter().map(|b| b.num).sum::<i64>();
        let given = held_in(
            &pb::PackNotice {
                items: result.result_items.clone(),
                ..Default::default()
            },
            r.result,
        );
        sum.second += i64::from(given == 2);
        assert!(
            [1, 2].contains(&given) || what == OUTFIT,
            "{what:?} {given}"
        );
    }
    sum
}

/// Skills at level 10 bring a chance of 90% to 100%: 150 without a failure would come once in
/// seven million times without them.
#[tokio::test]
async fn chance_skills_count_for_making_or_processing() {
    for (what, effect) in [(YARN, 6), (COOKED, 1), (DECORATION, 18)] {
        assert!((recipe(what).chance - 0.9).abs() < 1e-9);
        let t = tally(what, &[(effect, 10)], 0.0, 150).await;
        assert_eq!((t.made, t.failed), (150, 0), "{what:?}");
    }
    // The other kind's skill does nothing: some of 150 fail.
    for (what, effect) in [(YARN, 7), (COOKED, 0)] {
        assert!(tally(what, &[(effect, 10)], 0.0, 150).await.failed > 0);
    }
}

/// Making takes less of each ingredient, rounded up; processing takes all of it.
#[tokio::test]
async fn saving_skills_count_for_making_only() {
    for (what, effect, saving) in [
        (DISH, 4, 0.5),
        (OUTFIT, 8, 0.2),
        (BUILT, 22, 0.2),
        (DECORATION, 25, 0.2),
        (COOKED, 4, 0.0),
        (YARN, 8, 0.0),
        (CATCHER, 22, 0.0),
    ] {
        let t = tally(what, &[(effect, 10)], saving, 20).await;
        assert_eq!((t.second, t.returned), (0, 0), "{what:?}");
    }
}

/// One in five successes gives up to five of its ingredients back: at sewing always, at
/// handicraft only when it makes.
#[tokio::test]
async fn ingredients_come_back() {
    for (what, effect, comes) in [
        (YARN, 9, true),
        (OUTFIT, 9, true),
        (BUILT, 24, true),
        (CATCHER, 24, false),
    ] {
        let t = tally(what, &[(effect, 10)], 0.0, 120).await;
        assert_eq!(t.returned > 0, comes, "{what:?} {t:?}");
        assert!(t.returned <= t.made * 5, "{what:?} {t:?}");
    }
}

/// Both at once: only what was taken can come back.
#[tokio::test]
async fn what_was_saved_does_not_come_back() {
    let t = tally(OUTFIT, &[(8, 10), (9, 10)], 0.2, 120).await;
    assert!(t.returned > 0, "{t:?}");
}

#[tokio::test]
async fn a_second_dish_comes_of_dishes_only() {
    let t = tally(DISH, &[(3, 10)], 0.0, 120).await;
    assert!(t.second > 0 && t.second < t.made, "{t:?}");
    assert_eq!(tally(COOKED, &[(3, 10)], 0.0, 120).await.second, 0);
}

#[tokio::test]
async fn without_skills_a_recipe_is_as_its_table_says() {
    for what in [YARN, OUTFIT, CATCHER, BUILT, COOKED, DISH, DECORATION] {
        let t = tally(what, &[], 0.0, 20).await;
        assert_eq!((t.second, t.returned), (0, 0), "{what:?}");
    }
}

/// A success gives the skill's Energy back, no more than fits below the cap; a failure none.
/// The reply does not list it, the bag's notice has it.
#[tokio::test]
async fn energy_comes_back_up_to_the_cap() {
    for (what, effect, lv, back) in [
        (DECORATION, 26, 2, 2),
        (BUILT, 23, 10, 10),
        (CATCHER, 23, 4, 4),
        (OUTFIT, 10, 10, 10),
        (YARN, 10, 10, 10), // costs 1: only that fits
    ] {
        let r = recipe(what);
        let (srv, players) = server_with(&["a"], |db, rows| {
            db.set_level_exp(rows[0].player_id, 1, 0).unwrap();
            ready(
                db,
                rows[0].player_id,
                what,
                8,
                &learned(what.0, &[(effect, lv)]),
            );
        })
        .await;
        let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
        let mut energy = held(&frames, ENERGY);
        assert_eq!(energy, CAP);
        for _ in 0..8 {
            let (result, pack) = make(&mut c, what).await;
            energy -= r.cost.unwrap().1;
            if result.is_success {
                energy = (energy + back).min(CAP);
            }
            assert_eq!(held_in(&pack, ENERGY), energy, "{what:?}");
            assert!(!result.is_lucky_return && result.skill_return_items.is_empty());
        }
    }
}
