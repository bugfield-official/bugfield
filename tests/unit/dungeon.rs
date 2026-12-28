use bugfield::game::dungeon::stars;

#[test]
fn a_run_earns_one_star_per_timer_it_beats() {
    let timers = [300, 240, 180]; // An abyss stage's StarTimer1..3
    assert_eq!(stars(&timers, 40_015), 3, "a 40 s run: 3 stars");
    assert_eq!(stars(&timers, 180_000), 3, "on the last timer");
    assert_eq!(stars(&timers, 200_000), 2);
    assert_eq!(stars(&timers, 299_999), 1);
    assert_eq!(stars(&timers, 300_001), 0);
    assert_eq!(stars(&[], 1), 0, "a dungeon without timers");
}

mod team_spawn {
    use bugfield::gamedata::spawns::team_spawn;

    use crate::common::game_data;

    /// The abyss levels (SceneAbyss_01..04) and the Sequence Field level of dungeons 120101-120108.
    const ABYSS: [u32; 4] = [10201, 10202, 10203, 10204];
    const SEQUENCE_LEVEL: u32 = 10101;
    /// Bridges Under Verdant Shade's level (Aberrant Field 11101): a leader facing 45.2°.
    const ABERRANT_LEVEL: u32 = 10001;

    #[test]
    fn supports_stand_200_behind_the_leader_and_175_to_either_side() {
        let at = |yaw| team_spawn(((0, 50, 0), (0, yaw, 0))).map(|(pos, _)| pos);
        assert_eq!(
            at(0),
            [(0, 50, 0), (-175, 50, -200), (175, 50, -200)],
            "facing +z"
        );
        assert_eq!(
            at(9000),
            [(0, 50, 0), (-200, 50, 175), (-200, 50, -175)],
            "facing +x"
        );
        assert_eq!(
            at(18000),
            [(0, 50, 0), (175, 50, 200), (-175, 50, 200)],
            "facing -z"
        );
        assert_eq!(
            at(27000),
            [(0, 50, 0), (200, 50, -175), (200, 50, 175)],
            "facing -x"
        );
        let facing = team_spawn(((1, 2, 3), (0, 4520, 0))).map(|(_, rot)| rot);
        assert_eq!(
            facing,
            [(0, 4520, 0); 3],
            "every slot faces the leader's way"
        );
    }

    /// A team enters at its level's spawn point, the level file's 角色/出生点 (DungeonEnterRsp
    /// SceneTeam).
    #[test]
    fn teams_enter_at_the_level_files_spawn_points() {
        let data = game_data();
        let rot = (0, 27000, 0);
        for level in ABYSS {
            assert_eq!(
                data.team_spawn(level),
                Some([
                    ((784, 897, 0), rot),
                    ((984, 897, -175), rot),
                    ((984, 897, 175), rot)
                ]),
                "abyss level {level} (stages 99031901/03/04)"
            );
        }
        let s = data.team_spawn(SEQUENCE_LEVEL).unwrap();
        assert_eq!(
            (s[0], s[1].0),
            (((0, 0, -794), (0, 0, 0)), (-175, 0, -994)),
            "dungeon 120107, two-character team: the support at slot 2's spot"
        );
    }

    #[test]
    fn every_level_a_dungeon_uses_has_a_spawn_point() {
        let data = game_data();
        let missing: Vec<_> = data
            .dungeons
            .values()
            .filter(|d| data.team_spawn(d.scene_id).is_none())
            .map(|d| (d.id, d.scene_id))
            .collect();
        assert_eq!(missing, vec![], "(dungeon, level) without a spawn point");
        assert_eq!(
            data.team_spawn(ABERRANT_LEVEL).map(|s| s[0]),
            Some(((-5047, 503, 3721), (0, 4520, 0)))
        );
    }

    #[test]
    fn only_dungeon_levels_place_a_team() {
        let data = game_data();
        assert!(
            data.scene_spawn(1, false).is_some(),
            "field 1 has a spawn point"
        );
        for scene in [1, 9999, 1001] {
            assert_eq!(
                data.team_spawn(scene),
                None,
                "scene {scene} is no dungeon level"
            );
        }
        assert_eq!(data.team_spawn(999_999), None, "no such scene");
    }
}

mod aberrant_chests {
    use bugfield::gamedata::dungeons::{DungeonChest as Chest, boss_again_pool, chest_pool};

    use crate::common::game_data;

