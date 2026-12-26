//! The Photo Wall: what an upload keeps and shows, what is refused with nothing left behind, the
//! limits, the lists and searches, likes and favourites, titles, copied dyes, reports, and that
//! a photo taken down leaves nothing.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use bugfield::game::mail::OUTBOX_EVERY_S;
use bugfield::game::photos::BAD_FILES;
use bugfield::proto::Message;
use bugfield::proto::pb::{
    PhotoOperateType as Do, PhotoSearchTextType as Look, PhotoSearchType as Tab,
};
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow};
use rusqlite::Connection;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::common::bucket::FakeBucket;
use crate::common::{
    BATTLE_WEAPON_INSTANCE, CHAR, Client, OUTFIT, TestServer, give, give_outfit, held_in, login,
    login_main, next_named, reply_named, server_on_settings, settings, try_named, wear_badge,
};

const PICTURE: &[u8] = include_bytes!("../files/photo.webp");
const UNLOCK: u32 = 100_000_044;
const STARSTONE: u32 = 102;
/// Every code given is above this one.
const FIRST_CODE: i64 = 10_000_000;
const NONE: [i64; 0] = [];

/// A server with its database and pictures in `var`, everyone with the Photo Wall open.
async fn wall(
    var: &Path,
    names: &[&str],
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> (TestServer, Vec<(PlayerRow, String)>) {
    let mut settings = settings();
    settings.var = var.into();
    settings.photos.max_mb = 1;
    let db = Db::open(&settings.db_path()).unwrap();
    server_on_settings(db, names, settings, |db, rows| {
        for row in rows {
            give(db, row.player_id, UNLOCK, 1);
        }
        prepare(db, rows);
    })
    .await
}

async fn log_in(srv: &TestServer, player: &(PlayerRow, String)) -> Client {
    login(srv.gate, &player.0, &player.1).await.0
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

fn new_photo(title: &str) -> pb::UploadPhotoShareReq {
    pb::UploadPhotoShareReq {
        file: PICTURE.into(),
        title: title.into(),
        ..Default::default()
    }
}

async fn send_photo(c: &mut Client, req: &pb::UploadPhotoShareReq) -> pb::UploadPhotoShareRsp {
    ask(c, req).await
}

/// Puts a photo up; its code.
async fn upload(c: &mut Client, title: &str) -> i64 {
    let rsp = send_photo(c, &new_photo(title)).await;
    assert_eq!(rsp.status, Status::Ok as i32, "{title}");
    rsp.info.unwrap().code
}

async fn page(c: &mut Client, tab: Tab, from: u32, to: u32) -> pb::PhotoShareSearchRsp {
    let req = pb::PhotoShareSearchReq {
        search_type: tab as i32,
        start_index: from,
        end_index: to,
        ..Default::default()
    };
    ask(c, &req).await
}

fn codes(rsp: &pb::PhotoShareSearchRsp) -> Vec<i64> {
    assert_eq!(rsp.status, Status::Ok as i32);
    rsp.photos.iter().map(|p| p.code).collect()
}

async fn list(c: &mut Client, tab: Tab) -> Vec<i64> {
    codes(&page(c, tab, 0, 20).await)
}

async fn find(c: &mut Client, how: Look, text: &str) -> pb::PhotoShareSearchRsp {
    let req = pb::PhotoShareSearchReq {
        search_type: Tab::Search as i32,
        text_type: how as i32,
        text: text.into(),
        end_index: 20,
        ..Default::default()
    };
    ask(c, &req).await
}

async fn detail(c: &mut Client, code: i64) -> pb::PhotoShareDetailRsp {
    let req = pb::PhotoShareDetailReq {
        code,
        ..Default::default()
    };
    ask(c, &req).await
}

async fn info(c: &mut Client, code: i64) -> pb::PhotoDetailInfo {
    detail(c, code).await.info.expect("a photo")
}

async fn operate(c: &mut Client, code: i64, what: Do) -> Status {
    let req = pb::OperatePhotoShareReq {
        code,
        operate_type: what as i32,
        ..Default::default()
    };
    let rsp: pb::OperatePhotoShareRsp = ask(c, &req).await;
    rsp.status.try_into().unwrap()
}

/// The names of the files kept, both folders, sorted.
fn files(var: &Path) -> Vec<String> {
    let names = |folder: &str| {
        let found = std::fs::read_dir(var.join("photos").join(folder));
        let files = found.into_iter().flatten().map(|e| e.unwrap());
        let files = files.filter(|e| e.file_type().unwrap().is_file());
        files
            .map(|e| format!("{folder}{}", e.file_name().to_str().unwrap()))
            .collect::<Vec<_>>()
    };
    let mut all = [names(""), names("thumb/")].concat();
    all.sort();
    all
}

fn files_of(codes: &[i64]) -> Vec<String> {
    let both = |c: &i64| [format!("{c}"), format!("thumb/{c}")];
    let mut all: Vec<String> = codes.iter().flat_map(both).collect();
    all.sort();
    all
}

/// The same in a bucket.
fn in_bucket(codes: &[i64]) -> Vec<String> {
    let files = files_of(codes);
    files.iter().map(|f| format!("photos/{f}")).collect()
}

/// Waits until something the server does a moment later is so, up to ten seconds on a busy
/// computer.
async fn becomes<T: PartialEq + std::fmt::Debug>(now: impl Fn() -> T, wanted: T) {
    for _ in 0..500 {
        if now() == wanted {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(now(), wanted);
}

/// Waits until the pictures kept are these: they are removed a moment after their photo.
async fn files_become(var: &Path, wanted: &[String]) {
    becomes(|| files(var), wanted.to_vec()).await;
}

/// Waits until every removed photo is done with, a moment after its pictures are gone.
async fn trash_is_empty(var: &Path) {
    becomes(|| rows(var, "photo_trash"), 0).await;
}

/// GET: the status line, the head and the body.
async fn get(addr: SocketAddr, path: &str) -> (String, String, Vec<u8>) {
    let mut sock = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nConnection: close\r\n\r\n");
    sock.write_all(request.as_bytes()).await.unwrap();
    sock.shutdown().await.unwrap();
    let mut all = vec![];
    sock.read_to_end(&mut all).await.unwrap();
    let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(all[..end].to_vec()).unwrap();
    let status = head.lines().next().unwrap().to_owned();
    (status, head, all[end + 4..].to_vec())
}

/// The database as an operator's tool opens it beside the server.
fn beside(var: &Path) -> Connection {
    let db = Connection::open(var.join("bugfield.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db
}

fn sql(var: &Path, change: &str) {
    beside(var).execute_batch(change).unwrap();
}

fn rows(var: &Path, table: &str) -> i64 {
    let count = format!("SELECT COUNT(*) FROM {table}");
    beside(var).query_row(&count, [], |r| r.get(0)).unwrap()
}

/// An upload is answered with the photo, everyone sees it at once with who took it and what they
/// wore, and its two pictures are served.
#[tokio::test]
async fn a_photo_is_seen_by_everyone_at_once() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |db, rows| {
        let ann = rows[0].player_id;
        wear_badge(db, ann, CHAR, 5016);
        let stored = db.character(ann, CHAR).unwrap().unwrap();
        let mut ch = pb::Character::decode(stored.as_slice()).unwrap();
        ch.equipment_presets = vec![pb::EquipmentPreset {
            weapon: BATTLE_WEAPON_INSTANCE,
            ..Default::default()
        }];
        db.put_character(ann, CHAR, &ch.encode_to_vec()).unwrap();
    })
    .await;
    let (mut ann, mut ben) = (
        log_in(&srv, &players[0]).await,
        log_in(&srv, &players[1]).await,
    );
    let nothing = page(&mut ann, Tab::New, 0, 8).await;
    assert_eq!(codes(&nothing), NONE);
    assert_eq!((nothing.total_num, nothing.today_upload_limit), (0, 20));

    let camera = pb::CameraParameters {
        camera_version: 3,
        ..Default::default()
    };
    let request = pb::UploadPhotoShareReq {
        tag1: "one".into(),
        tag2: "two".into(),
        tag3: "three".into(),
        camera_param: Some(camera),
        ..new_photo("みんな一緒")
    };
    let answer = send_photo(&mut ann, &request).await;
    assert_eq!(answer.status, Status::Ok as i32);
    let mine = answer.info.unwrap();
    let ann_row = &players[0].0;
    assert!(mine.code > FIRST_CODE);
    let code = mine.code;
    assert_eq!(mine.status, pb::AuditStatus::None as i32);
    assert_eq!(
        (mine.player_id, mine.player_label, mine.player_name.as_str()),
        (ann_row.player_id, ann_row.label, "ann")
    );
    assert_eq!((mine.character_id, mine.badge), (CHAR, 5016));
    assert!(mine.weapon_id > 0 && mine.upload_time > 1_700_000_000);
    let worn: Vec<u32> = mine.outfits.iter().map(|o| o.outfit_id).collect();
    assert_eq!(worn, [OUTFIT]);
    assert_eq!(
        [&mine.title, &mine.tag1, &mine.tag2, &mine.tag3],
        ["みんな一緒", "one", "two", "three"]
    );
    assert_eq!(mine.camera_param, Some(camera));

    // The same for someone else, now in the lists.
    let shown = page(&mut ben, Tab::New, 0, 8).await;
    assert_eq!((shown.total_num, shown.end_index), (1, 1));
    assert_eq!(shown.today_upload_limit, 20, "ben's own uploads");
    let first = &shown.photos[0];
    assert_eq!((first.code, first.player_name.as_str()), (mine.code, "ann"));
    assert_eq!(first.status, pb::AuditStatus::Success as i32);
    let theirs = info(&mut ben, mine.code).await;
    let success = pb::AuditStatus::Success as i32;
    assert_eq!(
        theirs,
        pb::PhotoDetailInfo {
            status: success,
            ..mine
        }
    );
    assert_eq!(page(&mut ann, Tab::New, 0, 8).await.today_upload_limit, 19);

    // The pictures, as the game asks for them; nothing else of the folder.
    assert_eq!(files(var.path()), files_of(&[code]));
    for (path, small) in [("", false), ("thumb/", true)] {
        let (status, head, body) = get(srv.dispatch, &format!("/Photos/{path}{code}")).await;
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert!(head.contains("Content-Type: image/webp\r\n"), "{head}");
        assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        assert_eq!(body == PICTURE, !small);
        assert_eq!(&body[8..12], b"WEBP");
    }
    for path in [
        format!("{}", code + 1),
        String::new(),
        "thumb/".into(),
        format!("{code}.webp"),
        format!("small/{code}"),
        "../bugfield.db".into(),
        "-1".into(),
        format!("+{code}"),
        format!("thumb/thumb/{code}"),
        "9".repeat(23),
    ] {
        let (status, ..) = get(srv.dispatch, &format!("/Photos/{path}")).await;
        assert_eq!(status, "HTTP/1.1 404 Not Found", "{path:?}");
    }
}

/// Each refusal leaves no file and no photo and takes none of the day's uploads.
#[tokio::test]
async fn refused_uploads_leave_nothing() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let with = |change: &dyn Fn(&mut pb::UploadPhotoShareReq)| {
        let mut req = new_photo("title");
        change(&mut req);
        req
    };
    let mut exif = PICTURE.to_vec();
    exif.extend(b"EXIF\x04\0\0\0here");
    let size = exif.len() as u32 - 8;
    exif[4..8].copy_from_slice(&size.to_le_bytes());
    for (req, status, why) in [
        (with(&|r| r.title.clear()), Status::IllegalLen, "no title"),
        (
            with(&|r| r.title = "  ".into()),
            Status::IllegalLen,
            "a blank title",
        ),
        (
            with(&|r| r.title = "あ".repeat(61)),
            Status::IllegalLen,
            "61 characters",
        ),
        (
            with(&|r| r.tag1 = "b".repeat(25)),
            Status::IllegalLen,
            "tag 1",
        ),
        (
            with(&|r| r.tag2 = "b".repeat(25)),
            Status::IllegalLen,
            "tag 2",
        ),
        (
            with(&|r| r.tag3 = "b".repeat(25)),
            Status::IllegalLen,
            "tag 3",
        ),
        (
            with(&|r| r.title = "a\nb".into()),
            Status::IllegalChar,
            "a new line",
        ),
        (
            with(&|r| r.tag2 = "\u{7}".into()),
            Status::IllegalChar,
            "a bell",
        ),
        (
            with(&|r| r.is_activity = true),
            Status::PsActivityNotOpen,
            "for an event",
        ),
        (with(&|r| r.file.clear()), Status::Fail, "no file"),
        (
            with(&|r| r.file = b"\x89PNG\r\n\x1a\n and more".to_vec()),
            Status::Fail,
            "a PNG",
        ),
        (with(&|r| r.file = exif.clone()), Status::Fail, "metadata"),
        (
            pb::UploadPhotoShareReq::default(),
            Status::IllegalLen,
            "nothing",
        ),
    ] {
        let rsp = send_photo(&mut ann, &req).await;
        assert_eq!((rsp.status, rsp.info), (status as i32, None), "{why}");
    }
    let after = page(&mut ann, Tab::MyShare, 0, 8).await;
    assert_eq!((after.total_num, after.today_upload_limit), (0, 20));
    assert_eq!(files(var.path()), Vec::<String>::new());

    // The longest there may be, in characters, not bytes.
    let longest = with(&|r| {
        r.title = "あ".repeat(60);
        r.tag1 = "い".repeat(24);
    });
    let rsp = send_photo(&mut ann, &longest).await;
    assert_eq!(rsp.status, Status::Ok as i32);
}

/// Without its unlock every request of the Photo Wall is closed.
#[tokio::test]
async fn the_photo_wall_opens_with_its_unlock() {
    let var = tempfile::tempdir().unwrap();
    let mut own = settings();
    own.var = var.path().into();
    let db = Db::open_in_memory().unwrap();
    let (srv, players) = server_on_settings(db, &["ann"], own, |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let closed = Status::ModuleClose as i32;
    assert_eq!(send_photo(&mut ann, &new_photo("a")).await.status, closed);
    assert_eq!(page(&mut ann, Tab::New, 0, 8).await.status, closed);
    assert_eq!(detail(&mut ann, FIRST_CODE).await.status, closed);
    assert_eq!(operate(&mut ann, FIRST_CODE, Do::Like).await as i32, closed);
    let rename = pb::ChangePhotoShareTitleReq::default();
    let rsp: pb::ChangePhotoShareTitleRsp = ask(&mut ann, &rename).await;
    assert_eq!(rsp.status, closed);
    let copy = pb::PhotoShareCopyFashionDyeReq::default();
    let rsp: pb::PhotoShareCopyFashionDyeRsp = ask(&mut ann, &copy).await;
    assert_eq!(rsp.status, closed);
}

/// Ten photos up at once and twenty uploads a day; deleting one makes room, but gives no upload
/// back. A player an operator bars uploads nothing.
#[tokio::test]
async fn uploads_have_their_limits() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let mut up = vec![];
    for n in 0..10 {
        up.push(upload(&mut ann, &format!("photo {n}")).await);
    }
    let full = send_photo(&mut ann, &new_photo("one more")).await;
    assert_eq!(full.status, Status::PsUploadLimit as i32);
    for n in 10..20 {
        assert_eq!(operate(&mut ann, up.remove(0), Do::Del).await, Status::Ok);
        up.push(upload(&mut ann, &format!("photo {n}")).await);
    }
    assert_eq!(
        page(&mut ann, Tab::MyShare, 0, 8).await.today_upload_limit,
        0
    );
    assert_eq!(operate(&mut ann, up.remove(0), Do::Del).await, Status::Ok);
    let spent = send_photo(&mut ann, &new_photo("the 21st")).await;
    assert_eq!(spent.status, Status::PsTodayUploadLimit as i32);
    up.reverse();
    assert_eq!(list(&mut ann, Tab::MyShare).await, up, "newest first");
    files_become(var.path(), &files_of(&up)).await;

    // The next day has its own.
    sql(var.path(), "UPDATE photo_days SET day=day-1");
    assert_eq!(
        page(&mut ann, Tab::MyShare, 0, 8).await.today_upload_limit,
        20
    );
    upload(&mut ann, "tomorrow").await;
    assert_eq!(
        page(&mut ann, Tab::MyShare, 0, 8).await.today_upload_limit,
        19
    );

    let mut ben = log_in(&srv, &players[1]).await;
    let id = players[1].0.player_id;
    sql(
        var.path(),
        &format!("INSERT INTO photo_bans VALUES ({id}, 1)"),
    );
    let barred = send_photo(&mut ben, &new_photo("barred")).await;
    assert_eq!(barred.status, Status::Fail as i32);
    sql(var.path(), "DELETE FROM photo_bans");
    upload(&mut ben, "again").await;
}

/// All photos together take [photos] max_mb at most; one deleted makes room again.
#[tokio::test]
async fn the_whole_wall_has_a_size() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let mut ben = log_in(&srv, &players[1]).await;
    let first = upload(&mut ann, "first").await;
    let size = "SELECT bytes FROM photos";
    let bytes: i64 = beside(var.path())
        .query_row(size, [], |r| r.get(0))
        .unwrap();
    let kept = |name: &String| {
        var.path()
            .join("photos")
            .join(name)
            .metadata()
            .unwrap()
            .len()
    };
    assert_eq!(
        bytes,
        files(var.path()).iter().map(kept).sum::<u64>() as i64
    );

    // Room for exactly one more, then none.
    let owner = players[0].0.player_id;
    sql(var.path(), &photo_row(first + 100, owner));
    let others = 1_000_000 - 2 * bytes;
    sql(
        var.path(),
        &format!(
            "UPDATE photos SET bytes={others} WHERE code={}",
            first + 100
        ),
    );
    let last = upload(&mut ben, "the last").await;
    let full = send_photo(&mut ben, &new_photo("too much")).await;
    assert_eq!(full.status, Status::Fail as i32);
    assert_eq!(files(var.path()), files_of(&[first, last]));
    let left = page(&mut ben, Tab::MyShare, 0, 8).await.today_upload_limit;
    assert_eq!(left, 19, "the refused one took none of the day's");
    assert_eq!(operate(&mut ann, first, Do::Del).await, Status::Ok);
    upload(&mut ben, "room again").await;
}

/// After BAD_FILES files that are no pictures of the game even a good one is refused; good ones
/// do not count, nor do refusals for other reasons.
#[tokio::test]
async fn bad_files_run_out() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let bad = pb::UploadPhotoShareReq {
        file: b"no picture".to_vec(),
        ..new_photo("bad")
    };
    for n in 0..BAD_FILES {
        if n == BAD_FILES - 1 {
            upload(&mut ann, "still good").await;
            send_photo(&mut ann, &new_photo("")).await;
        }
        assert_eq!(send_photo(&mut ann, &bad).await.status, Status::Fail as i32);
    }
    let good = send_photo(&mut ann, &new_photo("good")).await;
    assert_eq!(good.status, Status::Fail as i32);
    drop(ann);
    let mut ann = log_in(&srv, &players[0]).await;
    let again = send_photo(&mut ann, &new_photo("after a new login")).await;
    assert_eq!(again.status, Status::Fail as i32);
    upload(&mut log_in(&srv, &players[1]).await, "another player's").await;
}

/// One upload at a time: of several sent together one is taken.
#[tokio::test]
async fn one_upload_is_checked_at_a_time() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    ann.send_together(&[new_photo("a"), new_photo("b"), new_photo("c")])
        .await;
    let mut taken = 0;
    for _ in 0..3 {
        let rsp: pb::UploadPhotoShareRsp = reply_named(&mut ann, "UploadPhotoShareRsp").await.msg();
        taken += usize::from(rsp.status == Status::Ok as i32);
    }
    assert!((1..3).contains(&taken), "{taken} taken");
    assert_eq!(files(var.path()).len(), taken * 2);
}

