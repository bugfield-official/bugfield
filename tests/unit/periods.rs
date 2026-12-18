use bugfield::game::periods::Period;
use bugfield::gamedata::shop::parse_time;

const TZ: i64 = 28800;

fn at(s: &str) -> i64 {
    parse_time(s, TZ).unwrap()
}

#[test]
fn periods_start_at_four_server_time() {
    let start = |p: Period, now| p.start_at(now, TZ);
    let now = at("2026-11-26 15:30:00"); // A Thursday
    assert_eq!(start(Period::Day, now), at("2026-11-26 04:00:00"), "day");
    assert_eq!(
        start(Period::Day, at("2026-11-26 03:59:59")),
        at("2026-11-25 04:00:00"),
        "before 04:00 is still the day before"
    );
    assert_eq!(
        start(Period::Week, now),
        at("2026-11-23 04:00:00"),
        "week from Monday"
    );
    assert_eq!(
        start(Period::Week, at("2026-11-23 03:00:00")),
        at("2026-11-16 04:00:00"),
        "Monday before 04:00 is the week before"
    );
    assert_eq!(
        start(Period::Month, now),
        at("2026-11-01 04:00:00"),
        "month"
    );
    assert_eq!(
        start(Period::Month, at("2026-03-01 04:00:00")),
        at("2026-03-01 04:00:00")
    );
    assert_eq!(
        start(Period::Month, at("2026-03-01 03:00:00")),
        at("2026-02-01 04:00:00")
    );
    assert_eq!(
        start(Period::Month, at("2028-02-29 23:59:59")),
        at("2028-02-01 04:00:00")
    );
}

/// The calendar day (the shop's daily stock, the day's gifts) starts at 00:00 server time.
#[test]
fn calendar_days_start_at_midnight() {
    let start = |now| Period::CalendarDay.start_at(now, TZ);
    assert_eq!(start(at("2026-11-26 15:30:00")), at("2026-11-26 00:00:00"));
    assert_eq!(start(at("2026-11-26 00:00:00")), at("2026-11-26 00:00:00"));
    assert_eq!(
        start(at("2026-11-25 23:59:59")),
        at("2026-11-25 00:00:00"),
        "a second before midnight is the day before"
    );
    assert_eq!(
        start(at("2026-11-26 03:59:59")),
        at("2026-11-26 00:00:00"),
        "between 00:00 and 04:00: the new calendar day, still the old game day"
    );
    assert_eq!(
        Period::Day.start_at(at("2026-11-26 03:59:59"), TZ),
        at("2026-11-25 04:00:00")
    );
    // Across a month, a year and a leap day.
    assert_eq!(start(at("2026-12-01 00:00:00")), at("2026-12-01 00:00:00"));
    assert_eq!(start(at("2026-11-30 23:59:59")), at("2026-11-30 00:00:00"));
    assert_eq!(start(at("2027-01-01 00:00:01")), at("2027-01-01 00:00:00"));
    assert_eq!(start(at("2026-12-31 23:59:59")), at("2026-12-31 00:00:00"));
    assert_eq!(start(at("2028-02-29 12:00:00")), at("2028-02-29 00:00:00"));
    assert_eq!(start(at("2028-03-01 00:00:00")), at("2028-03-01 00:00:00"));
}

/// Midnight is the server's (the configured time zone), not UTC's.
#[test]
fn calendar_days_follow_the_server_time_zone() {
    let utc_midnight = parse_time("2026-11-26 00:00:00", 0).unwrap();
    assert_eq!(
        Period::CalendarDay.start_at(utc_midnight + 3600, 0),
        utc_midnight,
        "UTC server: 01:00 UTC is the new day"
    );
    assert_eq!(
        Period::CalendarDay.start_at(utc_midnight + 3600, TZ),
        at("2026-11-26 00:00:00"),
        "UTC+8 server: 01:00 UTC is 09:00, that day"
    );
    assert_eq!(
        Period::CalendarDay.start_at(utc_midnight - 8 * 3600 - 1, TZ),
        at("2026-11-25 00:00:00"),
        "UTC+8 server: a second before its midnight"
    );
}

#[test]
fn table_refresh_types() {
    assert_eq!(
        Period::from_refresh(2),
        Some(Period::CalendarDay),
        "daily grids: RefreshTime [24, 0]"
    );
    assert_eq!(Period::from_refresh(3), Some(Period::Week));
    assert_eq!(Period::from_refresh(4), Some(Period::Month));
    assert_eq!(Period::from_refresh(0), None, "never refreshes");
}
