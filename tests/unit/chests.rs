//! What a chest gives (gamedata::chests): a field chest's gold by player level, world level and
//! chest drop rate, how often each other thing comes with it, and the gold module that is certain.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use bugfield::gamedata::chests::{self, DROP_BOX, Found, Opener};
use bugfield::proto::pb;

use crate::common::game_data;

/// Scene 1's first field chest pool (its gold group is every field chest's).
const FIELD_POOL: u32 = 1_012_010;

/// A pool of every world level; the event map's is the one most chests were seen of.
const HOT_POT: u32 = 1_522_010;
const DRINKS: [u32; 3] = [190, 191, 192];

fn opener(level: u32, world_level: u32, rate: u32) -> Opener {
    Opener {
        level,
        world_level,
        rate,
        since_gold: 0,
    }
}

fn open(pool: u32, opener: Opener) -> Found {
    chests::roll(&game_data().items, pool, opener, |_| true, &|_| true)
}

fn gold_at(level: u32, world_level: u32, rate: u32) -> i64 {
    let got = open(FIELD_POOL, opener(level, world_level, rate)).items;
    got.iter().find(|(id, _)| *id == 101).map_or(0, |(_, n)| *n)
}

fn gold(level: u32, world_level: u32) -> i64 {
    gold_at(level, world_level, 100)
}

#[test]
fn field_chest_gold_follows_player_and_world_level() {
    let cases = [
        (1, 0, 10),  // Levels 1-10
        (12, 0, 20), // 11-15
        (18, 0, 30), // 16-20
        (30, 0, 40), // 21+
        (45, 1, 50), // World level 1: 25% more
        (50, 2, 60),
        (60, 3, 70),
        (70, 4, 80),
        (50, 5, 90), // World level 5: 125% more
    ];
    for (level, world, want) in cases {
        assert_eq!(gold(level, world), want, "level {level}, world {world}");
    }
}

/// Times the chest drop rate, rounded down: what chests of three world levels gave.
#[test]
fn field_chest_gold_falls_with_the_drop_rate() {
    for (world, rates) in [
        (0, vec![(100, 40), (91, 36), (53, 21), (17, 6), (10, 4)]),
        (1, vec![(99, 49), (85, 42), (46, 23), (19, 9), (10, 5)]),
        (
            5,
            vec![(99, 89), (91, 81), (90, 81), (59, 53), (11, 9), (10, 9)],
        ),
    ] {
        for (rate, want) in rates {
            assert_eq!(gold_at(50, world, rate), want, "{rate}% at {world}");
        }
    }
    assert_eq!(gold_at(1, 0, 10), 1, "the least there is");
}

/// How many modules, kinds of material, weapons and kinds of drink a chest held.
fn counts(found: &Found) -> [usize; 4] {
    let items = &game_data().items;
    let of = |tags: &[pb::EBagItemTag]| {
        let tag = |id| items.tag(id).unwrap();
        (found.items.iter())
            .filter(|(id, _)| tags.iter().any(|t| *t as i32 == tag(*id)))
            .count()
    };
    use pb::EBagItemTag as Tag;
    [
        of(&[Tag::Armor]),
        of(&[Tag::Material]),
        of(&[Tag::Weapon]),
        of(&[Tag::ExpBook]),
    ]
}

/// The shares of chests with 0, 1, 2 and 3 of each kind.
fn shares(pool: u32, opener: Opener) -> [[f64; 4]; 4] {
    const CHESTS: usize = 60_000;
    let mut seen = [[0; 4]; 4];
    for _ in 0..CHESTS {
        for (kind, n) in counts(&open(pool, opener)).into_iter().enumerate() {
            seen[kind][n] += 1;
        }
    }
    seen.map(|kind| kind.map(|n: usize| n as f64 / CHESTS as f64))
}

/// Within 1.2 in 100: more than five times the spread of so many chests.
fn close(got: [f64; 4], want: [f64; 4], what: &str) {
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 0.012, "{what}: {got:?}, not {want:?}");
    }
}