/// TODAY by today's likes, NEW by age, TOTAL any of them in one order over its pages, one's own
/// and one's favourites; past the end nothing, of the favourites BAD_REQ.
#[tokio::test]
async fn each_list_has_its_order_and_pages() {
    let var = tempfile::tempdir().unwrap();
    let names = ["ann", "ben", "cat"];
    let (srv, players) = wall(var.path(), &names, |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let mut ben = log_in(&srv, &players[1]).await;
    let mut cat = log_in(&srv, &players[2]).await;
    let mut up = vec![];
    for n in 0..5 {
        up.push(upload(&mut ann, &format!("ann {n}")).await);
    }
    up.push(upload(&mut ben, "ben").await);
    let [a, b, c, d, e, f] = up[..] else { panic!() };

    let all = [&mut ann, &mut ben, &mut cat];
    for (at, code) in [(0, d), (1, d), (2, b), (2, a)] {
        let who = &mut *all[at];
        assert_eq!(operate(who, code, Do::Like).await, Status::Ok);
    }
    // A like of another day does not count for today's list, but for the photo.
    assert_eq!(operate(&mut ben, e, Do::Like).await, Status::Ok);
    sql(
        var.path(),
        &format!("UPDATE photo_likes SET day=day-1 WHERE code={e}"),
    );
    let today = page(&mut cat, Tab::Today, 0, 8).await;
    assert_eq!(codes(&today), [d, a, b]);
    let likes = |p: &pb::PhotoPreviewInfo| (p.likes_total, p.likes_status);
    let seen: Vec<_> = today.photos.iter().map(likes).collect();
    assert_eq!(seen, [(2, false), (1, true), (1, true)]);
    assert_eq!(info(&mut cat, e).await.likes_total, 1);

    assert_eq!(list(&mut cat, Tab::New).await, [f, e, d, c, b, a]);
    let second = page(&mut cat, Tab::New, 4, 8).await;
    assert_eq!(codes(&second), [b, a]);
    assert_eq!((second.total_num, second.end_index), (6, 6));
    let past = page(&mut cat, Tab::New, 20, 40).await;
    assert_eq!(
        (codes(&past), past.total_num, past.end_index),
        (vec![], 6, 6)
    );
    assert_eq!(
        codes(&page(&mut cat, Tab::New, 3, 1).await),
        NONE,
        "backwards"
    );

    let first = codes(&page(&mut cat, Tab::Total, 0, 4).await);
    let rest = codes(&page(&mut cat, Tab::Total, 4, 8).await);
    let mut all = [first.clone(), rest].concat();
    assert_eq!(codes(&page(&mut cat, Tab::Total, 1, 4).await), first[1..]);
    all.sort_unstable();
    assert_eq!(all, up);

    assert_eq!(list(&mut ben, Tab::MyShare).await, [f]);
    assert_eq!(list(&mut cat, Tab::MyShare).await, NONE);
    for code in [c, a] {
        assert_eq!(operate(&mut cat, code, Do::Favorite).await, Status::Ok);
    }
    let mut mine = list(&mut cat, Tab::MyFavorite).await;
    mine.sort_unstable();
    assert_eq!(mine, [a, c]);
    let past = page(&mut cat, Tab::MyFavorite, 20, 40).await;
    assert_eq!(past.status, Status::BadReq as i32);
    assert_eq!(past.today_upload_limit, 20);
    assert_eq!(list(&mut ben, Tab::MyFavorite).await, NONE);

    for tab in [Tab::Activity, Tab::ActivityRank] {
        assert_eq!(list(&mut cat, tab).await, NONE);
    }
    assert_eq!(
        page(&mut cat, Tab::None, 0, 8).await.status,
        Status::Fail as i32
    );
    // A photo taken down is gone from the pages that come after.
    assert_eq!(
        operate(&mut ann, first_of(&ann_photos(&up), &first), Do::Del).await,
        Status::Ok
    );
    let rest = codes(&page(&mut cat, Tab::Total, 1, 8).await);
    assert!(rest.len() >= 4);
}

fn ann_photos(up: &[i64]) -> Vec<i64> {
    up[..5].to_vec()
}

fn first_of(own: &[i64], among: &[i64]) -> i64 {
    *among.iter().find(|c| own.contains(c)).unwrap()
}

/// By title or tag, in any case and with any sign in it; by code; by UID. Nothing to look for,
/// letters for a number and searches one upon the other are refused.
#[tokio::test]
async fn searches_find_by_text_code_and_uid() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let sunset = upload(&mut ann, "Sunset 100%").await;
    let tagged = pb::UploadPhotoShareReq {
        tag2: "the SUNset".into(),
        ..new_photo("beach")
    };
    let beach = send_photo(&mut ann, &tagged).await.info.unwrap().code;
    let mut ben = log_in(&srv, &players[1]).await;
    let other = upload(&mut ben, "夕焼け_x").await;
    let (ann_uid, pause) = (
        players[0].0.label.to_string(),
        std::time::Duration::from_millis(1050),
    );
    for (how, text, found) in [
        (Look::Text, " sunset ", vec![beach, sunset]),
        (Look::Text, "%", vec![sunset]),
        (Look::Text, "_", vec![other]),
        (Look::Text, "夕焼け", vec![other]),
        (Look::Text, "' OR 1=1 --", vec![]),
        (Look::Code, &sunset.to_string(), vec![sunset]),
        (Look::Code, "10009999", vec![]),
        (Look::Uid, &ann_uid, vec![beach, sunset]),
        (Look::Uid, "1", vec![]),
    ] {
        let rsp = find(&mut ben, how, text).await;
        assert_eq!(codes(&rsp), found, "{how:?} {text:?}");
        assert_eq!(rsp.total_num as usize, found.len());
        tokio::time::sleep(pause).await;
    }
    let refused = Status::PsSearchFail as i32;
    for (how, text) in [
        (Look::Text, ""),
        (Look::Text, "  "),
        (Look::Code, "abc"),
        (Look::Uid, "-1"),
        (Look::None, "sunset"),
    ] {
        assert_eq!(
            find(&mut ben, how, text).await.status,
            refused,
            "{how:?} {text:?}"
        );
    }
    assert_eq!(
        codes(&find(&mut ben, Look::Text, "sunset").await),
        [beach, sunset]
    );
    let hurried = find(&mut ben, Look::Text, "sunset").await;
    assert_eq!(hurried.status, Status::PsSearchSpeedError as i32);
    assert_eq!(
        codes(&page(&mut ben, Tab::Search, 1, 20).await),
        [sunset],
        "its next page"
    );
}

