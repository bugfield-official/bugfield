//! The wishing trees' table (gamedata::bless_trees), every tree.

use bugfield::game::inventory::can_grant;
use bugfield::gamedata::shop::parse_time;

use crate::common::game_data;

const TZ: i64 = 28_800;

/// All 38 trees and their 515 boxes load (layouts 107 and 10001, 2 more boxes, belong to no
/// tree); each tree has one first box, every box can be reached from it and costs something,
/// and every reward is something the bag can take.
#[test]
fn every_tree_loads_whole() {
    let data = game_data();
    let trees = &data.bless_trees.trees;
    assert_eq!(trees.len(), 38);
    assert_eq!(trees.values().map(|t| t.boxes.len()).sum::<usize>(), 515);
    for t in trees.values() {
        let roots: Vec<u32> = (t.boxes.values())
            .filter(|b| b.needs.is_none())
            .map(|b| b.id)
            .collect();
        assert_eq!(roots.len(), 1, "tree {}: first boxes {roots:?}", t.id);
        for b in t.boxes.values() {
            let mut at = *b;
            for _ in 0..t.boxes.len() {
                match at.needs {
                    Some(n) => at = t.boxes[&n],
                    None => break,
                }
            }
            assert_eq!(at.id, roots[0], "tree {}: box {} out of reach", t.id, b.id);
            assert!(b.cost.1 > 0, "tree {} box {}: free", t.id, b.id);
            assert!(
                can_grant(data, &[b.reward]).is_ok(),
                "tree {} box {}: reward {:?}",
                t.id,
                b.id,
                b.reward
            );
        }
    }
}

/// A tree runs from its opening second to its closing second (server time), both included.
#[test]
fn trees_run_between_their_times() {
    let t = &game_data().bless_trees.trees[&118]; // 2026-11-18 00:00:00 .. 2026-12-15 23:59:59
    let at = |s| parse_time(s, TZ).unwrap();
    assert!(!t.open_at(at("2026-11-17 23:59:59")));
    assert!(t.open_at(at("2026-11-18 00:00:00")));
    assert!(t.open_at(at("2026-12-15 23:59:59")));
    assert!(!t.open_at(at("2026-12-16 00:00:00")));
    let running: Vec<u32> = (game_data().bless_trees)
        .open_at(at("2026-12-10 12:00:00"))
        .map(|t| t.id)
        .collect();
    assert_eq!(running, [118, 119], "two overlap from 12-08");
}
