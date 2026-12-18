//! The random dye's arithmetic: the client's fixed-point numbers (game::dye::fix64) and the
//! colours it offers (game::dye::swirl), against known values.

use bugfield::game::dye::fix64::{E, Fix64, ONE};
use bugfield::game::dye::{pick, swirl};

use crate::common::game_data;

/// The numbers of a random dye (OutfitColorantSelectRsp, picture 2).
const RANDOM_DYE: [f64; 64] = [
    0.51, 0.59, 0.45, 0.93, 0.94, 0.75, -0.27, 0.19, 0.93, 0.55, 0.19, 0.85, 0.51, 0.27, -0.23,
    0.77, 0.53, 0.7, -0.22, 0.36, 0.75, 0.88, 0.23, 0.24, 0.19, 0.85, -0.98, 0.89, 0.44, 0.03,
    -0.67, 0.6, 0.44, 0.07, 0.28, 0.81, 0.26, 0.88, 0.74, 0.06, 0.78, 0.9, 0.29, 0.65, 0.94, 0.28,
    0.05, 0.24, 0.27, 0.95, 0.52, 0.17, 0.34, 0.29, 0.88, 0.76, 0.17, 0.19, 0.04, 0.69, 0.9, 0.19,
    0.84, 0.25,
];

/// Two random dyes on those numbers: the row the player picked (uvy), the colour they chose
/// (addRateColorIndex, from 1) and the colour answered, that one both times.
#[test]
fn a_random_dye_offers_the_answered_colour() {
    let palette = &game_data().dye.palettes[&2];
    for (uvy, chosen, answered) in [(0.523, 1, [223, 212, 254]), (0.172, 3, [76, 24, 153])] {
        let offered = swirl::candidates(&RANDOM_DYE, palette, uvy).unwrap();
        assert_eq!(offered.len(), 5);
        assert_eq!(offered[chosen - 1], answered, "row {uvy}: {offered:?}");
    }
}

/// The sine table is read one step past the nearest entry, which at the table's ends would
/// fall outside it: every angle next to a quarter turn (where those ends are), in both
/// directions and several turns out, gives a value in -1..=1 instead.
#[test]
fn sine_holds_at_the_ends_of_its_table() {
    const QUARTER: i64 = 0x1_921F_B544;
    for k in -8..=8 {
        let at = QUARTER * k;
        for raw in (at - (1 << 17))..=(at + (1 << 17)) {
            let (s, c) = (Fix64(raw).sin(), Fix64(raw).cos());
            assert!((-ONE.0..=ONE.0).contains(&s.0), "sin {raw}: {}", s.0);
            assert!((-ONE.0..=ONE.0).contains(&c.0), "cos {raw}: {}", c.0);
        }
    }
    for raw in [i64::MIN, i64::MIN + 1, i64::MAX, -1, 0, 1] {
        Fix64(raw).sin();
        Fix64(raw).cos();
    }
}

/// The client picks the row on the palette, so it is in 0..=1; any other number a request
/// carries (outside, infinite, not a number) still gives the client's five colours.
#[test]
fn any_row_gives_five_colours() {
    let palette = &game_data().dye.palettes[&2];
    for uvy in [
        0.0,
        -0.0,
        1.0,
        f32::MIN_POSITIVE,
        -1.0,
        2.0,
        1e30,
        -1e30,
        f32::MAX,
        f32::MIN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
    ] {
        let offered = swirl::candidates(&RANDOM_DYE, palette, uvy);
        assert_eq!(offered.map(|c| c.len()), Some(5), "row {uvy}");
    }
}

#[test]
fn numbers_the_client_cannot_use_are_refused() {
    let mut p = RANDOM_DYE;
    assert!(swirl::usable(&p));
    p[3] = 0.0; // A swirl's radius: the client would divide by zero
    assert!(!swirl::usable(&p));
    assert!(!swirl::usable(&RANDOM_DYE[..60]));
}

#[test]
fn the_chosen_colour_is_likelier_and_sure_when_due() {
    let (n, chosen, bonus) = (5, 2, 0.1);
    assert_eq!(pick(n, chosen, bonus, true, 0.99, 0.0), chosen, "sure");
    assert_eq!(
        pick(n, chosen, bonus, false, 0.29, 0.0),
        chosen,
        "1/5 + 10%"
    );
    let others: Vec<usize> = [0.0, 0.3, 0.6, 0.99]
        .iter()
        .map(|&o| pick(n, chosen, bonus, false, 0.31, o))
        .collect();
    assert_eq!(
        others,
        [0, 1, 3, 4],
        "the others alike, never the chosen one"
    );
}

#[test]
fn fix64_follows_fixedmath() {
    let f = Fix64::from_f64;
    assert_eq!(f(1.5) * f(2.0), f(3.0));
    assert_eq!(f(-1.5) * f(2.0), f(-3.0));
    assert_eq!(f(3.0).checked_div(f(2.0)), Some(f(1.5)));
    assert_eq!(ONE.checked_div(Fix64(0)), None, "the client throws");
    assert_eq!(f(4.0).sqrt(), f(2.0));
    assert_eq!(Fix64(i64::MAX) + ONE, Fix64(i64::MAX), "saturates");
    // The sine table's ends: sin 0 and sin pi/2 (client table values 0 and 2^32).
    assert_eq!(Fix64(0).sin(), Fix64(0));
    assert_eq!(Fix64(0x1_921F_B544).sin(), ONE);
    assert_eq!(Fix64(0).cos(), ONE);
    let e = ONE.pow_of(E).unwrap();
    assert!((e.0 - E.0).abs() < 1 << 12, "e^1 = {}", e.0);
}
