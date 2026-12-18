//! A new player's name and birthday (game::new_player).

use bugfield::game::new_player::is_birthday;

#[test]
fn a_birthday_is_a_real_date_written_yyyy_mm_dd() {
    for ok in ["1992-01-01", "1999-12-31", "1992-02-29", "2000-02-29"] {
        assert!(is_birthday(ok), "{ok}");
    }
    for bad in [
        "",
        "1992-1-01",
        "1992-01-1",
        "92-01-01",
        "1992/01/01",
        "1992-00-10",
        "1992-13-01",
        "1992-01-00",
        "1992-01-32",
        "1993-02-29",
        "1900-02-29",
        "1992-04-31",
        "1992-01-01 ",
        "+992-01-01",
        "1992-+1-01",
        "１９９２-01-01",
        "1992-01-01T00",
    ] {
        assert!(!is_birthday(bad), "{bad:?}");
    }
}