/// Each group on its own: two for modules (86%, 18%), three for materials (70%, 35%, 10%; two of
/// one kind add up), one for a weapon (3%) and for energy drinks (21%). The drop rate takes its
/// share of every chance.
#[test]
fn a_field_chests_groups_come_on_their_own_as_often_as_the_drop_rate_says() {
    let none = [1.0, 0.0, 0.0, 0.0];
    for rate in [100, 50, 10] {
        let f = f64::from(rate) / 100.0;
        let [modules, _, weapons, drinks] = shares(HOT_POT, opener(50, 5, rate));
        let (a, b) = (0.86 * f, 0.18 * f);
        let two = [(1.0 - a) * (1.0 - b), a + b - 2.0 * a * b, a * b, 0.0];
        close(modules, two, &format!("modules at {rate}%"));
        close(weapons, [1.0 - 0.03 * f, 0.03 * f, 0.0, 0.0], "weapons");
        close(drinks, [1.0 - 0.21 * f, 0.21 * f, 0.0, 0.0], "drinks");
    }
    let [_, materials, _, _] = shares(HOT_POT, opener(50, 1, 100));
    let nothing = 0.30 * 0.65 * 0.90;
    assert!((materials[0] - nothing).abs() < 0.012, "{materials:?}");
    let mean: f64 = (0..4).map(|n| n as f64 * materials[n]).sum();
    assert!((1.09..1.15).contains(&mean), "{mean}: 1.15 less the equal");
    for world_level in [0, 1] {
        let [_, _, _, drinks] = shares(HOT_POT, opener(50, world_level, 100));
        assert_eq!(drinks, none, "no drinks at {world_level}");
    }
}

/// Every field chest there is, at every world level: each of its groups has a chance.
#[test]
fn every_field_chests_groups_have_a_chance() {
    let data = game_data();
    let mut pools = HashSet::new();
    for scene in [1, 2, 3, 4, 5, 6, 1001, 1002] {
        for chest in data.chests.of_scene(scene) {
            if !chests::is_big(chest.box_id) {
                pools.extend(chests::pools(&data.items, chest.box_id, scene));
            }
        }
        pools.extend(chests::pools(&data.items, DROP_BOX, scene));
    }
    assert!(pools.len() > 38, "{}", pools.len());
    for pool in pools {
        for world_level in 0..=6 {
            let chances = chests::chances(&data.items, pool, world_level);
            let unknown: Vec<_> = chances.iter().filter(|(_, c)| c.is_none()).collect();
            assert!(unknown.is_empty(), "{pool} at {world_level}: {unknown:?}");
            assert_eq!(chances.len(), 7, "{pool}");
        }
    }
}

/// The energy drinks many chests gave: (item, most of it at once).
fn drinks(level: u32, world_level: u32) -> BTreeMap<u32, (i64, i64)> {
    let mut seen = BTreeMap::new();
    for _ in 0..4_000 {
        let found = open(HOT_POT, opener(level, world_level, 100));
        for (id, n) in found.items {
            if DRINKS.contains(&id) {
                let (least, most) = seen.entry(id).or_insert((n, n));
                (*least, *most) = (n.min(*least), n.max(*most));
            }
        }
    }
    seen
}

/// Small ones by the first player levels, the larger ones a step a world level from 2 on.
#[test]
fn energy_drinks_grow_with_the_level() {
    let [small, medium, large] = DRINKS;
    for (level, world_level, want) in [
        (3, 0, vec![(small, (1, 2))]),
        (13, 0, vec![(small, (1, 3))]),
        (30, 1, vec![(small, (2, 5))]),
        (31, 0, vec![]),
        (50, 1, vec![]),
        (50, 2, vec![(medium, (1, 2))]),
        (50, 3, vec![(medium, (1, 3))]),
        (50, 4, vec![(medium, (2, 3))]),
        (50, 5, vec![(large, (1, 2))]),
        (50, 6, vec![(large, (1, 3))]),
        (50, 9, vec![(large, (1, 3))]),
        (25, 2, vec![(medium, (1, 2))]),
    ] {
        let want: BTreeMap<_, _> = want.into_iter().collect();
        assert_eq!(drinks(level, world_level), want, "{level}, {world_level}");
    }
}

