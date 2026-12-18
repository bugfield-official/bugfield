//! The handbook's places and the dungeon entrances each field shows (gamedata::handbook).

use bugfield::gamedata::handbook::Place;

use crate::common::game_data;

/// Discovery's reward pool (1000 gold), the same for every place.
const FOUND_REWARD: u32 = 201;

fn entrances(scene: u32) -> Vec<u32> {
    game_data().handbook.entrances(scene).collect()
}

/// Each field shows every entrance whose dungeon is entered from a field, found or not
/// (SceneData.flagIds).
#[test]
fn a_field_shows_every_entrance_found_or_not() {
    let field_1: Vec<u32> = (15001..=15015)
        .chain(15101..=15106)
        .chain([15301, 25101])
        .collect();
    assert_eq!(entrances(1), field_1);
    assert_eq!(entrances(1001), (515001..=515005).collect::<Vec<_>>());
    let field_1002: Vec<u32> = std::iter::once(25105).chain(525001..=525010).collect();
    assert_eq!(entrances(1002), field_1002);
    assert_eq!(
        entrances(1003),
        vec![535001, 535002, 535003],
        "an event map's own"
    );
}

#[test]
fn abyss_menu_and_plaza_event_stages_have_no_entrance() {
    let field_1 = entrances(1);
    for flag in [15201, 15202, 15203, 15401] {
        assert!(
            !field_1.contains(&flag),
            "{flag}: its dungeons have no world"
        );
    }
    assert!(
        entrances(9999).is_empty(),
        "the plaza's event stages (flags 9600101-9600110) are entered from their events"
    );
    for scene in [10101, 999_999] {
        assert!(entrances(scene).is_empty(), "scene {scene}");
    }
}

#[test]
fn field_2_never_shows_four_of_its_entrances() {
    let field_2 = entrances(2);
    assert_eq!(field_2.len(), 21, "25 entrances, 4 never shown");
    for flag in [25014, 25017, 25018, 25019] {
        assert!(!field_2.contains(&flag), "{flag}");
        assert!(
            game_data().handbook.place(flag).is_some(),
            "{flag} is still a place"
        );
    }
}

#[test]
fn a_place_is_its_entrance_in_its_field_paying_the_found_reward() {
    let h = &game_data().handbook;
    let sequence = Place {
        scene: 1,
        reward_pool: FOUND_REWARD,
        aberrant: None,
    };
    assert_eq!(
        h.place(15101),
        Some(&sequence),
        "Sequence Fields: resource stages"
    );
    assert_eq!(
        h.place(15006),
        Some(&Place {
            aberrant: Some(11101),
            ..sequence
        }),
        "an Aberrant Field's entrance counts its objectives"
    );
    assert_eq!(h.place(15201), None, "an abyss flag is no place");
    assert_eq!(h.place(10001), None, "a scenic spot's flag is no place");
}

/// Every place is an entrance its own field shows (but the four never shown), and every
/// entrance of a field with handbook places is one of them.
#[test]
fn places_and_entrances_agree() {
    let data = game_data();
    let never = [25014, 25017, 25018, 25019];
    for scene in [1, 2, 3, 4, 5, 1001, 1002] {
        for flag in entrances(scene) {
            let place = data.handbook.place(flag);
            assert_eq!(place.map(|p| p.scene), Some(scene), "entrance {flag}");
            assert_eq!(place.map(|p| p.reward_pool), Some(FOUND_REWARD), "{flag}");
        }
    }
    let shown: Vec<u32> = [1, 2, 3, 4, 5, 1001, 1002]
        .into_iter()
        .flat_map(entrances)
        .chain(never)
        .collect();
    assert_eq!(shown.len(), 117, "every place of Manual and ManualDungeon");
}
