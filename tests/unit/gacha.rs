use bugfield::game::gacha::{BEGINNER_PITY, HARD_PITY, Pools, Tier, hard_pity, tier};
use bugfield::gamedata::gacha::{BEGINNER, FullPick, LIMITED, REGULAR};
use bugfield::store::PityRow;

use crate::common::game_data;

fn fresh() -> PityRow {
    fresh_in(REGULAR)
}

fn fresh_in(grp: i32) -> PityRow {
    PityRow {
        grp,
        ssr_left: hard_pity(grp),
        sr_since: 0,
    }
}

#[test]
fn a_pull_follows_the_published_base_rates() {
    let cases = [
        (0.005, false, Tier::SsrSalvager { featured: true }),
        (0.03, false, Tier::SrSalvager),
        (0.075, false, Tier::SsrFootage),
        (0.5, false, Tier::SrFootage),
        (0.005, true, Tier::SsrSalvager { featured: true }), // Coin 0.2: the featured one
    ];
    for (roll, limited, want) in cases {
        let mut p = fresh();
        assert_eq!(tier(&mut p, limited, roll, 0.2, 0.0), want, "roll {roll}");
    }
    let mut p = fresh();
    assert_eq!(
        tier(&mut p, true, 0.005, 0.7, 0.0),
        Tier::SsrSalvager { featured: false },
        "lost the 50/50"
    );
    assert_eq!(
        p.ssr_left,
        HARD_PITY - 1,
        "a lost 50/50 does not reset the pity"
    );
}

/// Pity by banner kind: 50 pulls on Beginners', 70 on Regular and limited banners.
#[test]
fn each_banner_kind_has_its_own_pity() {
    assert_eq!(
        [hard_pity(BEGINNER), hard_pity(REGULAR), hard_pity(LIMITED)],
        [BEGINNER_PITY, HARD_PITY, HARD_PITY]
    );
    assert_eq!((BEGINNER_PITY, HARD_PITY), (50, 70));
}

/// The last pull of the pity is the guaranteed SSR whatever the rolls (the featured one on a
/// limited banner), none before it, and the count starts again at the kind's own pity.
#[test]
fn the_last_pity_pull_is_the_guaranteed_ssr_and_resets_the_count() {
    for (grp, limited) in [(BEGINNER, false), (REGULAR, false), (LIMITED, true)] {
        let n = hard_pity(grp);
        let mut p = fresh_in(grp);
        for i in 1..n {
            let t = tier(&mut p, limited, 0.5, 0.9, 0.0);
            assert!(
                !matches!(t, Tier::SsrSalvager { .. }),
                "group {grp} pull {i}: {t:?}"
            );
            assert_eq!(p.ssr_left, n - i, "group {grp} after pull {i}");
        }
        assert_eq!(
            tier(&mut p, limited, 0.5, 0.9, 0.0),
            Tier::SsrSalvager { featured: true },
            "group {grp}: pull {n}"
        );
        assert_eq!(p.ssr_left, n, "group {grp}: counted again from {n}");
        assert!(
            !matches!(
                tier(&mut p, limited, 0.5, 0.9, 0.0),
                Tier::SsrSalvager { .. }
            ),
            "group {grp}: the pull after is an ordinary one"
        );
    }
}

/// An SSR Salvager before the pity resets the count to the kind's own pity: 50 on Beginners'.
#[test]
fn a_lucky_ssr_resets_the_count_to_the_kinds_pity() {
    for grp in [BEGINNER, REGULAR] {
        let mut p = fresh_in(grp);
        for _ in 0..20 {
            tier(&mut p, false, 0.5, 0.5, 0.0);
        }
        assert_eq!(
            tier(&mut p, false, 0.005, 0.5, 0.0),
            Tier::SsrSalvager { featured: true }
        );
        assert_eq!(p.ssr_left, hard_pity(grp), "group {grp}");
    }
}

#[test]
fn every_tenth_pull_without_a_salvager_is_an_sr_salvager() {
    let mut p = fresh();
    for _ in 0..9 {
        assert_eq!(tier(&mut p, false, 0.5, 0.5, 0.0), Tier::SrFootage);
    }
    assert_eq!(tier(&mut p, false, 0.5, 0.5, 0.0), Tier::SrSalvager);
    assert_eq!(p.sr_since, 0);
    // The same on Beginners'.
    let mut p = fresh_in(BEGINNER);
    for _ in 0..9 {
        assert_eq!(tier(&mut p, false, 0.5, 0.5, 0.0), Tier::SrFootage);
    }
    assert_eq!(tier(&mut p, false, 0.5, 0.5, 0.0), Tier::SrSalvager);
}