/// 1 to 3 of a kind, more when a kind comes twice; Jar (3005) and alcohol (3006) half as often as
/// the other eight.
#[test]
fn materials_come_by_one_to_three_and_two_kinds_are_rarer() {
    let items = &game_data().items;
    let (mut often, mut most) = (BTreeMap::<u32, u32>::new(), 0);
    for _ in 0..60_000 {
        let found = open(HOT_POT, opener(50, 0, 100)).items;
        let ids: HashSet<u32> = found.iter().map(|(id, _)| *id).collect();
        for (id, n) in found {
            if items.tag(id) == Some(pb::EBagItemTag::Material as i32) {
                *often.entry(id).or_default() += 1;
                assert!((1..=9).contains(&n));
                most = n.max(most);
            }
        }
        assert!(ids.len() <= 1 + 2 + 3 + 1, "each kind of material once");
    }
    assert!(most > 3, "equal ones add up");
    assert_eq!(often.len(), 10);
    let common = f64::from(
        often
            .iter()
            .filter(|(id, _)| **id != 3005 && **id != 3006)
            .map(|(_, n)| n)
            .sum::<u32>(),
    ) / 8.0;
    for rare in [3005, 3006] {
        let share = f64::from(often[&rare]) / common;
        assert!((0.45..0.57).contains(&share), "{rare}: {share}");
    }
}

/// The rarity of every module many chests gave a player, one chest after another.
fn modules(chests: usize, mut opener: Opener) -> Vec<u32> {
    let items = &game_data().items;
    let mut out = vec![];
    for _ in 0..chests {
        let found = open(HOT_POT, opener);
        opener.since_gold = found.since_gold;
        let is_module = |id| items.tag(id) == Some(pb::EBagItemTag::Armor as i32);
        let its = found.items.into_iter().filter(|(id, _)| is_module(*id));
        out.extend(its.map(|(id, n)| {
            assert_eq!(n, 1);
            items.quality(id)
        }));
    }
    out
}

/// The tenth module since the last gold one is gold, over chests and within one; until then one
/// in ten is.
#[test]
fn the_tenth_module_without_gold_is_gold() {
    const GOLD: u32 = 4;
    let rarities = modules(60_000, opener(50, 5, 100));
    let mut gaps = BTreeMap::<u32, u32>::new();
    let mut since = 0;
    for rarity in &rarities {
        since += 1;
        if *rarity == GOLD {
            *gaps.entry(since).or_default() += 1;
            since = 0;
        }
    }
    assert_eq!(
        gaps.keys().copied().collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );
    let golds: u32 = gaps.values().sum();
    let sure = f64::from(gaps[&10]) / f64::from(golds);
    assert!((sure - 0.9_f64.powi(9)).abs() < 0.015, "{sure}");
    let first = f64::from(gaps[&1]) / f64::from(golds);
    assert!((first - 0.10).abs() < 0.01, "{first}");
    // The others as often as each other's shares say: 29, 24, 16 and 21 of 90.
    let others: Vec<u32> = rarities.iter().copied().filter(|r| *r != GOLD).collect();
    for (rarity, want) in [(0, 29.0), (1, 24.0), (2, 16.0), (3, 21.0)] {
        let share = others.iter().filter(|r| **r == rarity).count() as f64 / others.len() as f64;
        assert!((share - want / 90.0).abs() < 0.012, "{rarity}: {share}");
    }
}

/// Blue ones come from player level 10, purple from 20 and gold from 30; before, the others by
/// their shares. The modules without a chance of gold count: the first at level 30 is gold.
#[test]
fn the_first_levels_get_the_lower_rarities() {
    for (level, rarities, white) in [
        (9, vec![0, 1], 29.0 / 53.0),
        (10, vec![0, 1, 2], 29.0 / 69.0),
        (20, vec![0, 1, 2, 3], 29.0 / 90.0),
    ] {
        let got = modules(20_000, opener(level, 0, 100));
        let kinds: BTreeSet<u32> = got.iter().copied().collect();
        assert_eq!(kinds, rarities.into_iter().collect(), "level {level}");
        let share = got.iter().filter(|r| **r == 0).count() as f64 / got.len() as f64;
        assert!((share - white).abs() < 0.02, "level {level}: {share}");
    }
    let long = Opener {
        since_gold: 500,
        ..opener(30, 0, 100)
    };
    assert_eq!(modules(20, long)[0], 4);
}

/// A count already at nine makes the next module gold and starts anew; a chest without a module
/// leaves it.
#[test]
fn the_count_since_gold_goes_from_chest_to_chest() {
    let items = &game_data().items;
    let (mut with, mut without) = (0, 0);
    for _ in 0..2_000 {
        let nine = Opener {
            since_gold: 9,
            ..opener(50, 0, 100)
        };
        let found = open(HOT_POT, nine);
        let first = (found.items.iter())
            .find(|(id, _)| items.tag(*id) == Some(pb::EBagItemTag::Armor as i32));
        match first {
            Some((id, _)) => {
                assert_eq!(items.quality(*id), 4);
                assert!(found.since_gold <= 1, "the second of the chest at most");
                with += 1;
            }
            None => {
                assert_eq!(found.since_gold, 9);
                without += 1;
            }
        }
    }
    assert!(with > 0 && without > 0);
}

