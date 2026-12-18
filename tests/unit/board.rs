//! Notices on the login screen (store::board): which run, in which language, in what order.

use bugfield::store::Db;
use bugfield::store::board::{BoardNotice, BoardText, ENGLISH, NewBoardNotice};

const JAPANESE: i64 = 3;
const KOREAN: i64 = 4;

fn text(language: i64, title: &str) -> BoardText {
    BoardText {
        language,
        title: title.into(),
        body: format!("{title} body"),
        picture: None,
    }
}

fn notice(sort: i64, start: i64, end: i64, texts: Vec<BoardText>) -> NewBoardNotice {
    NewBoardNotice {
        sort,
        start,
        end,
        popup: false,
        updated: 50,
        texts,
    }
}

fn add(db: &mut Db, n: &NewBoardNotice) -> i64 {
    db.transaction(|db| db.add_board_notice(n)).unwrap()
}

fn titles(notices: &[BoardNotice]) -> Vec<&str> {
    notices.iter().map(|n| n.text.title.as_str()).collect()
}

/// A notice runs from its start up to (not at) its end.
#[test]
fn a_notice_runs_from_its_start_until_its_end() {
    let mut db = Db::open_in_memory().unwrap();
    add(&mut db, &notice(1, 100, 200, vec![text(ENGLISH, "News")]));
    for (now, shown) in [
        (99, false),
        (100, true),
        (150, true),
        (199, true),
        (200, false),
    ] {
        let running = db.board_notices(ENGLISH, now).unwrap();
        assert_eq!(running.len(), usize::from(shown), "at {now}");
    }
}

/// Each notice in the language asked; English where it has none; not at all with neither.
#[test]
fn a_notice_is_shown_in_the_language_asked_or_english() {
    let mut db = Db::open_in_memory().unwrap();
    add(
        &mut db,
        &notice(
            1,
            0,
            1000,
            vec![text(ENGLISH, "News"), text(JAPANESE, "お知らせ")],
        ),
    );
    add(&mut db, &notice(2, 0, 1000, vec![text(ENGLISH, "Rules")]));
    add(&mut db, &notice(3, 0, 1000, vec![text(KOREAN, "공지")]));

    let ja = db.board_notices(JAPANESE, 10).unwrap();
    assert_eq!(titles(&ja), ["お知らせ", "Rules"]);
    assert_eq!(
        ja.iter().map(|n| n.text.language).collect::<Vec<_>>(),
        [JAPANESE, ENGLISH],
        "each says which language it is in"
    );
    assert_eq!(
        titles(&db.board_notices(ENGLISH, 10).unwrap()),
        ["News", "Rules"]
    );
    assert_eq!(
        titles(&db.board_notices(KOREAN, 10).unwrap()),
        ["News", "Rules", "공지"]
    );
    assert_eq!(
        titles(&db.board_notices(0, 10).unwrap()),
        ["News", "Rules"],
        "a language no notice has: English, and none without English"
    );
}

/// Lower sort first; equal sorts in the order written.
#[test]
fn notices_come_by_sort_then_as_written() {
    let mut db = Db::open_in_memory().unwrap();
    add(&mut db, &notice(5, 0, 1000, vec![text(ENGLISH, "fifth")]));
    add(&mut db, &notice(1, 0, 1000, vec![text(ENGLISH, "first")]));
    add(
        &mut db,
        &notice(5, 0, 1000, vec![text(ENGLISH, "fifth again")]),
    );
    add(
        &mut db,
        &notice(-2, 0, 1000, vec![text(ENGLISH, "before all")]),
    );
    assert_eq!(
        titles(&db.board_notices(ENGLISH, 10).unwrap()),
        ["before all", "first", "fifth", "fifth again"]
    );
}

/// What was written comes back whole: times, popup, last update, picture and its height.
#[test]
fn a_notice_comes_back_as_written() {
    let mut db = Db::open_in_memory().unwrap();
    let written = NewBoardNotice {
        sort: 3,
        start: 100,
        end: 900,
        popup: true,
        updated: 120,
        texts: vec![BoardText {
            language: ENGLISH,
            title: "Maintenance".into(),
            body: "Back at 10:00.\nThanks for waiting.".into(),
            picture: Some(("banner.png".into(), 232)),
        }],
    };
    let id = add(&mut db, &written);
    let [shown] = db.board_notices(ENGLISH, 500).unwrap().try_into().unwrap();
    assert_eq!(
        shown,
        BoardNotice {
            id,
            sort: 3,
            start: 100,
            end: 900,
            popup: true,
            updated: 120,
            text: written.texts[0].clone(),
        }
    );
}

/// A notice and its texts go in together or not at all.
#[test]
fn a_notice_with_a_language_twice_is_not_written() {
    let mut db = Db::open_in_memory().unwrap();
    let twice = notice(1, 0, 1000, vec![text(ENGLISH, "a"), text(ENGLISH, "b")]);
    assert!(db.transaction(|db| db.add_board_notice(&twice)).is_err());
    assert!(db.board_notices(ENGLISH, 10).unwrap().is_empty());
}
