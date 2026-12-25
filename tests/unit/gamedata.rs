use bugfield::gamedata::{GATHER_SYSTEM, PLAZA, SceneKind};
use bugfield::proto::pb::EBagItemTag;

use crate::common::game_data;

/// Every food in the bag's food tab gives a buff when eaten (Cooking.json CookAffect), so
/// eating one is answered once, with its buff.
#[test]
fn every_food_has_its_buff() {
    let data = game_data();
    let foods = data.items.of_tag(EBagItemTag::Food as i32);
    assert!(foods.len() >= 70, "{} foods", foods.len());
    for item in &foods {
        assert!(
            data.foods.buff(item.id).is_some(),
            "food {} has no buff",
            item.id
        );
    }
}

/// Collection levels as SceneData shows them: (type, scene, items found) -> (level, exp).
#[test]
fn collection_levels_follow_the_tables() {
    let levels = &game_data().collection_levels;
    for (kind, scene, found, want) in [
        (8, 2, 571, (44, 7)),     // Crystals, Behaim Regular
        (8, 1001, 144, (11, 45)), // Crystals past the last level keep counting exp
        (8, 3, 264, (21, 44)),
        (8, 1002, 510, (31, 0)),
        (8, 5, 277, (32, 0)),
        (8, 100, 2, (3, 0)),    // The tutorial field's two
        (8, 1, 64, (10, 7)),    // Garden Day
        (7, 1001, 12, (2, 2)),  // Photos: 10 exp a level
        (4, 1003, 22, (1, 22)), // A scene without a curve
        (2, 100, 3, (4, 0)),    // Collectibles
        (6, 9999, 10, (10, 1)), // Archives
        (8, 1, 0, (1, 0)),
    ] {
        assert_eq!(
            levels.level(kind, scene, found),
            want,
            "type {kind} scene {scene} found {found}"
        );
    }
}

#[test]
fn tables_load_with_the_rules_they_feed() {
    let d = game_data();
    assert!(d.enterable(PLAZA) && d.enterable(1));
    let dungeon = d
        .scenes
        .values()
        .find(|s| s.kind == SceneKind::Dungeon)
        .unwrap();
    assert!(
        !d.enterable(dungeon.id),
        "dungeons are entered with DungeonEnter"
    );
    assert_eq!(d.dungeons[&120107].max_chars, 3);
    assert!(d.dungeons.values().any(|x| x.max_chars == 1));
    assert_eq!(d.weapon_system[&1001000], GATHER_SYSTEM);
    assert!(!d.areas[&2].is_empty());
}

#[test]
fn action_rules_come_from_the_expression_table() {
    let a = &game_data().actions;
    assert_eq!(a.learn_window_s, 10, "GlobalConfig ExpressionLearningTimer");
    let learnable = a.rule(3010).expect("an emote");
    assert!(learnable.learnable && learnable.achieve.is_some() && !learnable.free());
    for anyones in [1002, 1110, 1160] {
        let r = a.rule(anyones).expect("an emote");
        assert!(
            r.free() && !r.learnable,
            "{anyones}: IsStudy without an achievement"
        );
    }
    let campfire = a.rule(1050).expect("an emote");
    assert_eq!(campfire.need_item, Some((2050, 1)));
    assert!(a.rule(1010).is_none(), "the phone is no emote");
    // The 10 paired ones (their partner accepts) and the 17 IsStudy-only emotes; 8 groups
    // without an action are not actions.
    assert_eq!(a.rules.values().filter(|r| r.free()).count(), 27);
}

/// A scenic spot's flag is its number in its scene, scene x 10000 + n (the Garden's
/// 10001-10004, dungeon 1001's 10010001-10010003): every spot of a field and of a dungeon
/// scene, none for a scene without spots.
#[test]
fn scenic_flags_are_each_spots_number_in_its_scene() {
    let scenic = &game_data().scenic;
    let range = |scene: u32, n: u32| (1..=n).map(|i| scene * 10_000 + i).collect::<Vec<_>>();
    for (scene, want) in [
        (1, range(1, 4)), // Garden Day
        (2, range(2, 8)), // Behaim Regular
        (3, range(3, 4)),
        (4, range(4, 8)),
        (5, range(5, 6)),
        (1001, range(1001, 3)), // Dungeon scenes: 1001001.. -> 10010001..
        (1002, range(1002, 6)),
        (1003, range(1003, 3)),
        (PLAZA, vec![]),
        (100, vec![]), // The tutorial field
        (0, vec![]),
    ] {
        assert_eq!(scenic.flags(scene), want.as_slice(), "scene {scene}");
    }
}

/// PlayerUnlock: each feature's unlock item by its EUnlockFunctionType, e.g. the Game Hall's
/// (TeamGamePlayer, 44) is item 100000043; a feature the table lacks has none.
#[test]
fn features_are_opened_by_their_unlock_items() {
    use bugfield::proto::pb::EUnlockFunctionType as F;
    let items = &game_data().items;
    assert_eq!(items.unlock_item(F::TeamGamePlayer), Some(100_000_043));
    assert_eq!(
        items.unlocks.len(),
        items
            .unlocks
            .values()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        "one item per feature"
    );
    assert!(
        items.unlocks.values().all(|i| items.item(*i).is_some()),
        "every unlock item is an item"
    );
    assert_eq!(items.unlock_item(F::None), None, "no row for None");
}