#[test]
fn over_many_pulls_the_rates_match_the_banner_text() {
    // The banner's "comprehensive" rates: SSR Salvager 2.1%, SR Salvager 13%, SSR Footage 0.8%,
    // SR Footage 84.1%. Deterministic rolls from a simple generator.
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut p = fresh();
    let n = 2_000_000.0;
    let (mut ssr, mut sr, mut ssrf) = (0.0, 0.0, 0.0);
    for _ in 0..n as usize {
        match tier(&mut p, false, next(), next(), 0.0) {
            Tier::SsrSalvager { .. } => ssr += 1.0,
            Tier::SrSalvager => sr += 1.0,
            Tier::SsrFootage => ssrf += 1.0,
            Tier::SrFootage => {}
        }
    }
    let pct = |x: f64| 100.0 * x / n;
    println!(
        "SSR Salvager {:.2}%, SR Salvager {:.2}%, SSR Footage {:.2}%, SR Footage {:.2}%",
        pct(ssr),
        pct(sr),
        pct(ssrf),
        100.0 - pct(ssr + sr + ssrf)
    );
    assert!(
        (1.9..=2.2).contains(&pct(ssr)),
        "SSR Salvager {:.2}%",
        pct(ssr)
    );
    assert!(
        (12.5..=13.5).contains(&pct(sr)),
        "SR Salvager {:.2}%",
        pct(sr)
    );
    assert!(
        (0.75..=0.85).contains(&pct(ssrf)),
        "SSR Footage {:.2}%",
        pct(ssrf)
    );
}

#[test]
fn banners_draw_from_the_game_s_pools() {
    let d = game_data();
    let now = bugfield::gamedata::shop::parse_time("2026-11-24 12:00:00", 28800).unwrap();
    let regular = d.gacha.banner(2000).unwrap();
    let p = Pools::of(d, regular, now);
    assert_eq!(
        (
            p.ssr_salvager.len(),
            p.sr_salvager.len(),
            p.ssr_footage.len(),
            p.sr_footage.len()
        ),
        (7, 6, 19, 55)
    );
    assert_eq!(
        p.featured, p.ssr_salvager,
        "Regular: the pity gives any SSR"
    );
    let cowgirl = d.gacha.banner(103006).unwrap();
    assert!(cowgirl.open_at(now) && !d.gacha.banner(103007).unwrap().open_at(now));
    let p = Pools::of(d, cowgirl, now);
    assert_eq!(p.featured, [302003], "Millia");
    assert_eq!(p.ssr_salvager.len(), 7);
    assert_eq!((regular.cost_item, regular.ten_cost), (104, 10));
    let beginner = d.gacha.banner(1000).unwrap();
    assert_eq!((beginner.ten_cost, beginner.max_times), (8, Some(50)));
}

/// Regular Recruitment alone has a full pick: 300 pulls for any SSR Salvager its pity gives.
#[test]
fn one_banner_has_a_full_pick() {
    let gacha = &game_data().gacha;
    let with: Vec<_> = (gacha.banners.iter())
        .filter_map(|b| Some((b.id, b.full_pick?)))
        .collect();
    let pick = FullPick {
        pulls: 300,
        pool: 500,
    };
    assert_eq!(with, [(2000, pick)]);
    let now = bugfield::log::unix_now();
    let choices = gacha.pool_items(pick.pool, now);
    assert_eq!(choices.len(), 7);
    let regular = gacha.banner(2000).unwrap();
    assert_eq!(choices, Pools::of(game_data(), regular, now).ssr_salvager);
}

/// Under the luck buff the SSR Salvager rate gains the buff's 0.5 points (1% -> 1.5%), taken
/// from the SR Footage: every boundary moves up by it, nothing else changes.
#[test]
fn luck_widens_only_the_ssr_salvager_rate() {
    let luck = game_data()
        .gacha
        .luck
        .expect("Player_GachaRate_Up")
        .ssr_bonus;
    assert!(
        (luck - 0.005).abs() < 1e-12,
        "Buff 1000's 0.5 points: {luck}"
    );
    let ssr = Tier::SsrSalvager { featured: true };
    let cases = [
        (0.0099, ssr, ssr),
        (0.0101, Tier::SrSalvager, ssr), // Inside the gained half point
        (0.0149, Tier::SrSalvager, ssr),
        (0.0151, Tier::SrSalvager, Tier::SrSalvager),
        (0.0699, Tier::SrSalvager, Tier::SrSalvager),
        (0.0701, Tier::SsrFootage, Tier::SrSalvager), // SR Salvager is still 6 points wide
        (0.0779, Tier::SsrFootage, Tier::SsrFootage),
        (0.0781, Tier::SrFootage, Tier::SsrFootage), // SSR Footage still 0.8 wide
        (0.0829, Tier::SrFootage, Tier::SsrFootage),
        (0.0831, Tier::SrFootage, Tier::SrFootage),
        (0.9999, Tier::SrFootage, Tier::SrFootage),
    ];
    for (roll, plain, lucky) in cases {
        assert_eq!(
            tier(&mut fresh(), false, roll, 0.2, 0.0),
            plain,
            "roll {roll}"
        );
        assert_eq!(
            tier(&mut fresh(), false, roll, 0.2, luck),
            lucky,
            "lucky roll {roll}"
        );
    }
    // A limited banner's 50/50 and the pity are as without it.
    let lost = Tier::SsrSalvager { featured: false };
    assert_eq!(tier(&mut fresh(), true, 0.012, 0.7, luck), lost);
    let mut at_pity = PityRow {
        ssr_left: 1,
        ..fresh()
    };
    assert_eq!(tier(&mut at_pity, true, 0.9, 0.9, luck), ssr);
}
