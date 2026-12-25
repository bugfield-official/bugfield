//! The fields' areas as the game's tables place them (game::areas).

use bugfield::game::areas;

use crate::common::game_data;

/// An area is in the field that opened with it: field 3's are its own, though the tables list
/// them for field 6 too.
#[test]
fn an_area_is_in_one_field() {
    let data = game_data();
    for area in 3001..=3008 {
        assert!(data.areas[&6].contains(&area), "listed twice");
        assert_eq!(areas::scene_of(data, area), Some(3), "{area}");
    }
    assert_eq!(areas::scene_of(data, 1001), Some(1));
    assert_eq!(areas::scene_of(data, 1_001_002), Some(1001));
    assert_eq!(areas::scene_of(data, 12_345), None);
}
