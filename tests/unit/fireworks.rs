//! When fireworks are, and when players are reminded (gamedata::fireworks).

use bugfield::gamedata::fireworks::DURATION;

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
