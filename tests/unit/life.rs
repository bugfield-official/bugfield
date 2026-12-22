//! Life skill tables: every skill read the same way from its own column names.

use bugfield::game::life::Event;
use bugfield::game::scene::is_day;
use bugfield::gamedata::life::{Condition, Quest};
use bugfield::proto::pb::LifeType;

use crate::common::game_data;

#[test]
fn every_life_skill_has_levels_recipes_and_skills() {
    let life = &game_data().life;
    for t in [
        LifeType::Cooking,
        LifeType::Fishing,
        LifeType::Making,
        LifeType::Handicraft,
        LifeType::Sewing,
        LifeType::Gathering,
    ] {
        let s = life.skill(t).expect("a skill");
        assert!(
            !s.levels.is_empty() && !s.recipes.is_empty() && !s.skills.is_empty(),
            "{t:?}"
        );
    }
    let gathering = life.skill(LifeType::Gathering).unwrap();
    assert_eq!(gathering.max_level(), 1, "LifeMaxLv at level 1");
    assert_eq!(life.skill(LifeType::Cooking).unwrap().max_level(), 10);
}

#[test]
fn cooking_level_quests_recipes_and_skills_as_the_tables_say() {
    let life = &game_data().life;
    let cooking = life.skill(LifeType::Cooking).unwrap();
    let two = cooking.level(2).unwrap();
    assert_eq!((two.need, two.cost), (10_000, Some((101, 2000))));
    assert_eq!(
        two.quests[0],
        Quest {
            condition: 100_110_201,
            proficiency: 200,
            limit: 15
        },
        "cook successfully: 200 a time, 15 times"
    );
    let vinegar = &cooking.recipes[&5_012_001];
    assert_eq!(
        (
            vinegar.level,
            vinegar.cost,
            vinegar.ingredients.clone(),
            vinegar.result
        ),
        (1, Some((11, 3)), vec![(5_011_004, 2)], 5_012_001)
    );
    assert_eq!(vinegar.handbook[0], (150_120_011, 10_110));
    let first_skill = &cooking.skills[&30_100][1];
    assert_eq!(
        (
            first_skill.level,
            first_skill.need_level,
            first_skill.study_s,
            first_skill.cost
        ),
        (2, 2, 3600, Some((101, 2000)))
    );
    assert_eq!(
        life.conditions[&100_110_101],
        Condition {
            kind: 22,
            param: None,
            count: 1
        },
        "Cook Successfully 1 Times"
    );
    assert_eq!(
        life.conditions[&150_120_011],
        Condition {
            kind: 20,
            param: Some(5_012_001),
            count: 5
        },
        "Process Vinegar 5 times"
    );
}

#[test]
fn the_other_skills_read_their_own_columns() {
    let life = &game_data().life;
    let making = &life.skill(LifeType::Making).unwrap().recipes[&5_041_001];
    assert_eq!(making.ingredients, [(20_300_002, 9)]);
    let fishing = life.skill(LifeType::Fishing).unwrap();
    assert_eq!(
        fishing.level(1).unwrap().cost,
        Some((101, 1000)),
        "fishing's level up costs UpLevelNeedItemID, not a cast's NeedItemID"
    );
    assert_eq!(
        fishing.recipes[&5_022_001].level, 1,
        "FishingInfo NeedLevel"
    );
    let sewing = &life.skill(LifeType::Sewing).unwrap().recipes[&5_032_001];
    assert_eq!(
        (sewing.ingredients.clone(), sewing.chance),
        (vec![(5_031_001, 3)], 0.9)
    );
    let gather = &life.skill(LifeType::Gathering).unwrap().recipes[&20_200_001];
    assert_eq!(
        (gather.result, gather.handbook[0].0),
        (20_200_001, 122_000_011)
    );
}

#[test]
fn recipes_open_with_their_item_and_their_event_dates() {
    let cooking = game_data().life.skill(LifeType::Cooking).unwrap();
    let carp = &cooking.recipes[&5_013_002];
    assert_eq!(
        carp.needs,
        Some(5_023_002),
        "Grilled Grass Carp opens with a Grass Carp"
    );
    assert!(carp.open_at(bugfield::log::unix_now()), "no dates: always");
    let event = &cooking.recipes[&6053];
    let (opens, closes) = (event.opens.unwrap(), event.closes.unwrap());
    assert!(event.open_at(opens) && event.open_at(closes));
    assert!(!event.open_at(opens - 1) && !event.open_at(closes + 1));
}

#[test]
fn gathering_rewards_and_each_scenes_allowance() {
    let g = &game_data().gathering;
    let stone = &g.rewards[&300_000_101];
    assert_eq!(stone.kind, 2, "Gather NewGatherType: mining hammer");
    assert_eq!(stone.plain, [(20_300_001, 1), (20_300_002, 1)]);
    assert_eq!(stone.lucky, [(20_300_001, 3), (20_300_002, 3)]);
    assert_eq!(g.rewards[&100_100_021].kind, 0, "flowers: no NewGatherType");
    assert_eq!(g.allowance(9999).unwrap()[1], (100, 100), "plaza wood");
    assert_eq!(
        g.allowance(10301).unwrap()[1],
        (200, 0),
        "Rota scenes: no lucky column"
    );
}

