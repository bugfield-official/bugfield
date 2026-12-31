//! When fireworks are, and when players are reminded (gamedata::fireworks).

use bugfield::config::FireworksShow;
use bugfield::game::fireworks::{extra_begun, extra_going_on, party_at};
use bugfield::gamedata::fireworks::{DURATION, PARTY};

use crate::common::game_data;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// Midnight on the parties' clock (UTC+9), 2026-12-02.
const MIDNIGHT: i64 = 1_796_137_200;

fn at(hour: i64, minute: i64) -> i64 {
    MIDNIGHT + hour * HOUR + minute * 60
}

/// Every reminder of a day, as (hour, minute) and the hour it names; looked for every second.
fn reminders_of_a_day() -> Vec<((i64, i64), i64)> {
    let fireworks = &game_data().fireworks;
    (MIDNIGHT..MIDNIGHT + DAY)
        .filter_map(|now| {
            let of_day = now - MIDNIGHT;
            assert!(of_day % 60 == 0 || fireworks.reminder(now - 1, now).is_none());
            let named = fireworks.reminder(now - 1, now)?;
            Some(((of_day / HOUR, of_day % HOUR / 60), named))
        })
        .collect()
}

#[test]
fn reminders_come_more_often_towards_a_party() {
    let hourly = (0..12).map(|h| ((h, 0), 20));
    let half_hourly = (12..18).flat_map(|h| [((h, 0), 20), ((h, 30), 20)]);
    let ten = |h: i64, party| (0..6).map(move |i| ((h, i * 10), party));
    let want: Vec<_> = hourly
        .chain(half_hourly)
        .chain(ten(18, 20))
        .chain(ten(19, 20))
        .chain(ten(21, 22))
        .collect();
    assert_eq!(reminders_of_a_day(), want);
}

/// A look that comes late still finds the reminder, once.
#[test]
fn a_late_look_reminds_once() {
    let fireworks = &game_data().fireworks;
    let looks = [at(18, 9), at(18, 10) - 1, at(18, 10) + 4, at(18, 10) + 9];
    let told: Vec<_> = (looks.windows(2))
        .map(|w| fireworks.reminder(w[0], w[1]))
        .collect();
    assert_eq!(told, [None, Some(20), None]);
    let past_the_last = fireworks.reminder(at(19, 50) - 1, at(20, 3));
    assert_eq!(past_the_last, Some(20), "after its window closed");
    assert_eq!(
        fireworks.reminder(at(5, 0), at(5, 0)),
        None,
        "no time passed"
    );
}

/// Parties begin at the first nightfall of the game after 20:00 and 22:00, each once a day.
#[test]
fn two_parties_an_evening() {
    let fireworks = &game_data().fireworks;
    for day in [0, 1, 200] {
        let shift = day * DAY;
        let begun: Vec<i64> = (MIDNIGHT..MIDNIGHT + DAY)
            .filter_map(|now| fireworks.begun(now + shift - 1, now + shift))
            .collect();
        assert_eq!(begun, [at(20, 25) + shift, at(22, 25) + shift]);
    }
    for start in [at(20, 25), at(22, 25)] {
        assert_eq!(start * 48 % DAY, 20 * HOUR, "20:00 in the game");
        for (now, on) in [
            (start - 1, false),
            (start, true),
            (start + DURATION - 1, true),
            (start + DURATION, false),
        ] {
            assert_eq!(fireworks.going_on(now), on.then_some(start));
        }
    }
    assert_eq!(fireworks.going_on(at(12, 0)), None);
}

/// The New Year show of 2026-12-31 to 2027-01-03 16:00 UTC, with its midnight party.
fn new_year() -> FireworksShow {
    FireworksShow {
        party: 10_007,
        from: 1_798_732_800,
        until: 1_798_992_000,
        extra: vec![1_798_732_800],
    }
}

#[test]
fn without_a_show_every_party_is_the_games() {
    for start in [0, 1_798_732_800, 1_798_900_000] {
        assert_eq!(party_at(None, start), PARTY);
    }
}

#[test]
fn a_party_that_starts_while_the_show_runs_is_the_shows() {
    let show = new_year();
    let at = |start| party_at(Some(&show), start);
    assert_eq!(at(show.from), 10_007, "from its first second");
    assert_eq!(
        at(show.from + 2 * DAY + 11 * HOUR + 25 * 60),
        10_007,
        "an evening's party"
    );
    assert_eq!(at(show.until - 1), 10_007, "to its last second");
    assert_eq!(at(show.until), PARTY, "until is not in it");
    assert_eq!(at(show.from - 1), PARTY, "nor before from");
    assert_eq!(at(show.until + DAY), PARTY);
}

#[test]
fn an_extra_party_is_the_shows_outside_its_while_too() {
    let show = FireworksShow {
        extra: vec![1_798_000_000],
        ..new_year()
    };
    assert_eq!(party_at(Some(&show), 1_798_000_000), 10_007);
    assert_eq!(party_at(Some(&show), 1_798_000_001), PARTY);
}

#[test]
fn an_extra_party_begins_once_at_its_time() {
    let show = new_year();
    let midnight = show.extra[0];
    let begun = |since, now| extra_begun(Some(&show), since, now);
    assert_eq!(begun(midnight - 1, midnight), Some(midnight));
    assert_eq!(
        begun(midnight - 5, midnight + 3),
        Some(midnight),
        "a late look"
    );
    assert_eq!(begun(midnight, midnight + 1), None, "only once");
    assert_eq!(begun(midnight - 2, midnight - 1), None, "not before");
    assert_eq!(extra_begun(None, midnight - 1, midnight), None);
}

#[test]
fn an_extra_party_goes_on_for_a_partys_length() {
    let show = new_year();
    let midnight = show.extra[0];
    let on = |now| extra_going_on(Some(&show), now);
    assert_eq!(on(midnight - 1), None);
    assert_eq!(on(midnight), Some(midnight));
    assert_eq!(on(midnight + DURATION - 1), Some(midnight));
    assert_eq!(on(midnight + DURATION), None);
    assert_eq!(extra_going_on(None, midnight), None);
}

#[test]
fn of_two_extra_parties_going_on_the_later_counts() {
    let show = FireworksShow {
        extra: vec![1_000, 1_300],
        ..new_year()
    };
    assert_eq!(extra_going_on(Some(&show), 1_400), Some(1_300));
}

/// Two midnight parties, the second 5 minutes after the first ends: each begins once at its
/// time and goes on its length, with a quiet 5 minutes between them.
#[test]
fn two_extra_parties_one_after_the_other() {
    let first = 1_798_732_800;
    let second = first + DURATION + 300;
    let show = FireworksShow {
        extra: vec![first, second],
        ..new_year()
    };
    let begun = |since, now| extra_begun(Some(&show), since, now);
    assert_eq!(begun(first - 1, first), Some(first));
    assert_eq!(begun(second - 1, second), Some(second));
    assert_eq!(begun(first, second - 1), None, "nothing between them");
    let on = |now| extra_going_on(Some(&show), now);
    assert_eq!(on(first + DURATION - 1), Some(first));
    assert_eq!(on(first + DURATION), None, "the quiet 5 minutes");
    assert_eq!(on(second - 1), None);
    assert_eq!(on(second), Some(second));
    assert_eq!(on(second + DURATION), None);
    assert_eq!(party_at(Some(&show), second), 10_007);
}