/// Likes once each, one's own photo too; favourites of others' photos; each taken back; the
/// favourites' limit; and what is not there or not theirs.
#[tokio::test]
async fn likes_and_favourites_count_once() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben", "cat"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let mut ben = log_in(&srv, &players[1]).await;
    let code = upload(&mut ann, "photo").await;
    let state = |i: &pb::PhotoDetailInfo| {
        (
            i.likes_total,
            i.likes_status,
            i.favorite_total,
            i.favorite_status,
        )
    };
    assert_eq!(state(&info(&mut ben, code).await), (0, false, 0, false));
    for (what, status, after) in [
        (Do::LikeCancel, Status::PsLikeFail, (0, false, 0, false)),
        (Do::Like, Status::Ok, (1, true, 0, false)),
        (Do::Like, Status::PsLikeFail, (1, true, 0, false)),
        (Do::FavoriteCancel, Status::BadReq, (1, true, 0, false)),
        (Do::Favorite, Status::Ok, (1, true, 1, true)),
        (Do::Favorite, Status::BadReq, (1, true, 1, true)),
        (Do::LikeCancel, Status::Ok, (0, false, 1, true)),
        (Do::FavoriteCancel, Status::Ok, (0, false, 0, false)),
        (Do::Del, Status::BadReq, (0, false, 0, false)),
        (Do::Move, Status::PsMoveNormalErr, (0, false, 0, false)),
        (Do::None, Status::BadReq, (0, false, 0, false)),
    ] {
        assert_eq!(operate(&mut ben, code, what).await, status, "{what:?}");
        assert_eq!(state(&info(&mut ben, code).await), after, "after {what:?}");
    }
    assert_eq!(
        operate(&mut ann, code, Do::Like).await,
        Status::Ok,
        "her own"
    );
    assert_eq!(
        operate(&mut ann, code, Do::Favorite).await,
        Status::BadReq,
        "her own"
    );
    assert_eq!(
        operate(&mut ann, code, Do::FavoriteCancel).await,
        Status::BadReq
    );
    assert_eq!(state(&info(&mut ben, code).await), (1, false, 0, false));

    for what in [
        Do::Like,
        Do::LikeCancel,
        Do::Favorite,
        Do::FavoriteCancel,
        Do::Del,
    ] {
        assert_eq!(
            operate(&mut ben, 1, what).await,
            Status::PsNotExist,
            "{what:?}"
        );
    }
    for code in [0, 1, -1, i64::MAX] {
        let rsp = detail(&mut ben, code).await;
        assert_eq!((rsp.status, rsp.info), (Status::PsNotExist as i32, None));
    }

    let (owner, fan) = (players[2].0.player_id, players[1].0.player_id);
    for n in 0..299 {
        let other = FIRST_CODE + 1000 + n;
        sql(
            var.path(),
            &format!(
                "{}; INSERT INTO photo_favorites VALUES ({fan}, {other}, 1)",
                photo_row(other, owner)
            ),
        );
    }
    assert_eq!(
        operate(&mut ben, code, Do::Favorite).await,
        Status::Ok,
        "the 300th"
    );
    let last = page(&mut ben, Tab::MyFavorite, 280, 300).await;
    assert_eq!((last.total_num, last.photos.len()), (300, 20));
    let more = upload(&mut ann, "one more").await;
    assert_eq!(
        operate(&mut ben, more, Do::Favorite).await,
        Status::PsFavoriteLimit
    );
}

