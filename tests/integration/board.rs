//! Notices on the game's login screen and in the launcher's news, as the dispatch answers
//! them (get_notice_list) and serves their pictures (/Notices/<file>).

use std::io::{Read, Write};
use std::net::SocketAddr;

use bugfield::log::{Log, unix_now};
use bugfield::store::board::{BoardText, ENGLISH, NewBoardNotice};
use bugfield::store::{Db, StoreHandle};
use serde_json::{Value, json};

use crate::common::{settings, shared_data};

const JAPANESE: i64 = 3;
const PICTURES: &str = "http://127.0.0.1:18881/Notices";

/// A dispatch over a database holding `notices`, its runtime folder `var` (notice pictures in
/// `var/notices/`), with [public] notice_pictures set unless `pictures` is None.
async fn dispatch(
    notices: &[NewBoardNotice],
    var: &std::path::Path,
    pictures: Option<&str>,
) -> (bugfield::server::Running, SocketAddr) {
    let mut db = Db::open_in_memory().unwrap();
    for n in notices {
        db.transaction(|db| db.add_board_notice(n)).unwrap();
    }
    let mut st = settings();
    st.var = var.to_path_buf();
    st.listen
        .insert("pay".into(), "127.0.0.1:0".parse().unwrap());
    match pictures {
        Some(p) => st.public.insert("notice_pictures".into(), p.into()),
        None => st.public.remove("notice_pictures"),
    };
    let running =
        bugfield::server::start_with(st, shared_data(), Log::null(), StoreHandle::start(db))
            .await
            .unwrap();
    let addr = running.bound["dispatch"];
    (running, addr)
}

/// Sends one request; returns the status line, the head and the body.
async fn ask(addr: SocketAddr, raw: String) -> (String, String, Vec<u8>) {
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        let split = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&all[..split]).to_string();
        let status = head.lines().next().unwrap().to_string();
        (status, head, all[split + 4..].to_vec())
    })
    .await
    .unwrap()
}

/// The game's request: its form as the client sends it.
async fn notice_list(addr: SocketAddr, form: &str) -> Value {
    let raw = format!(
        "POST /dispatch/get_notice_list HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{form}",
        form.len()
    );
    let (status, _, body) = ask(addr, raw).await;
    assert_eq!(status, "HTTP/1.1 200 OK");
    serde_json::from_slice(&body).unwrap()
}

fn form(language: &str) -> String {
    format!(
        "version=1.0&version2=2026-11-25-12-00-00&accountType=1&os=1&lastloginsdkuid=1&language={language}"
    )
}

fn text(language: i64, title: &str, picture: Option<(&str, i64)>) -> BoardText {
    BoardText {
        language,
        title: title.into(),
        body: format!("{title}: the text"),
        picture: picture.map(|(f, h)| (f.into(), h)),
    }
}

fn running(sort: i64, popup: bool, texts: Vec<BoardText>) -> NewBoardNotice {
    let now = unix_now();
    NewBoardNotice {
        sort,
        start: now - 60,
        end: now + 3600,
        popup,
        updated: now - 30,
        texts,
    }
}

/// Each notice as the game reads it: one part, the picture above the text, times in seconds,
/// the order, the popup flag, the language shown; serverTime beside the list.
#[tokio::test]
async fn the_list_reads_as_the_game_expects() {
    let dir = tempfile::tempdir().unwrap();
    let news = running(
        2,
        true,
        vec![text(ENGLISH, "Maintenance", Some(("banner.png", 232)))],
    );
    let (_r, addr) = dispatch(std::slice::from_ref(&news), dir.path(), Some(PICTURES)).await;
    let before = unix_now();
    let got = notice_list(addr, &form("1")).await;
    let server_time = got["serverTime"].as_i64().unwrap();
    assert!((before..=unix_now()).contains(&server_time), "{got}");
    let id = &got["data"][0]["noticeId"];
    assert_eq!(
        got["data"],
        json!([{
            "noticeId": id,
            "oriNoticeId": id,
            "title": "Maintenance",
            "content": [{
                "orderId": 1,
                "text": "Maintenance: the text",
                "imageUrl": format!("{PICTURES}/banner.png"),
                "imageHeight": 232,
            }],
            "startTime": news.start,
            "endTime": news.end,
            "lastUpdTime": news.updated,
            "orderId": 2,
            "beforeLoginPopup": true,
            "language": 1,
        }])
    );
}