    /// Bridges Under Verdant Shade (world 1, index 01) and its level's chests.
    const FIELD: u32 = 11101;
    const RECRUIT_TICKET: u32 = 104;
    const BIG_BAGUETTE: u32 = 1_101_305;

    #[test]
    fn a_chest_id_names_its_kind() {
        let kinds = &game_data().dungeon_chests;
        assert_eq!(kinds.kind(21_110_101), Some(Chest::Boss));
        assert_eq!(
            kinds.kind(21_110_602),
            Some(Chest::Hidden),
            "the level's hidden chest"
        );
        assert_eq!(kinds.kind(211_101_103), Some(Chest::Normal(3)));
        assert_eq!(
            kinds.kind(211_101_201),
            Some(Chest::Sealed(1)),
            "inside the sealed chest"
        );
        assert_eq!(kinds.kind(101_001), None, "a field chest");
        assert_eq!(kinds.kind(3_120_107), None, "a resource stage's box");
    }

    /// Each boss chest has a pool for the first time, with a ticket, and one for every later time
    /// without; outside the Aberrant Fields there is none.
    #[test]
    fn a_boss_chest_pays_another_pool_from_the_second_time_on() {
        let data = game_data();
        assert_eq!(boss_again_pool(FIELD), Some(3_010_171));
        assert_eq!(boss_again_pool(120_107), None, "a resource stage");
        let boss = |id: &&u32| data.dungeon_chests.kind(**id) == Some(Chest::Boss);
        let mut fields = 0;
        for d in data
            .dungeons
            .values()
            .filter(|d| d.chests.iter().any(|c| boss(&c)))
        {
            let ticket = |pool: Option<u32>| {
                let items = data.items.reward_item_ids(pool.unwrap());
                assert!(!items.is_empty(), "field {}", d.id);
                items.contains(&RECRUIT_TICKET)
            };
            assert!(ticket(chest_pool(d.id, Chest::Boss)), "field {}", d.id);
            assert!(!ticket(boss_again_pool(d.id)), "field {}", d.id);
            fields += 1;
        }
        assert_eq!(fields, 75);
    }

    #[test]
    fn a_chest_pays_its_fields_pool_whatever_dungeon_its_id_names() {
        let items = &game_data().items;
        let boss = chest_pool(FIELD, Chest::Boss).unwrap();
        assert_eq!(boss, 3_010_121);
        assert!(
            items.reward_item_ids(boss).contains(&RECRUIT_TICKET),
            "one Regular pull"
        );
        assert_eq!(chest_pool(FIELD, Chest::Normal(3)), Some(3_010_153));
        assert_eq!(chest_pool(FIELD, Chest::Sealed(1)), Some(3_010_161));
        let hidden = chest_pool(FIELD, Chest::Hidden).unwrap();
        assert_eq!(hidden, 3_000_001);
        assert_eq!(
            items.reward_item_ids(hidden),
            [BIG_BAGUETTE].into(),
            "its one item"
        );
        assert_eq!(
            chest_pool(21_101, Chest::Hidden),
            Some(3_000_101),
            "world 2"
        );
        assert_eq!(
            chest_pool(51_101, Chest::Hidden),
            Some(3_000_401),
            "world 5"
        );
        assert_eq!(chest_pool(21_114, Chest::Boss), Some(3_021_421));
    }

    /// Hot Pot's fourth field (season world 1002, numbered 5 2 11 04): its pools are 3 52 04 S V,
    /// its hidden chest's 3000 + 51 04.
    #[test]
    fn a_season_worlds_field_pays_from_its_own_pools() {
        const HOT_POT: u32 = 521_104;
        let items = &game_data().items;
        assert_eq!(chest_pool(HOT_POT, Chest::Boss), Some(3_520_421));
        assert_eq!(boss_again_pool(HOT_POT), Some(3_520_471));
        assert_eq!(chest_pool(HOT_POT, Chest::Normal(5)), Some(3_520_455));
        assert_eq!(chest_pool(HOT_POT, Chest::Sealed(2)), Some(3_520_462));
        assert_eq!(chest_pool(HOT_POT, Chest::Hidden), Some(3_005_104));
        assert_eq!(items.reward_item_ids(3_005_104).len(), 1, "its one item");
        assert_eq!(
            chest_pool(511_101, Chest::Hidden),
            Some(3_005_001),
            "the Snowdome"
        );
    }