/// World levels 1-5 each open at a player level (25, 30 ... 45) and their breakthrough battle
/// (dungeons 950001-950005, which exist), placed in the fields by quests 900101-900105 (flags
/// 15401-15405); level 0 needs nothing; there is no level 6.
#[test]
fn each_world_level_needs_a_player_level_and_its_battle() {
    use bugfield::gamedata::quests::kind;
    let data = game_data();
    let levels = &data.world_levels;
    assert_eq!(levels.goals(0), Some(&[][..]));
    assert_eq!(levels.get(0).unwrap().battle_quest, None);
    assert_eq!(levels.goals(6), None);
    for level in 1..=5u32 {
        let l = levels.get(level).unwrap();
        assert_eq!(l.player_level(), Some(20 + 5 * level));
        let quest = l.battle_quest.expect("a battle quest");
        assert_eq!(quest, 900_100 + level);
        let flags: Vec<u32> = (data.quests.quest(quest).unwrap().sets.iter())
            .flat_map(|s| s.flags.iter().map(|(_, f)| f.id))
            .collect();
        assert_eq!(flags, [15_400 + level], "world level {level}'s flag");
    }
    for level in 1..=5u32 {
        let goals = levels.goals(level).expect("a world level");
        let mut got: Vec<(u32, Vec<u32>, u32)> = (goals.iter())
            .map(|g| (g.kind, g.params.clone(), g.count))
            .collect();
        got.sort_unstable();
        let battle = 950_000 + level;
        assert_eq!(
            got,
            [
                (kind::DUNGEON_PASS, vec![battle], 1),
                (kind::PLAYER_LV, vec![], 20 + 5 * level),
            ],
            "world level {level}"
        );
        assert!(data.dungeons.contains_key(&battle), "dungeon {battle}");
    }
    assert_eq!(levels.all_goals().count(), 10);
}

/// Each kind of monster has a drop list of its own for every world level: what its groups hold.
#[test]
fn each_kind_of_monster_has_its_drop_list_at_every_world_level() {
    use EBagItemTag::{Armor, Material, Weapon};
    use bugfield::game::kill_drops::pool;
    use bugfield::proto::pb::EMonsterTag;
    let data = game_data();
    let items = &data.items;
    let crescent = items.tag(1101).unwrap();
    for world in 0..=5 {
        let kinds = |kind: EMonsterTag| -> Vec<i32> {
            (items.pool_groups(pool(kind), world).iter())
                .map(|&g| {
                    let tags: std::collections::BTreeSet<i32> = (items.group_items(g, 50).iter())
                        .map(|i| items.tag(i.item_id).unwrap())
                        .collect();
                    assert_eq!(tags.len(), 1, "group {g} holds one kind");
                    tags.into_iter().next().unwrap()
                })
                .collect()
        };
        let [w, a, m] = [Weapon, Armor, Material].map(|t| t as i32);
        assert_eq!(kinds(EMonsterTag::Normal), [w, a, m], "{world}");
        assert_eq!(kinds(EMonsterTag::Elite), [w, a, a, m, crescent], "{world}");
        assert_eq!(
            kinds(EMonsterTag::Boss),
            [w, w, w, a, a, a, a, m],
            "{world}"
        );
    }
    assert_eq!(pool(EMonsterTag::Special), pool(EMonsterTag::Normal));
    let of_kind = |kind| data.monsters.tag(kind);
    assert_eq!([1009, 1203, 1010].map(of_kind), [Some(1), Some(2), Some(3)]);
}

/// The stars a poster can have are those the table lists an effect for.
#[test]
fn a_posters_most_stars() {
    let posters = &game_data().posters;
    assert_eq!(posters.max_star(10_010), 5);
    assert_eq!(posters.max_star(10_020), 1);
    assert_eq!(posters.max_star(12_200), 0, "no effect listed");
    assert_eq!(posters.max_star(1), 0, "no poster");
}

/// The abyss opens stage by stage: each names the one before it, in the permanent season and in
/// every dated one, whose first stage waits for the permanent season's last.
#[test]
fn every_abyss_stage_follows_the_one_before() {
    let data = game_data();
    let permanent = (data.abyss.seasons.values())
        .find(|s| s.start.is_none())
        .unwrap();
    assert_eq!((permanent.stages.len(), permanent.unlock), (12, None));
    let last = permanent.stages.last().map(|s| s.dungeon);
    assert_eq!(data.abyss.seasons.len(), 49);
    for season in data.abyss.seasons.values() {
        let mut before = None;
        for stage in &season.stages {
            let previous = data.dungeons[&stage.dungeon].previous;
            assert_eq!(
                previous, before,
                "season {}, stage {}",
                season.id, stage.dungeon
            );
            before = Some(stage.dungeon);
        }
        if season.id != permanent.id {
            assert_eq!(season.unlock, last, "season {}", season.id);
            let challenges: Vec<bool> = season.stages.iter().map(|s| s.challenge).collect();
            assert_eq!(
                challenges,
                [false, false, false, true],
                "season {}",
                season.id
            );
        }
    }
}
