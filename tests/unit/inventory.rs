use bugfield::config::{KeychainReward, KeychainSettings};
use bugfield::game::{inventory, supply_box};
use bugfield::gamedata::shop::parse_time;
use bugfield::proto::pb::EBagItemTag as Tag;

use crate::common::game_data;

#[test]
fn item_tags_come_from_the_item_table() {
    let items = &game_data().items;
    assert_eq!(items.tag(101), Some(Tag::Currency as i32), "gold");
    assert_eq!(items.tag(1), Some(Tag::PlayerExp as i32));
    assert_eq!(items.tag(191), Some(Tag::ExpBook as i32), "a shop buy");
    assert_eq!(items.tag(4_011_013), Some(Tag::Fashion as i32));
    assert_eq!(items.tag(999_999_999), None);
}

#[test]
fn player_exp_levels_up_through_the_level_table() {
    let items = &game_data().items;
    assert_eq!(items.max_player_level(), 50);
    assert_eq!(items.exp_to_next(1), Some(375));
    assert_eq!(inventory::level_up(items, 1, 0, 100), (1, 100));
    assert_eq!(inventory::level_up(items, 1, 300, 100), (2, 25));
    // 375 + 500 + 625 to reach level 4, and 10 over.
    assert_eq!(inventory::level_up(items, 1, 0, 1510), (4, 10));
    // The top level: what is left on reaching it stays, more is lost.
    let need = items.exp_to_next(49).unwrap();
    assert_eq!(inventory::level_up(items, 49, need - 15, 100), (50, 85));
    assert_eq!(inventory::level_up(items, 49, 0, 1_000_000), (50, 19200));
    for exp in [0, 85, 19200] {
        assert_eq!(inventory::level_up(items, 50, exp, 100), (50, exp));
        assert_eq!(inventory::level_up(items, 50, exp, 1_000_000), (50, exp));
    }
}

/// Level.json PlayerLevel: stamina 120 below 20, then +10 every 10 levels to 150 at 40;
/// energy 600, +20 every 5 levels to 800 at 50. GlobalConfig's flat maxima (100 / 600) are
/// not the caps. Below level 1 counts as level 1, past the last level as the last.
#[test]
fn stamina_and_energy_caps_follow_every_player_level() {
    let items = &game_data().items;
    for level in 1..=50 {
        let stamina = match level {
            ..20 => 120,
            20..30 => 130,
            30..40 => 140,
            _ => 150,
        };
        let energy = 600 + 20 * i64::from(level / 5);
        assert_eq!(items.level_caps(level), (stamina, energy), "level {level}");
    }
    assert_eq!(items.level_caps(0), (120, 600), "no level: level 1's");
    for past in [51, 60, u32::MAX] {
        assert_eq!(items.level_caps(past), (150, 800), "level {past}: the last");
    }
    assert_eq!(items.global_number("Player_Vitality_Max_Count"), Some(100));
    assert_eq!(items.global_number("Player_Energy_Max_Count"), Some(600));
}

/// Story gifts (Reward.json 20SS1NN, by story number): every gift pool belongs to exactly one
/// story in the Story table; for chapters 0-8 it is the story's Reward + 1000; chapter 9's
/// 1000907 gets 2091107 (11430-11450). Their items, the commemorative Footage, are the 26
/// imprints 11200..=11450 (step 10), and no plain imprint (10010).
#[test]
fn story_gifts_and_their_footage() {
    use bugfield::gamedata::items::story_gift;
    let data = game_data();
    let items = &data.items;
    for (story, gift) in [
        (1_000_008, 2_011_108),
        (1_000_109, 2_011_118),
        (1_000_201, 2_021_101),
        (1_000_806, 2_081_106),
        (1_000_907, 2_091_107),
    ] {
        assert_eq!(story_gift(story), gift, "story {story}");
    }
    let ids = |pool| -> Vec<u32> {
        items
            .pool_items(pool, 1)
            .iter()
            .map(|i| i.item_id)
            .collect()
    };
    assert_eq!(ids(story_gift(1_000_008)), [11_200], "story 1000008");
    assert_eq!(
        ids(story_gift(1_000_907)),
        [11_430, 11_440, 11_450],
        "the story mail's imprints"
    );
    assert!(
        ids(story_gift(1_000_007)).is_empty(),
        "story 1000007 has none"
    );

    let mut with_gift: Vec<u32> = Vec::new();
    for s in data.quests.stories.values() {
        if ids(story_gift(s.id)).is_empty() {
            continue;
        }
        with_gift.push(s.id);
        if s.id / 100 % 100 < 9 {
            assert_eq!(Some(story_gift(s.id) - 1000), s.reward, "story {}", s.id);
        }
    }
    with_gift.sort_unstable();
    assert_eq!(with_gift.len(), 19, "{with_gift:?}");
    let gifts: std::collections::HashSet<u32> = with_gift.iter().map(|&s| story_gift(s)).collect();
    assert_eq!(gifts.len(), 19, "one story each");

    let mut footage: Vec<u32> = items.story_footage.iter().copied().collect();
    footage.sort_unstable();
    assert_eq!(footage, (11_200..=11_450).step_by(10).collect::<Vec<_>>());
    assert!(!items.story_footage.contains(&10_010));
}

#[test]
fn reward_pools_give_their_items_by_level() {
    let items = &game_data().items;
    let got = items.pool_items(100, 10);
    assert_eq!(got.iter().map(|i| i.item_id).collect::<Vec<_>>(), [103]);
    assert_eq!(
        items.global_numbers("SupplyBox_Random_Time"),
        Some(vec![10, 30])
    );
}

#[test]
fn a_keychain_claim_stays_within_its_ranges() {
    let rewards = KeychainSettings::default().rewards;
    for _ in 0..500 {
        let got = supply_box::roll(&rewards);
        assert!(!got.is_empty(), "at least one item");
        for (item, n) in got {
            let r = rewards.iter().find(|r| r.item == item).unwrap();
            assert!((r.min..=r.max).contains(&n), "{item}: {n}");
        }
    }
    let never = [KeychainReward {
        item: 101,
        min: 5,
        max: 5,
        chance: 0.0,
    }];
    assert_eq!(supply_box::roll(&never), [(101, 5)], "never empty");
}

#[test]
fn table_dates_are_server_time() {
    // 2025-12-18 00:00 at UTC+8 is 2025-12-17 16:00 UTC.
    assert_eq!(
        parse_time("2025-12-18 00:00:00", 28800),
        Some(1_765_987_200)
    );
    assert_eq!(parse_time("2100-12-31 23:59:59", 0), Some(4_133_980_799));
    assert_eq!(parse_time("soon", 0), None);
}

#[test]
fn a_stack_stops_where_the_client_counts_to() {
    // The client keeps an item's count in an Int32 (ItemModel.Count).
    assert_eq!(bugfield::game::inventory::STACK_MAX, 2_147_483_647);
}