/// A new title and tags for 50 Starstones, on one's own photo.
#[tokio::test]
async fn a_title_is_changed_for_starstones() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |db, rows| {
        for row in rows {
            give(db, row.player_id, STARSTONE, 60);
        }
    })
    .await;
    let mut ann = log_in(&srv, &players[0]).await;
    let mut ben = log_in(&srv, &players[1]).await;
    let code = upload(&mut ann, "before").await;
    let request = |code, title: &str, tag1: &str| pb::ChangePhotoShareTitleReq {
        code,
        title: title.into(),
        tag1: tag1.into(),
        tag2: "t2".into(),
    };
    let too_long = "x".repeat(61);
    let all = [&mut ann, &mut ben];
    for (at, code, title, tag, status) in [
        (0, code, "", "", Status::IllegalLen),
        (0, code, too_long.as_str(), "", Status::IllegalLen),
        (0, code, "ok", &too_long[..25], Status::IllegalLen),
        (0, code, "a\tb", "", Status::IllegalChar),
        (0, 1, "ok", "", Status::PsNotExist),
        (1, code, "mine now", "", Status::BadReq),
    ] {
        let who = &mut *all[at];
        let rsp: pb::ChangePhotoShareTitleRsp = ask(who, &request(code, title, tag)).await;
        assert_eq!(rsp.status, status as i32, "{title:?} {tag:?}");
        assert!(
            try_named(who, "PackNotice", 100).await.is_none(),
            "nothing paid"
        );
    }
    let rsp: pb::ChangePhotoShareTitleRsp = ask(&mut ann, &request(code, "after", "t1")).await;
    assert_eq!(
        (
            rsp.status,
            rsp.title.as_str(),
            rsp.tag1.as_str(),
            rsp.tag2.as_str()
        ),
        (Status::Ok as i32, "after", "t1", "t2")
    );
    let pack: pb::PackNotice = next_named(&mut ann, "PackNotice").await.msg();
    assert_eq!(held_in(&pack, STARSTONE), 10);
    let poor: pb::ChangePhotoShareTitleRsp = ask(&mut ann, &request(code, "again", "")).await;
    assert_eq!(poor.status, Status::ItemNotEnough as i32);
    let seen = info(&mut ben, code).await;
    assert_eq!((seen.title.as_str(), seen.tag1.as_str()), ("after", "t1"));
}

