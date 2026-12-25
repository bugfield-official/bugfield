//! The word filter's matching (game::words), with made-up words.

use bugfield::game::words::{WORD_MAX, Words};

fn list() -> Words {
    Words::read("blorp\nzz top\nqu\n奇奇\nぽよん\n뿌잉\n")
}

#[test]
fn a_listed_word_becomes_two_stars_however_long_it_is() {
    for (said, read) in [
        ("blorp", "**"),
        ("a blorp, and a Blorp!", "a **, and a **!"),
        ("BLORP", "**"),
        ("ｂｌｏｒｐ", "**"),
        ("qu?", "**?"),
        ("(blorp)", "(**)"),
        ("zz top", "**"),
        ("nothing here", "nothing here"),
        ("", ""),
    ] {
        assert_eq!(list().masked(said), read, "{said:?}");
        assert_eq!(list().found_in(said), said != read, "{said:?}");
    }
}

/// A listed "pt" leaves "option" whole.
#[test]
fn a_word_inside_another_word_stays() {
    assert_eq!(Words::read("pt").masked("an option, pt"), "an option, **");
    for said in [
        "blorps",
        "ablorp",
        "quick",
        "équ",
        "qu9",
        "9qu",
        "zz topping",
    ] {
        assert_eq!(list().masked(said), said);
        assert!(!list().found_in(said), "{said:?}");
    }
}

/// Scripts without spaces between words, and Korean with its endings.
#[test]
fn where_words_are_not_spaced_a_listed_one_is_found_anywhere() {
    for (said, read) in [
        ("很奇奇的", "很**的"),
        ("これはぽよんです", "これは**です"),
        ("뿌잉은", "**은"),
        ("blorpだ", "**だ"),
        ("奇奇abc", "**abc"),
    ] {
        assert_eq!(list().masked(said), read, "{said:?}");
        assert!(list().found_in(said), "{said:?}");
    }
}

#[test]
fn the_longest_of_two_listed_words_counts() {
    let words = Words::read("ab\nab cd\n奇\n奇奇奇");
    assert_eq!(words.masked("ab cd ab"), "** **");
    assert_eq!(words.masked("奇奇奇奇"), "****");
}

#[test]
fn everything_around_a_word_keeps_its_letters() {
    let said = "Ünï ｂｌｏｒｐ 🎉 ＢＬＯＲＰ İstanbul";
    assert_eq!(list().masked(said), "Ünï ** 🎉 ** İstanbul");
}

#[test]
fn a_list_reads_line_by_line() {
    let words = Words::read("\u{FEFF}first\r\n\n  second  \n# third\nFIRST\n");
    assert_eq!(words, Words::read("second\nfirst"));
    assert_eq!(words.len(), 2);
    assert!(words.found_in("first") && words.found_in("second"));
    assert!(!words.found_in("third") && !words.found_in("# third"));
}

#[test]
fn an_empty_list_filters_nothing_and_a_line_too_long_is_left_out() {
    for list in ["", "\n \n", "# only a note", &"x".repeat(WORD_MAX + 1)] {
        let words = Words::read(list);
        assert!(words.is_empty(), "{list:?}");
        assert_eq!(words.masked("anything xx"), "anything xx");
    }
    assert!(!Words::read(&"x".repeat(WORD_MAX)).is_empty());
}
