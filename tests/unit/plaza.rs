//! Plaza and campfire rules as the game's tables give them (gamedata::plaza, ::campfires).

use crate::common::game_data;

/// Placing a 5040007 raises the plaza's points 110877 -> 110973.
#[test]
fn furniture_is_worth_its_points() {
    let plaza = &game_data().plaza;
    assert_eq!(plaza.points(5_040_007), Some(96));
    assert_eq!(plaza.points(2050), None, "a campfire is no furniture");
    assert_eq!(plaza.point_base, 50_000, "HomeItemPointMax");
}

#[test]
fn a_lock_and_its_lockouts_come_from_global_config() {
    let plaza = &game_data().plaza;
    assert_eq!(
        (plaza.password_len, plaza.lock_s, plaza.tries),
        (4, 259_200, 5)
    );
    // 60 60 60 300 300 300 600 600 600 3600, the last one repeating.
    assert_eq!(
        [0, 2, 3, 6, 9, 20].map(|n| plaza.lockout_s(n)),
        [60, 60, 300, 600, 3600, 3600]
    );
    assert_eq!(plaza.badges, 5, "Character_HomeDisplay_Condition");
}

/// The Zouchuan Hot Pot Stand takes ornaments at spots 1-4, the OF standee at spot 5.
#[test]
fn room_decor_has_its_spots() {
    let decor = &game_data().plaza.room_decor;
    assert_eq!(decor[&5_050_998], [1, 2, 3, 4]);
    assert_eq!(decor[&5_050_999], [5]);
}

/// BonfireTime: crude, intermediate, superior.
#[test]
fn campfires_burn_by_grade() {
    let c = &game_data().campfires;
    assert_eq!(
        [1050, 1051, 1052, 1010].map(|a| c.burn_s(a)),
        [Some(180), Some(300), Some(480), None]
    );
    assert_eq!(
        (c.spacing, c.cooking_reach),
        (600, 500),
        "6 m and 5 m in cm"
    );
}

/// A layout fits when it could be put down piece by piece: without its biggest piece it is
/// under the limit (5043032: 10806 points, 5044104: 968, 5040007: 96).
#[test]
fn a_layout_fits_if_it_could_be_put_down_piece_by_piece() {
    use bugfield::game::furniture::layout_fits;
    use bugfield::proto::pb;
    let layout = |pieces: &[(u32, usize)]| -> Vec<pb::FurnitureDetailsInfo> {
        (pieces.iter())
            .flat_map(|&(item, n)| std::iter::repeat_n(item, n))
            .map(|furniture_item_id| pb::FurnitureDetailsInfo {
                furniture_item_id,
                ..Default::default()
            })
            .collect()
    };
    let fits = |pieces: &[(u32, usize)]| layout_fits(game_data(), &layout(pieces), 50_000);
    assert!(fits(&[]), "nothing");
    assert!(fits(&[(5_043_032, 4), (5_044_104, 7)]), "exactly 50000");
    assert!(
        fits(&[(5_043_032, 5), (5_044_104, 6)]),
        "59838: 49032 without a 10806, the last one crossing"
    );
    assert!(
        !fits(&[(5_043_032, 5), (5_044_104, 7)]),
        "60806: 50000 without a 10806, at the limit before the last"
    );
    assert!(
        fits(&[(5_043_032, 4), (5_044_104, 7), (5_040_007, 1)]),
        "50096: the biggest piece can go last"
    );
    assert!(
        fits(&[(5_043_032, 4), (2050, 99)]),
        "what is no furniture counts nothing"
    );
}