/// A photo without files.
fn photo_row(code: i64, owner: u32) -> String {
    format!(
        "INSERT INTO photos (code, player_id, uploaded, title, tag1, tag2, tag3, shown, bytes, up) \
         VALUES ({code}, {owner}, 1, 'photo', '', '', '', x'', 0, 1)"
    )
}

/// Changes a player's outfit item in the database.
fn change_outfit(var: &Path, player: u32, item: u32, change: impl FnOnce(&mut pb::Outfit)) {
    let db = beside(var);
    let of = "player_id=?1 AND item_id=?2";
    let read = format!("SELECT data FROM items WHERE {of}");
    let data: Vec<u8> = db.query_row(&read, [player, item], |r| r.get(0)).unwrap();
    let mut info = pb::ItemInfo::decode(data.as_slice()).unwrap();
    let Some(pb::item_info::Item::Outfit(outfit)) = info.item.as_mut() else {
        panic!("{item} is no outfit");
    };
    change(outfit);
    let write = format!("UPDATE items SET data=?3 WHERE {of}");
    db.execute(
        &write,
        rusqlite::params![player, item, info.encode_to_vec()],
    )
    .unwrap();
}

fn dye(red: u32) -> Vec<pb::PosColor> {
    let color = |pos| pb::PosColor {
        pos,
        red,
        green: 7,
        blue: 9,
    };
    vec![color(0), color(3)]
}

