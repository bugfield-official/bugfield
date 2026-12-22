//! The achievement book's tables (gamedata::achieve_book).

use crate::common::game_data;

/// Eleven groups of goals, ten of them shown with a reward of their own; every goal has one. Each
/// of the 50 levels pays too.
#[test]
fn every_goal_and_group_has_its_reward() {
    let book = &game_data().achieve_book;
    assert_eq!((book.goals.len(), book.groups.len()), (446, 11));
    let hidden: Vec<u32> = (book.groups.iter())
        .filter(|(_, reward)| reward.is_none())
        .map(|(group, _)| *group)
        .collect();
    assert_eq!(hidden, [60_060_000]);
    for group in book.groups.keys() {
        assert!(book.of_group(*group).count() >= 14, "group {group}");
    }
    let goal = &book.goals[&60_070_010];
    assert_eq!((goal.condition.count, goal.group), (11, 60_070_000));
    assert_eq!(goal.reward, 60_070_010);
    let mut levels: Vec<u32> = book.levels.keys().copied().collect();
    levels.sort_unstable();
    assert_eq!(levels, (1..=50).collect::<Vec<u32>>());
}