#[test]
fn skill_levels_cost_their_items_besides_gold() {
    let making = game_data().life.skill(LifeType::Making).unwrap();
    let two = &making.skills[&34_100][1];
    assert_eq!((two.level, two.cost), (2, Some((101, 2000))));
    assert_eq!(two.items, [(5_000_010, 3)], "MakeNeedItem");
    let fishing = game_data().life.skill(LifeType::Fishing).unwrap();
    assert_eq!(
        fishing.skills[&30_100][1].items,
        [(5_000_001, 3)],
        "FishingNeedItem"
    );
    assert!(
        making.skills[&34_100][0].items.is_empty(),
        "level 1: gold only"
    );
}

#[test]
fn every_skill_level_but_gatherings_gives_its_stat_item() {
    // LifeSkillRewards.json, from the levels' texts: Make 34300 is DEF +5 a level (level 3:
    // 130100205 Defense +5); cooking and fishing share skill ids.
    let life = &game_data().life;
    let gives = |t, skill: u32, level: u32| {
        life.skill(t).unwrap().skills[&skill]
            .iter()
            .find(|l| l.level == level)
            .unwrap()
            .gives
            .clone()
    };
    assert_eq!(gives(LifeType::Making, 34_300, 3), [(130_100_205, 1)]);
    assert_eq!(
        gives(LifeType::Cooking, 30_100, 1),
        [(130_100_105, 1)],
        "ATK +5"
    );
    assert_eq!(
        gives(LifeType::Fishing, 30_200, 1),
        [(130_100_310, 1)],
        "HP +10"
    );
    for t in [
        LifeType::Cooking,
        LifeType::Fishing,
        LifeType::Making,
        LifeType::Handicraft,
        LifeType::Sewing,
    ] {
        let s = life.skill(t).unwrap();
        assert!(
            s.skills.values().flatten().all(|l| l.gives.len() == 1),
            "{t:?}: every level gives one item"
        );
    }
    let gathering = life.skill(LifeType::Gathering).unwrap();
    assert!(
        gathering
            .skills
            .values()
            .flatten()
            .all(|l| l.gives.is_empty())
    );
}

/// Day is from 6:00 to 17:59 on the game's clock.
#[test]
fn day_and_night() {
    let at = |hour: u32, minute: u32, second: u32| is_day(hour * 3600 + minute * 60 + second);
    assert!(at(6, 0, 0) && at(12, 0, 0) && at(17, 59, 59));
    assert!(!at(5, 59, 59) && !at(18, 0, 0) && !at(23, 59, 59) && !at(0, 0, 0));
}

/// A cast counts for its time of day alone, a catch for its size class alone.
#[test]
fn casts_and_catches_count_for_their_own_goals() {
    let life = &game_data().life;
    let goals = [
        100_210_402,
        100_210_501,
        100_210_701,
        100_210_702,
        100_210_901,
    ];
    let counts =
        |event: Event| goals.map(|id| event.counts(LifeType::Fishing, &life.conditions[&id]));
    let only = |place: usize| std::array::from_fn(|i| i == place);
    assert_eq!(counts(Event::Cast { day: true }), only(0));
    assert_eq!(counts(Event::Cast { day: false }), only(1));
    assert_eq!(counts(Event::CaughtSize(1)), only(2));
    assert_eq!(counts(Event::CaughtSize(2)), only(3));
    assert_eq!(counts(Event::CaughtSize(3)), only(4));
    assert_eq!(counts(Event::CaughtSize(0)), [false; 5]);
    assert_eq!(counts(Event::Failed), [false; 5]);
}

/// Every fishing level can be left by its goals: each is of a kind that counts, and together
/// they pay what the next level takes.
#[test]
fn every_fishing_level_can_be_reached() {
    let data = game_data();
    let skill = data.life.skill(LifeType::Fishing).unwrap();
    let fish: Vec<u32> = data.fishing.fish.iter().map(|f| f.id).collect();
    for level in 1..10 {
        let row = skill.level(level).unwrap();
        let mut offered = 0;
        for goal in &row.quests {
            let c = &data.life.conditions[&goal.condition];
            let known = match c.kind {
                26 | 27 | 29 | 30 | 31 => true,
                28 => c.param.is_some_and(|id| fish.contains(&id)),
                _ => false,
            };
            assert!(
                known,
                "level {level}: goal {} of kind {}",
                goal.condition, c.kind
            );
            offered += goal.proficiency * goal.limit;
        }
        assert!(offered >= 10_000, "level {level} offers {offered}");
    }
}