/// A dye is copied from what the photo shows, into the chosen open slot of the player's own
/// piece, for 50 Starstones, and counted on the photo. Colours sent along with the request
/// change nothing.
#[tokio::test]
async fn a_dye_is_copied_from_the_photo() {
    const ELSE: u32 = 4_200_641;
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben", "cat"], |db, rows| {
        change_outfit(var.path(), rows[0].player_id, OUTFIT, |o| {
            o.dye_schemes[0].colors = dye(200);
        });
        give(db, rows[1].player_id, STARSTONE, 60);
        give_outfit(db, rows[1].player_id, ELSE);
        let cat = rows[2].player_id;
        sql(
            var.path(),
            &format!("DELETE FROM items WHERE player_id={cat} AND item_id={OUTFIT}"),
        );
        give(db, rows[2].player_id, STARSTONE, 60);
    })
    .await;
    let mut ann = log_in(&srv, &players[0]).await;
    let code = upload(&mut ann, "dyed").await;
    let request = |code, outfit_id, scheme_index, colors| pb::PhotoShareCopyFashionDyeReq {
        code,
        outfit: Some(pb::PhotoShareOutfit {
            outfit_id,
            dye_schemes: Some(pb::OutfitDyeScheme {
                scheme_index,
                colors,
                ..Default::default()
            }),
        }),
        ..Default::default()
    };
    let mut ben = log_in(&srv, &players[1]).await;
    let mut cat = log_in(&srv, &players[2]).await;
    let all = [&mut ann, &mut ben, &mut cat];
    for (at, req, status, why) in [
        (
            1,
            request(1, OUTFIT, 0, vec![]),
            Status::PsNotExist,
            "no photo",
        ),
        (
            1,
            request(code, ELSE, 0, vec![]),
            Status::OutfitTypeDiffer,
            "not in it",
        ),
        (
            1,
            request(code, 0, 0, vec![]),
            Status::OutfitTypeDiffer,
            "no outfit",
        ),
        (
            1,
            request(code, OUTFIT, 1, vec![]),
            Status::OutfitSchemeIndexNotUnlock,
            "closed",
        ),
        (
            0,
            request(code, OUTFIT, 0, vec![]),
            Status::BadReq,
            "her own",
        ),
        (
            2,
            request(code, OUTFIT, 0, vec![]),
            Status::CfgNotFound,
            "not owned",
        ),
    ] {
        let who = &mut *all[at];
        let rsp: pb::PhotoShareCopyFashionDyeRsp = ask(who, &req).await;
        assert_eq!(rsp.status, status as i32, "{why}");
        assert!(
            try_named(who, "PackNotice", 100).await.is_none(),
            "{why}: nothing paid"
        );
    }
    assert_eq!(info(&mut ben, code).await.dye_download_total, 0);

    let rsp: pb::PhotoShareCopyFashionDyeRsp =
        ask(&mut ben, &request(code, OUTFIT, 0, dye(255))).await;
    assert_eq!(rsp.status, Status::Ok as i32);
    let pack: pb::PackNotice = next_named(&mut ben, "PackNotice").await.msg();
    assert_eq!(held_in(&pack, STARSTONE), 10);
    assert_eq!(info(&mut ben, code).await.dye_download_total, 1);
    let poor: pb::PhotoShareCopyFashionDyeRsp =
        ask(&mut ben, &request(code, OUTFIT, 0, vec![])).await;
    assert_eq!(poor.status, Status::ItemNotEnough as i32);
    drop(ben);
    let (_, _, notices) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    let mut kept = crate::common::login_pack(&notices).items.into_iter();
    let kept = kept.find_map(|d| match d.main_item?.item {
        Some(pb::item_info::Item::Outfit(o)) if o.outfit_id == OUTFIT => Some(o.dye_schemes),
        _ => None,
    });
    assert_eq!(kept.unwrap()[0].colors, dye(200));
}