    #[test]
    fn only_aberrant_fields_and_single_digit_variants_have_pools() {
        assert_eq!(chest_pool(9_600_102, Chest::Boss), None, "an event dungeon");
        assert_eq!(chest_pool(120_107, Chest::Boss), None, "a resource stage");
        assert_eq!(chest_pool(FIELD, Chest::Normal(0)), None);
        assert_eq!(chest_pool(FIELD, Chest::Sealed(10)), None);
    }

    #[test]
    fn every_global_main_field_has_a_boss_and_a_hidden_chest_pool() {
        let data = game_data();
        let fields: Vec<u32> = (data.dungeons.values())
            .filter(|d| d.mission == 5 && (10_000..100_000).contains(&d.id))
            .map(|d| d.id)
            .collect();
        let (global, cn): (Vec<u32>, Vec<u32>) = fields.iter().partition(|&&d| d / 10_000 != 4);
        assert_eq!(
            (global.len(), cn.len()),
            (65, 20),
            "worlds 1, 2, 3, 5 and 4 (CN only)"
        );
        for d in global {
            for chest in [Chest::Boss, Chest::Hidden] {
                let pool = chest_pool(d, chest).unwrap();
                assert!(data.items.has_reward(pool), "{d} {chest:?} {pool}");
            }
        }
        for d in cn {
            assert!(
                !data.items.has_reward(chest_pool(d, Chest::Hidden).unwrap()),
                "{d}"
            );
        }
    }
}

/// Every Aberrant Field whose level was read: the main worlds' and the Snowdome's and Hot Pot's.
#[test]
fn every_chest_a_field_lists_pays_from_a_pool() {
    use bugfield::gamedata::dungeons::DungeonChest;
    let data = crate::common::game_data();
    let fields: Vec<_> = data
        .dungeons
        .values()
        .filter(|d| !d.chests.is_empty() && d.event.is_none())
        .collect();
    assert_eq!(
        fields.len(),
        75,
        "62 of the main worlds, 13 of the season worlds"
    );
    for d in fields {
        let kinds: Vec<_> = (d.chests.iter())
            .map(|&b| data.dungeon_chests.kind(b))
            .collect();
        assert_eq!(
            kinds
                .iter()
                .filter(|k| **k == Some(DungeonChest::Boss))
                .count(),
            1,
            "{}",
            d.id
        );
        assert_eq!(
            kinds
                .iter()
                .filter(|k| **k == Some(DungeonChest::Hidden))
                .count(),
            1,
            "{}",
            d.id
        );
        for (i, b) in d.chests.iter().enumerate() {
            let (_, pool) = (d.chest_pool(&data.dungeon_chests, i))
                .unwrap_or_else(|| panic!("{} chest {b}", d.id));
            assert!(
                data.items.has_reward(pool),
                "{} chest {b} pool {pool}",
                d.id
            );
        }
        assert!((2..=7).contains(&d.coins), "{} {}", d.id, d.coins);
    }
}

mod event_dungeons {
    use bugfield::gamedata::dungeons::{
        DungeonChest as Chest, Event, GINGERBREAD_HOUSE, Goal, snowman_drop,
    };

    use crate::common::game_data;

    const TICKET: u32 = 6037;
    const SANTA_HAT: u32 = 6013;
    /// The Christmas Check-in, the Gingerbread Workshop and the tree paid in Santa hats.
    const CHECK_IN: u32 = 2018;
    const WORKSHOP: u32 = 2016;
    const TREE: u32 = 40_000;

    #[test]
    fn an_event_runs_from_its_first_to_its_last_second() {
        let event = Event {
            opens: 100,
            closes: 200,
        };
        let open = [99, 100, 200, 201].map(|now| event.open_at(now));
        assert_eq!(open, [false, true, true, false]);
    }

    /// The dungeons an NPC of the plaza opens have its times; every other one is always there.
    #[test]
    fn only_dungeons_an_npc_opens_have_a_time() {
        let mut timed: Vec<u32> = (game_data().dungeons.values())
            .filter(|d| d.event.is_some())
            .map(|d| d.id)
            .collect();
        timed.sort_unstable();
        let want = [9_600_102, 9_600_105, 9_600_106, 9_600_107, 9_600_110];
        assert_eq!(timed, want);
        for d in timed {
            let event = game_data().dungeons[&d].event.unwrap();
            assert!(event.opens < event.closes, "{d}");
        }
    }

