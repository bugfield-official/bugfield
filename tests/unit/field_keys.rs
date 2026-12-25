//! The keys of the Resource Fields and where each leads (gamedata::field_keys).

use bugfield::gamedata::field_keys::{LAYOUTS, Place};

use crate::common::game_data;

/// Garden - Daytime, and the field the game does not have.
const DAYTIME: u32 = 1;
const MISSING: u32 = 6;

#[test]
fn each_seasons_key_leads_to_its_field() {
    for (key, dungeon, needs, name) in [
        (711, 9_710_301, DAYTIME, "spring: Serene Nursery"),
        (712, 9_720_301, DAYTIME, "autumn: Pocketed Time"),
        (713, 9_730_301, DAYTIME, "summer: Starlit Secret Garden"),
        (
            714,
            9_740_301,
            DAYTIME,
            "winter: Courtyard of Floating Time",
        ),
        (715, 9_750_301, MISSING, "Cake"),
        (716, 9_760_301, MISSING, "Candlelight"),
    ] {
        let place = game_data().field_keys.place(key);
        assert_eq!(place, Some(Place { dungeon, needs }), "{name}");
    }
}

/// 700, the key to any of them, is in the table but given by nothing.
#[test]
fn nothing_else_is_a_key() {
    for item in [0, 101, 700, 710, 717] {
        assert_eq!(game_data().field_keys.place(item), None, "item {item}");
    }
}

/// The layouts by their numbers: 50 of the one they are for (6: 30 of all but the seaside's), 15 of
/// the rest.
#[test]
fn a_layout_has_much_of_one_type_or_some_of_all() {
    let layout = |id: u32| game_data().gathering.layout(id).unwrap().map(|(n, _)| n);
    let much =
        |kind: usize| -> [u32; 6] { std::array::from_fn(|k| if k == kind { 50 } else { 15 }) };
    let (plants, wood, stone, insects) = (much(0), much(1), much(2), much(3));
    let all = [30, 30, 30, 30, 30, 15];
    assert_eq!(LAYOUTS.map(layout), [wood, plants, stone, insects, all]);
    assert_eq!(layout(5), much(4), "water's, which no level has");
}

/// A Resource Field: one character, 200 gathers of each type a day and no lucky one, a place to
/// stand.
#[test]
fn a_resource_field_has_an_allowance_of_its_own() {
    let data = game_data();
    let fields: Vec<_> = (data.dungeons.values())
        .filter(|d| d.is_key_field())
        .collect();
    assert_eq!(fields.len(), 6);
    for d in fields {
        assert_eq!(d.max_chars, 1, "{}", d.id);
        assert!(!d.is_resource(), "{} is no resource stage", d.id);
        assert!(data.team_spawn(d.scene_id).is_some(), "{}", d.id);
        let allowed = data.gathering.allowance(d.scene_id);
        assert_eq!(allowed, Some(&[(200, 0); 6]), "{}", d.id);
    }
}