/// The language the game asks, else English; a form without one or with no number: English.
#[tokio::test]
async fn each_notice_comes_in_the_language_asked_or_english() {
    let dir = tempfile::tempdir().unwrap();
    let notices = [
        running(
            1,
            false,
            vec![
                text(ENGLISH, "News", None),
                text(JAPANESE, "お知らせ", None),
            ],
        ),
        running(2, false, vec![text(ENGLISH, "Rules", None)]),
    ];
    let (_r, addr) = dispatch(&notices, dir.path(), Some(PICTURES)).await;
    let titles = |v: &Value| -> Vec<(String, i64)> {
        v["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                (
                    n["title"].as_str().unwrap().into(),
                    n["language"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    let ja = [
        ("お知らせ".to_string(), JAPANESE),
        ("Rules".into(), ENGLISH),
    ];
    let en = [("News".to_string(), ENGLISH), ("Rules".into(), ENGLISH)];
    assert_eq!(titles(&notice_list(addr, &form("3")).await), ja);
    assert_eq!(titles(&notice_list(addr, &form("1")).await), en);
    assert_eq!(
        titles(&notice_list(addr, &form("2")).await),
        en,
        "no Chinese text"
    );
    for odd in [
        "version=1.0",
        "language=",
        "language=x",
        "language=99999999999999999999",
        "",
    ] {
        assert_eq!(titles(&notice_list(addr, odd).await), en, "{odd:?}");
    }
}

/// Only notices running now are listed, in their order; with none the list is empty.
#[tokio::test]
async fn only_running_notices_are_listed_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let now = unix_now();
    let mut over = running(0, false, vec![text(ENGLISH, "over", None)]);
    (over.start, over.end) = (now - 100, now - 10);
    let mut coming = running(0, false, vec![text(ENGLISH, "coming", None)]);
    (coming.start, coming.end) = (now + 100, now + 200);
    let notices = [
        over,
        running(5, false, vec![text(ENGLISH, "later", None)]),
        coming,
        running(1, false, vec![text(ENGLISH, "first", None)]),
    ];
    let (_r, addr) = dispatch(&notices, dir.path(), Some(PICTURES)).await;
    let got = notice_list(addr, &form("1")).await;
    let titles: Vec<&str> = got["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["first", "later"]);

    let (_r2, empty) = dispatch(&[], dir.path(), Some(PICTURES)).await;
    let got = notice_list(empty, &form("1")).await;
    assert_eq!(got["data"], json!([]));
    assert!(got["serverTime"].is_i64());
}

/// Without [public] notice_pictures a notice is listed without its picture.
#[tokio::test]
async fn without_a_picture_address_notices_have_no_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let notices = [running(
        1,
        false,
        vec![text(ENGLISH, "News", Some(("banner.png", 100)))],
    )];
    let (_r, addr) = dispatch(&notices, dir.path(), None).await;
    let got = notice_list(addr, &form("1")).await;
    assert_eq!(
        got["data"][0]["content"],
        json!([{"orderId": 1, "text": "News: the text"}])
    );
}

/// PNG and JPEG pictures in <var>/notices/ are served with their type; nothing else is.
#[tokio::test]
async fn notice_pictures_are_served_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let notices_dir = dir.path().join("notices");
    std::fs::create_dir_all(notices_dir.join("folder.png")).unwrap();
    for (name, bytes) in [
        ("banner.png", b"png bytes".as_slice()),
        ("photo.JPG", b"jpeg bytes"),
        ("photo.jpeg", b"jpeg bytes"),
        ("art.webp", b"webp bytes"),
        ("notes.txt", b"text"),
        (".hidden.png", b"hidden"),
    ] {
        std::fs::write(notices_dir.join(name), bytes).unwrap();
    }
    std::fs::write(dir.path().join("secret.png"), b"outside").unwrap();
    let (running, addr) = dispatch(&[], dir.path(), Some(PICTURES)).await;
    let get = |path: &str| {
        let raw = format!("GET {path} HTTP/1.1\r\nConnection: close\r\n\r\n");
        ask(addr, raw)
    };
    for (path, kind, bytes) in [
        ("/Notices/banner.png", "image/png", b"png bytes".as_slice()),
        ("/Notices/photo.JPG", "image/jpeg", b"jpeg bytes"),
        ("/Notices/photo.jpeg", "image/jpeg", b"jpeg bytes"),
    ] {
        let (status, head, body) = get(path).await;
        assert_eq!(status, "HTTP/1.1 200 OK", "{path}");
        assert!(
            head.contains(&format!("Content-Type: {kind}\r\n")),
            "{path}: {head}"
        );
        assert_eq!(body, bytes, "{path}");
    }
    for path in [
        "/Notices/art.webp", // The game loads only PNG and JPEG
        "/Notices/notes.txt",
        "/Notices/.hidden.png",
        "/Notices/../secret.png",
        "/Notices/%2e%2e/secret.png",
        "/Notices/",
        "/Notices/noextension",
        "/Notices/a/banner.png",
    ] {
        let (status, _, _) = get(path).await;
        assert_eq!(status, "HTTP/1.1 404 Not Found", "{path}");
    }
    let (status, _, _) = get("/Notices/missing.png").await;
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    let (status, _, _) = get("/Notices/folder.png").await;
    assert_eq!(status, "HTTP/1.1 404 Not Found", "a folder is no picture");

    // The pay service serves no pictures.
    let pay = running.bound["pay"];
    let raw = "GET /Notices/banner.png HTTP/1.1\r\nConnection: close\r\n\r\n".to_string();
    assert_eq!(ask(pay, raw).await.0, "HTTP/1.1 404 Not Found");
}