/// A photo is reported for any reason of the game's list, once a player; the reason and what was
/// written are kept. A report of a player, without a photo, stays closed.
#[tokio::test]
async fn photos_can_be_reported() {
    use pb::ReportStatus as Why;
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let mut ben = log_in(&srv, &players[1]).await;
    // As the game sends it from a photo.
    let request = |code, why: i32, reason: &str| pb::ReportReq {
        report_status: why,
        reported_player_id: players[0].0.player_id,
        reported_role_name: "ann".into(),
        code,
        reason: reason.into(),
        ..Default::default()
    };
    let reasons = [
        Why::NickNameViolation,
        Why::ChatViolation,
        Why::Advertisement,
        Why::Fraud,
        Why::ExternalPlugin,
        Why::Sign,
        Why::Other,
        Why::Furniture,
        Why::PhotoShare,
    ];
    let mut up = vec![];
    for why in reasons {
        let code = upload(&mut ann, "photo").await;
        up.push(code);
        for status in [Status::Ok, Status::ReportTimeLimit] {
            let rsp: pb::ReportRsp = ask(&mut ben, &request(code, why as i32, "really")).await;
            assert_eq!(rsp.status, status as i32, "{why:?}");
        }
    }
    let kept = |code: i64| {
        let of = "SELECT kind, reason FROM photo_reports WHERE code=?";
        let row = |r: &rusqlite::Row| Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?));
        beside(var.path()).query_row(of, [code], row).unwrap()
    };
    for (code, why) in up.iter().zip(reasons) {
        assert_eq!(kept(*code), (why as i32, "really".into()));
    }

    let long = upload(&mut ann, "one more").await;
    for (code, why, reason, status) in [
        // Without a photo it is about the player (game::moderation), and not kept as a photo's.
        (0, Why::ChatViolation as i32, "a player", Status::Ok),
        (1, Why::Other as i32, "", Status::PsNotExist),
        (long, 99, "", Status::BadReq),
        (long, -1, "", Status::BadReq),
        (long, Why::Other as i32, &"あ".repeat(1000), Status::Ok),
    ] {
        let rsp: pb::ReportRsp = ask(&mut ben, &request(code, why, reason)).await;
        assert_eq!(rsp.status, status as i32, "{code} {why}");
    }
    assert_eq!(kept(long), (Why::Other as i32, "あ".repeat(200)));
    assert_eq!(rows(var.path(), "photo_reports"), 10);
    let seen = list(&mut ben, Tab::New).await;
    assert_eq!(seen.len(), 10, "they stay until an operator acts");
}

/// A photo its owner deletes leaves nothing: no file, like, favourite or report, and its code is
/// not given again.
#[tokio::test]
async fn a_deleted_photo_leaves_nothing() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann", "ben"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let mut ben = log_in(&srv, &players[1]).await;
    let code = upload(&mut ann, "photo").await;
    for what in [Do::Like, Do::Favorite] {
        assert_eq!(operate(&mut ben, code, what).await, Status::Ok);
    }
    let report = pb::ReportReq {
        report_status: pb::ReportStatus::PhotoShare as i32,
        code,
        ..Default::default()
    };
    let _: pb::ReportRsp = ask(&mut ben, &report).await;
    assert_eq!(operate(&mut ann, code, Do::Del).await, Status::Ok);
    for table in ["photos", "photo_likes", "photo_favorites", "photo_reports"] {
        assert_eq!(rows(var.path(), table), 0, "{table}");
    }
    assert_eq!(operate(&mut ann, code, Do::Del).await, Status::PsNotExist);
    assert_eq!(list(&mut ben, Tab::MyFavorite).await, NONE);
    files_become(var.path(), &[]).await;
    trash_is_empty(var.path()).await;
    let (status, ..) = get(srv.dispatch, &format!("/Photos/{code}")).await;
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    assert!(upload(&mut ann, "next").await > code);
}

