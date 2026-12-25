//! What stays shut until a quest opens it, as the game's tables have it (gamedata::gates).

use bugfield::proto::pb::QuestStatus::{self, Completed, Finish, InProgress, Locked};

use crate::common::game_data;

const STATES: [QuestStatus; 4] = [Locked, InProgress, Completed, Finish];
/// (entrance, its dungeon, the quest that leads there), of the chapters the game has.
const STORY: [(u32, u32, u32); 8] = [
    (15009, 11110, 101_126),
    (25012, 21112, 102_093),
    (25020, 21120, 102_125),
    (35001, 31108, 103_078),
    (35005, 31105, 103_108),
    (35009, 31104, 103_057),
    (35011, 31111, 103_134),
    (35015, 31115, 105_087),
];
/// The same of the stories no chapter lists.
const NEVER: [(u32, u32, u32); 4] = [
    (25014, 21114, 104_036),
    (25017, 21117, 104_095),
    (25018, 21118, 104_135),
    (25019, 21101, 104_075),
];
/// The world levels' breakthrough battles.
const BATTLES: [(u32, u32, u32); 5] = [
    (15401, 950_001, 900_101),
    (15402, 950_002, 900_102),
    (15403, 950_003, 900_103),
    (15404, 950_004, 900_104),
    (15405, 950_005, 900_105),
];

/// Every field and event map: its quest and the states of it that open the field.
#[test]
fn every_field_has_its_quest() {
    let done = vec![Finish];
    let taken = vec![InProgress, Completed, Finish];
    let fields: Vec<_> = (game_data().gates.fields.iter())
        .map(|(&scene, g)| {
            let open = STATES.into_iter().filter(|&s| g.is_open(s)).collect();
            (scene, g.quest, open)
        })
        .collect();
    let want: [(u32, u32, Vec<QuestStatus>); 10] = [
        (1, 100_021, done.clone()),
        (2, 102_021, done.clone()),
        (3, 103_012, taken.clone()),
        (4, 9001, taken.clone()),
        (5, 200_121, done.clone()),
        (6, 9001, taken.clone()),
        (1000, 9001, taken),
        (1001, 200_011, done.clone()),
        (1002, 200_001, done.clone()),
        (1003, 200_133, done),
    ];
    assert_eq!(fields, want);
}

/// Fields 4 and 6 are not in the game: no story starts their quest.
#[test]
fn no_story_starts_the_quest_of_a_field_the_game_lacks() {
    assert!(!game_data().quests.story_of_group.contains_key(&9001));
}

#[test]
fn a_storys_entrance_stays_from_its_step_on_a_battles_goes_with_its_quest() {
    let gates = &game_data().gates;
    let story = STORY.iter().chain(&NEVER).map(|e| (e, true));
    let all: Vec<_> = story.chain(BATTLES.iter().map(|e| (e, false))).collect();
    for &(&(flag, dungeon, quest), stays) in &all {
        let gate = gates.entrances[&flag];
        assert_eq!(gate.quest, quest, "entrance {flag}");
        assert_eq!(gates.dungeons[&dungeon], gate, "dungeon {dungeon}");
        assert!(!gate.is_open(Locked), "{flag} before its quest");
        assert!(gate.is_open(InProgress), "{flag} in its quest");
        assert_eq!(gate.is_open(Completed), stays, "{flag} with it completed");
        assert_eq!(gate.is_open(Finish), stays, "{flag} after it");
    }
    assert_eq!(gates.entrances.len(), all.len());
    assert_eq!(gates.dungeons.len(), all.len());
}

#[test]
fn only_the_chapters_the_game_has_lead_to_an_entrance() {
    let quests = &game_data().quests;
    let chapter = |quest: u32| {
        let story = quests.story_of_group.get(&quests.quest(quest)?.group)?;
        Some(quests.stories[story].chapter).filter(|c| *c != 0)
    };
    for (flag, _, quest) in STORY {
        assert!(chapter(quest).is_some(), "entrance {flag}");
    }
    for (flag, _, quest) in NEVER {
        assert_eq!(chapter(quest), None, "entrance {flag}");
    }
}