    /// The Christmas event's parts open together, the check-in for as many days as it has rewards
    /// and more; its tickets pay for about what the tree costs.
    #[test]
    fn the_christmas_event_runs_as_one() {
        let data = game_data();
        let event = data.dungeons[&GINGERBREAD_HOUSE].event.unwrap();
        let check_in = data.sign_ins.get(CHECK_IN).unwrap();
        let workshop = data.sign_ins.get(WORKSHOP).unwrap();
        let tree = &data.bless_trees.trees[&TREE];
        let days = |opens: Option<i64>, closes: Option<i64>| {
            assert_eq!(opens, Some(event.opens), "December 18, 2025");
            (closes.unwrap() + 1 - opens.unwrap()) / 86_400
        };
        assert_eq!(days(Some(event.opens), Some(event.closes)), 22);
        assert_eq!(days(check_in.opens, check_in.closes), 22);
        assert_eq!(days(workshop.opens, workshop.closes), 11);
        assert_eq!(days(tree.opens, tree.closes), 21);
        assert!(check_in.days.len() < 22, "every day of the check-in");
        let tickets: i64 = (check_in.days.values().flatten())
            .filter(|(item, _)| *item == TICKET)
            .map(|(_, n)| n)
            .sum();
        assert_eq!(tickets, 10);
        assert!(tree.boxes.values().all(|b| b.cost.0 == SANTA_HAT));
        let price: i64 = tree.boxes.values().map(|b| b.cost.1).sum();
        assert_eq!(price, 105, "ten tickets pay 70 to 150");
    }

    #[test]
    fn the_gingerbread_houses_chests_pay_by_their_kind() {
        let data = game_data();
        let d = &data.dungeons[&GINGERBREAD_HOUSE];
        let paid: Vec<_> = (0..d.chests.len())
            .map(|i| d.chest_pool(&data.dungeon_chests, i).unwrap())
            .collect();
        let want = [
            (Chest::Sealed(1), 5_040_504),
            (Chest::Sealed(2), 5_040_504),
            (Chest::Normal(3), 5_040_505),
            (Chest::Normal(4), 5_040_505),
            (Chest::Normal(5), 5_040_505),
            (Chest::Normal(6), 5_040_505),
            (Chest::Normal(7), 5_040_505),
            (Chest::Hidden, 5_040_506),
            (Chest::Ticket, 5_040_507),
        ];
        assert_eq!(paid, want);
        assert_eq!(d.chest_pool(&data.dungeon_chests, 9), None, "no chest 9");
        for (chest, pool) in paid {
            assert!(data.items.has_reward(pool), "{chest:?} {pool}");
        }
        assert_eq!(d.cost, Some((TICKET, 1)));
        assert_eq!(d.reward_id, Some(5_040_508), "for its objectives");
    }

    /// Every reward pool of the event is used once: by a kind of chest, by a snowman's drop, or
    /// by the objectives.
    #[test]
    fn a_snowman_drops_gold_a_hat_or_a_snowball() {
        let drops = [1101, 1102, 1103, 1104, 1105].map(snowman_drop);
        let want = [
            None,
            Some(5_040_501),
            Some(5_040_502),
            Some(5_040_503),
            None,
        ];
        assert_eq!(drops, want);
        let items = &game_data().items;
        let given = drops
            .into_iter()
            .flatten()
            .map(|p| items.reward_item_ids(p));
        let want = [101, SANTA_HAT, 5_054_003].map(|item| [item].into());
        assert!(given.eq(want));
        assert!(game_data().new_player.play_reward(1102).is_none());
    }

    #[test]
    fn its_objectives_are_the_levels_chests_and_stars() {
        let d = &game_data().dungeons[&GINGERBREAD_HOUSE];
        let goals: Vec<_> = d.objectives.iter().map(|o| (o.goal, o.target)).collect();
        let want = [
            (Goal::KillTagged(3), 1),
            (Goal::OpenChests, 7),
            (Goal::Kill(1202), 4),
            (Goal::Stars, 7),
        ];
        assert_eq!(goals, want);
        assert_eq!(d.coins, 7);
    }
}

