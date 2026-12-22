//! Rota Featured's draw (game::rota) and its pools (gamedata::gacha).

use bugfield::game::rota::Kind::{Dye, Fashion, Furniture, GoldWeapon, PurpleWeapon};
use bugfield::game::rota::{Kind, RATES, TEN, ten};

use crate::common::game_data;

#[test]
fn the_rates_add_up() {
    assert_eq!(RATES.iter().map(|(_, rate)| rate).sum::<f64>(), 100.0);
    for (roll, kind) in [
        (0.0, Fashion),
        (1.99, Fashion),
        (2.0, Furniture),
        (51.99, Furniture),
        (52.0, GoldWeapon),
        (55.99, GoldWeapon),
        (56.0, PurpleWeapon),
        (90.99, PurpleWeapon),
        (91.0, Dye),
        (99.99, Dye),
    ] {
        assert_eq!(Kind::rolled(roll), kind, "{roll}");
    }
}

/// `ten` with every choice of a place tried, first to last.
fn every(rolled: [Kind; TEN], wished: Option<Kind>) -> Vec<([Kind; TEN], Option<usize>)> {
    (0..TEN)
        .map(|n| ten(rolled, wished, |places| n % places))
        .collect()
}

fn count(kinds: &[Kind], kind: Kind) -> usize {
    kinds.iter().filter(|k| **k == kind).count()
}

#[test]
fn ten_hold_fashion() {
    for (kinds, wish) in every([Furniture; TEN], None) {
        assert_eq!((count(&kinds, Fashion), wish), (1, None));
        assert_eq!(count(&kinds, Furniture), 9);
    }
    let mut with = [Dye; TEN];
    with[3] = Fashion;
    assert_eq!(ten(with, None, |_| 0), (with, None), "enough already");
    assert_eq!(ten([Fashion; TEN], None, |_| 0).0, [Fashion; TEN]);
}

#[test]
fn a_wish_takes_a_place() {
    // Fashion wished for is the fashion of its ten.
    for (kinds, wish) in every([Dye; TEN], Some(Fashion)) {
        assert_eq!(kinds[wish.unwrap()], Fashion);
        assert_eq!(count(&kinds, Fashion), 1);
    }
    // A weapon leaves room for it.
    for (kinds, wish) in every([Dye; TEN], Some(GoldWeapon)) {
        assert_eq!(kinds[wish.unwrap()], GoldWeapon);
        assert_eq!((count(&kinds, GoldWeapon), count(&kinds, Fashion)), (1, 1));
    }
    // It takes the place of one of its kind, and never that of fashion.
    let mut some = [Furniture; TEN];
    (some[2], some[7]) = (GoldWeapon, Fashion);
    for (kinds, wish) in every(some, Some(GoldWeapon)) {
        assert_eq!((kinds, wish), (some, Some(2)));
    }
    some[2] = Dye;
    for (kinds, wish) in every(some, Some(GoldWeapon)) {
        assert_eq!((wish != Some(7), kinds[7]), (true, Fashion));
    }
    assert_eq!(
        ten([Fashion; TEN], Some(GoldWeapon), |_| 0).1,
        None,
        "no room"
    );
}

/// Each of the banner's pools holds one kind, and every kind has a pool.
#[test]
fn the_pools_are_of_one_kind() {
    let gacha = &game_data().gacha;
    let banner = gacha.banner(4000).unwrap();
    let kinds: Vec<Kind> = (banner.pools.iter())
        .map(|&pool| {
            let items = gacha.pool(pool);
            let kind = Kind::of(game_data(), items[0].item_id).expect("a kind");
            for i in items {
                let of = Kind::of(game_data(), i.item_id);
                assert_eq!(of, Some(kind), "item {}", i.item_id);
            }
            kind
        })
        .collect();
    assert_eq!(kinds, [Dye, Furniture, PurpleWeapon, GoldWeapon, Fashion]);
    assert_eq!((banner.cost_item, banner.ten_cost), (107, 3600));
    assert_eq!(gacha.wish, (5, 5));
    for item in [0, 101, 101_001, 5_032_001] {
        assert_eq!(Kind::of(game_data(), item), None, "item {item}");
    }
}

/// An item is offered while its time lasts; those without one always.
#[test]
fn wishes_are_offered_for_a_time() {
    let gacha = &game_data().gacha;
    let fashion = gacha.pool(40_004);
    let timed = fashion.iter().find(|i| i.optional && i.opens.is_some());
    let timed = timed.unwrap();
    let (opens, closes) = (timed.opens.unwrap(), timed.closes.unwrap());
    for (now, offered) in [
        (opens - 1, false),
        (opens, true),
        (closes, true),
        (closes + 1, false),
    ] {
        assert_eq!(timed.offered_at(now), offered);
    }
    let never = fashion.iter().find(|i| !i.optional).unwrap();
    assert!(!never.offered_at(opens));
    let always = gacha.pool(40_003).iter().find(|i| i.item_id == 1_103_506);
    assert!(
        [0, opens, i64::MAX]
            .iter()
            .all(|&t| always.unwrap().offered_at(t))
    );
}
