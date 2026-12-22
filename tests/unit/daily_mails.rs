//! The day a birthday is celebrated (game::daily_mails).

use bugfield::game::daily_mails::celebrated;

#[test]
fn february_29_is_celebrated_every_year() {
    for (birthday, year, want) in [
        ("2000-05-07", 2026, Some((5, 7))),
        ("2000-12-31", 2027, Some((12, 31))),
        ("2000-02-29", 2028, Some((2, 29))),
        ("2000-02-29", 2026, Some((2, 28))),
        ("", 2026, None),
        ("2000", 2026, None),
        ("2000-05", 2026, None),
        ("a-b-c", 2026, None),
    ] {
        assert_eq!(celebrated(birthday, year), want, "{birthday:?} in {year}");
    }
}
