//! World puzzles as the game's tables place them (gamedata::areas).

use std::collections::BTreeSet;

use bugfield::game::puzzles;
use bugfield::gamedata::areas::Holds;

use crate::common::game_data;

/// Every puzzle is in one area, and with it in one field.
#[test]
fn every_puzzle_is_in_one_field() {
    let data = game_data();
    let mut all = Vec::new();
    for area in data.areas.values().flatten().collect::<BTreeSet<_>>() {
        for &id in (data.area_missions.holds(*area, Holds::Riddle))
            .into_iter()
            .flatten()
        {
            assert_eq!(data.area_missions.area_of_puzzle(id), Some(*area), "{id}");
            all.push(id);
        }
    }
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 82);
    let fields = [(1, 15), (2, 22), (3, 15), (5, 12), (1001, 6), (1002, 12)];
    for (field, n) in fields {
        assert_eq!(puzzles::in_field(data, &all, field), n, "field {field}");
    }
    assert_eq!(fields.iter().map(|f| f.1).sum::<usize>(), all.len());
    assert_eq!(data.area_missions.area_of_puzzle(12_345), None);
    assert_eq!(puzzles::in_field(data, &[12_345], 1), 0);
}