#[test]
fn open_and_sealed_chests_pay_their_kinds_pools_in_variant_order() {
    use bugfield::gamedata::dungeons::DungeonChest as Chest;
    let data = crate::common::game_data();
    let pools = |field: u32| -> Vec<(Chest, u32)> {
        let d = &data.dungeons[&field];
        (0..d.chests.len())
            .map(|i| d.chest_pool(&data.dungeon_chests, i).unwrap())
            .collect()
    };
    // Dream City: open chests 1, 3, 4 pay 3051051-53; sealed 1, 3 pay 3051061-62.
    let dream_city = pools(51_110);
    assert_eq!(dream_city[0], (Chest::Normal(1), 3_051_051));
    assert_eq!(dream_city[1], (Chest::Normal(3), 3_051_052));
    assert_eq!(dream_city[2], (Chest::Normal(4), 3_051_053));
    assert_eq!(dream_city[4], (Chest::Sealed(3), 3_051_062));
    // A field whose variants run 1, 2, ...: variant = pool, in any listing order.
    let field = pools(11_114);
    assert_eq!(
        field[1],
        (Chest::Sealed(2), 3_011_462),
        "listed before sealed 1"
    );
    assert_eq!(field[2], (Chest::Sealed(1), 3_011_461));
    assert_eq!(
        data.dungeons[&11_101].chest_pool(&data.dungeon_chests, 99),
        None,
        "no chest 99"
    );
}

/// Bridges Under Verdant Shade (11101): its four objectives in table order.
#[test]
fn a_fields_objectives_come_from_its_dungeon_quest() {
    use bugfield::gamedata::dungeons::{Goal, Objective};
    let data = crate::common::game_data();
    let o = |id, goal, target| Objective { id, goal, target };
    assert_eq!(
        data.dungeons[&11_101].objectives,
        [
            o(20_101_011, Goal::KillTagged(3), 1), // "Quest: Boss"
            o(20_101_012, Goal::OpenChests, 5),    // "Search for Non-BOSS Chests"
            o(20_101_013, Goal::Kill(1014), 4),    // "Subjugation: SpikedPufferfish"
            o(20_101_014, Goal::Stars, 4),         // "Find the Yellow Stars"
        ]
    );
    for id in [120_101, 99_031_901, 9_600_101, 100] {
        assert!(data.dungeons[&id].objectives.is_empty(), "{id}");
    }
}

/// Every main-world field (worlds 1-3 and 5) has one objective of each goal, with a reward for
/// completing them; where its level was read, the chest objective is its chests in the open and
/// sealed, the star objective its Yellow Stars; the monsters counted are in the Monster table.
#[test]
fn every_main_field_has_one_objective_of_each_goal() {
    use bugfield::gamedata::dungeons::{DungeonChest, Goal};
    use bugfield::proto::pb::EMonsterTag;
    let data = crate::common::game_data();
    let fields: Vec<_> = (data.dungeons.values())
        .filter(|d| d.reward_id.is_some() && !d.objectives.is_empty())
        .filter(|d| [1, 2, 3, 5].contains(&(d.id / 10_000)))
        .collect();
    assert_eq!(fields.len(), 65);
    let mut read = 0;
    for d in fields {
        let goals: Vec<Goal> = d.objectives.iter().map(|o| o.goal).collect();
        let tagged = goals
            .iter()
            .filter(|g| matches!(g, Goal::KillTagged(_)))
            .count();
        let killed: Vec<u32> = (goals.iter())
            .filter_map(|g| match g {
                Goal::Kill(m) => Some(*m),
                _ => None,
            })
            .collect();
        assert_eq!((tagged, killed.len()), (1, 1), "{}: {goals:?}", d.id);
        assert!(data.monsters.tag(killed[0]).is_some(), "{}", d.id);
        let target = |goal| d.objectives.iter().find(|o| o.goal == goal).unwrap().target;
        assert!(d.objectives.iter().all(|o| o.target > 0));
        if d.chests.is_empty() {
            continue;
        }
        read += 1;
        let chests = (d.chests.iter())
            .filter_map(|&b| data.dungeon_chests.kind(b))
            .filter(|k| matches!(k, DungeonChest::Normal(_) | DungeonChest::Sealed(_)))
            .count();
        assert_eq!(target(Goal::OpenChests), chests as u32, "{}", d.id);
        assert_eq!(target(Goal::Stars), d.coins, "{}", d.id);
    }
    assert_eq!(read, 62, "the fields whose level was read");
    assert!(
        (data.dungeons.values())
            .flat_map(|d| &d.objectives)
            .any(|o| o.goal == Goal::KillTagged(EMonsterTag::Boss as u32))
    );
}

#[test]
fn monsters_are_known_by_their_tag() {
    use bugfield::proto::pb::EMonsterTag as Tag;
    let monsters = &crate::common::game_data().monsters;
    assert_eq!(
        monsters.tag(1014),
        Some(Tag::Normal as u32),
        "SpikedPufferfish"
    );
    assert_eq!(monsters.tag(1010), Some(Tag::Boss as u32));
    assert_eq!(monsters.tag(12_345), None);
}