/// A chest an encounter drops holds what its map's field chests hold, on event maps as on
/// fields.
#[test]
fn a_dropped_chest_has_its_maps_pool_on_every_map_with_encounters() {
    let items = &game_data().items;
    for (scene, field_chest) in [
        (1, 10_101),
        (2, 10_201),
        (3, 10_301),
        (5, 10_501),
        (1001, 15_101),
        (1002, 15_201),
    ] {
        let pools = chests::pools(items, DROP_BOX, scene);
        assert_eq!(pools.len(), 1, "map {scene}");
        assert_eq!(
            pools,
            chests::pools(items, field_chest, scene),
            "map {scene}"
        );
        let got = open(pools[0], opener(50, 0, 100));
        assert!(!got.items.is_empty(), "map {scene}");
    }
}

#[test]
fn tutorial_chests_give_gold_then_starstones() {
    let items = &game_data().items;
    for (chest, want) in [(30_001, (101, 10)), (30_002, (102, 10))] {
        let pools = chests::pools(items, chest, 100);
        assert_eq!(pools.len(), 1, "chest {chest}");
        let got = open(pools[0], opener(1, 0, 100));
        assert_eq!(got.items, [want], "chest {chest}");
    }
}

/// What the bag cannot take or the player may not get yet is left out: only what is left comes,
/// and a group with nothing left gives nothing.
#[test]
fn a_chest_leaves_out_what_the_player_cannot_get() {
    let items = &game_data().items;
    let kind = |id| pb::EBagItemTag::try_from(items.tag(id).unwrap()).unwrap();
    const BLOCK: u32 = 3004;
    let mut kinds = HashSet::new();
    for _ in 0..3_000 {
        let allowed = |id| kind(id) != pb::EBagItemTag::Weapon;
        let takes = |id| kind(id) != pb::EBagItemTag::Material || id == BLOCK;
        let found = chests::roll(items, HOT_POT, opener(50, 5, 100), takes, &allowed);
        for (id, _) in found.items {
            assert!(allowed(id) && takes(id), "{id}");
            kinds.insert(id);
        }
    }
    assert!(kinds.contains(&BLOCK) && kinds.len() > 100);
    // No gold module among them: the certain one is any other.
    let poor = |id| items.quality(id) != 4;
    for _ in 0..200 {
        let nine = Opener {
            since_gold: 9,
            ..opener(50, 0, 100)
        };
        let found = chests::roll(items, HOT_POT, nine, poor, &|_| true);
        assert!(found.items.iter().all(|(id, _)| poor(*id)));
        let [modules, ..] = counts(&found);
        assert_eq!(found.since_gold, 9 + modules as u32, "still waited for");
    }
}

/// A big chest's pool built for the test: gold, then a group of items 900 and 902, then one
/// holding 900 and 901.
fn chest_with_a_locked_group() -> bugfield::gamedata::items::Items {
    use bugfield::gamedata::items::{Items, RewardItem};
    let one = |item_id| RewardItem {
        item_id,
        min: 1,
        max: 1,
        min_level: 1,
        max_level: 100,
    };
    let mut items = Items::default();
    items.reward_pools.insert(77, vec![1, 2, 3]);
    items.reward_items.insert(
        1,
        vec![RewardItem {
            min: 10,
            max: 10,
            ..one(101)
        }],
    );
    items.reward_items.insert(2, vec![one(900), one(902)]);
    items.reward_items.insert(3, vec![one(900), one(901)]);
    items
}

/// With items 900 and 902 left out, a big chest's 900/902 group gives nothing and the other its
/// 901.
#[test]
fn a_big_chest_skips_groups_with_nothing_allowed() {
    let items = chest_with_a_locked_group();
    let allowed = |i: u32| i != 900 && i != 902;
    for _ in 0..200 {
        assert_eq!(
            chests::fixed(&items, 77, 1, 0, |_| true, &allowed),
            [(101, 10), (901, 1)]
        );
    }
}