/// At the start, an upload that was cut short and pictures without a photo are removed; other
/// files stay.
#[tokio::test]
async fn leftovers_are_removed_at_the_start() {
    let var = tempfile::tempdir().unwrap();
    let folder = var.path().join("photos");
    std::fs::create_dir_all(folder.join("thumb")).unwrap();
    for name in [
        "10000005",
        "thumb/10000006",
        "10000007",
        "thumb/10000007",
        "10000000",
    ] {
        std::fs::write(folder.join(name), b"a picture").unwrap();
    }
    for name in ["notes.txt", "10000005.png"] {
        std::fs::write(folder.join(name), b"not the server's").unwrap();
    }
    let (_srv, _players) = wall(var.path(), &["ann"], |_, rows| {
        let ann = rows[0].player_id;
        sql(var.path(), &photo_row(FIRST_CODE, ann));
        sql(var.path(), &photo_row(10_000_007, ann));
        sql(var.path(), "UPDATE photos SET up=0 WHERE code=10000007");
    })
    .await;
    let stay = ["10000000", "10000005.png", "notes.txt"].map(String::from);
    files_become(var.path(), &stay).await;
    assert_eq!(rows(var.path(), "photos"), 1);
}

/// A photo not up yet is in no list and cannot be opened, but holds its place.
#[tokio::test]
async fn a_photo_is_shown_only_once_its_pictures_are_kept() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let code = upload(&mut ann, "photo").await;
    sql(var.path(), "UPDATE photos SET up=0");
    for tab in [Tab::New, Tab::Total, Tab::MyShare] {
        assert_eq!(list(&mut ann, tab).await, NONE, "{tab:?}");
    }
    let uid = players[0].0.label.to_string();
    for (how, text) in [
        (Look::Text, "photo"),
        (Look::Code, &code.to_string()),
        (Look::Uid, &uid),
    ] {
        assert_eq!(codes(&find(&mut ann, how, text).await), NONE, "{how:?}");
        tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
    }
    assert_eq!(
        detail(&mut ann, code).await.status,
        Status::PsNotExist as i32
    );
    assert_eq!(operate(&mut ann, code, Do::Like).await, Status::PsNotExist);
}

/// What an operator deletes in the database is gone for the players at once, its pictures too
/// after the next look (here: after another deletion).
#[tokio::test]
async fn an_operators_deletion_removes_the_pictures() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = wall(var.path(), &["ann"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    let [bad, own, stays] = [
        upload(&mut ann, "bad").await,
        upload(&mut ann, "own").await,
        upload(&mut ann, "stays").await,
    ];
    sql(var.path(), &format!("DELETE FROM photos WHERE code={bad}"));
    assert_eq!(list(&mut ann, Tab::New).await, [stays, own]);
    assert_eq!(operate(&mut ann, own, Do::Del).await, Status::Ok);
    files_become(var.path(), &files_of(&[stays])).await;
}

/// The same wall with its pictures in a bucket: kept there and nowhere else, not given out by
/// this server, removed with their photo. An upload the bucket refuses leaves nothing, and what
/// could not be removed is tried again.
#[tokio::test]
async fn pictures_can_be_kept_in_a_bucket() {
    let var = tempfile::tempdir().unwrap();
    let bucket = FakeBucket::start().await;
    bucket
        .state()
        .files
        .insert("photos/10000001".into(), b"left over".to_vec());
    let mut own = settings();
    own.var = var.path().into();
    own.photos.bucket = Some(bucket.settings(var.path()));
    let db = Db::open(&own.db_path()).unwrap();
    let (srv, players) = server_on_settings(db, &["ann"], own, |db, rows| {
        give(db, rows[0].player_id, UNLOCK, 1);
    })
    .await;
    let mut ann = log_in(&srv, &players[0]).await;
    let become_these = async |wanted: Vec<String>| becomes(|| bucket.names(), wanted).await;
    become_these(vec![]).await;

    let code = upload(&mut ann, "photo").await;
    assert_eq!(bucket.names(), in_bucket(&[code]));
    assert!(!var.path().join("photos").exists());
    let (status, ..) = get(srv.dispatch, &format!("/Photos/{code}")).await;
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    // The second of the two files fails: the first goes again, the upload counts for nothing.
    bucket.state().failing = Some(("PUT", ""));
    let refused = send_photo(&mut ann, &new_photo("refused")).await;
    assert_eq!(refused.status, Status::Fail as i32);
    bucket.state().failing = None;
    assert_eq!(list(&mut ann, Tab::New).await, [code]);
    assert_eq!(rows(var.path(), "photos"), 1);
    become_these(in_bucket(&[code])).await;
    // Its other file is looked for as well before it is done with.
    trash_is_empty(var.path()).await;

    bucket.state().failing = Some(("DELETE", ""));
    assert_eq!(operate(&mut ann, code, Do::Del).await, Status::Ok);
    assert_eq!(list(&mut ann, Tab::New).await, NONE, "gone for the players");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(
        bucket.names(),
        in_bucket(&[code]),
        "not yet from the bucket"
    );
    assert_eq!(rows(var.path(), "photo_trash"), 1);
    bucket.state().failing = None;
    let next = upload(&mut ann, "next").await;
    assert_eq!(operate(&mut ann, next, Do::Del).await, Status::Ok);
    become_these(vec![]).await;
}

/// A word of the operator's list in a title or tag (game::words): refused, and nothing goes up.
#[tokio::test]
async fn a_listed_word_in_a_title_or_tag_is_refused() {
    let var = tempfile::tempdir().unwrap();
    std::fs::write(var.path().join("words.txt"), "blorp").unwrap();
    let (srv, players) = wall(var.path(), &["ann"], |_, _| {}).await;
    let mut ann = log_in(&srv, &players[0]).await;
    tokio::time::sleep(Duration::from_millis(OUTBOX_EVERY_S * 1000 + 700)).await;
    let tagged = pb::UploadPhotoShareReq {
        tag3: "Blorp".into(),
        ..new_photo("fine")
    };
    for request in [new_photo("my blorp"), tagged] {
        let answer = send_photo(&mut ann, &request).await;
        assert_eq!(answer.status, Status::BadWord as i32, "{:?}", request.title);
    }
    assert_eq!(list(&mut ann, Tab::New).await, NONE);
    upload(&mut ann, "blorps").await;
}
