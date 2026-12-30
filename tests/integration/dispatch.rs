//! The dispatch over HTTP: its connections last while they keep asking and their answers keep
//! moving ([http]); the update check tells each platform its program and names the update
//! host; files it serves itself are notice pictures only (the update files are on the update
//! host).

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use bugfield::config::{BetaDispatch, HttpSettings};
use bugfield::log::Log;
use bugfield::store::{Db, StoreHandle};
use serde_json::Value;

use crate::common::{settings, shared_data};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn get(addr: std::net::SocketAddr, path: &str) -> (String, Vec<u8>) {
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let mut all = Vec::new();
    s.read_to_end(&mut all).unwrap();
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&all[..split]).to_string();
    (
        head.lines().next().unwrap().to_string(),
        all[split + 4..].to_vec(),
    )
}

/// Sends `raw` and reads everything back until the server closes.
///
/// The server may answer and close before all of `raw` is written (a refused request), so a
/// failed write, shutdown or read only ends the exchange: what came back is what callers check.
fn exchange(addr: std::net::SocketAddr, raw: &[u8]) -> Vec<u8> {
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    let _ = s.write_all(raw);
    let _ = s.shutdown(std::net::Shutdown::Write);
    let mut all = Vec::new();
    let _ = s.read_to_end(&mut all);
    all
}

async fn dispatch_over(
    data: &std::path::Path,
) -> (bugfield::server::Running, std::net::SocketAddr) {
    dispatch_waiting(data, HttpSettings::default()).await
}

/// A dispatch over `data` with these [http] limits.
async fn dispatch_waiting(
    data: &std::path::Path,
    http: HttpSettings,
) -> (bugfield::server::Running, std::net::SocketAddr) {
    let mut st = settings();
    st.data = data.to_path_buf();
    st.var = data.to_path_buf();
    st.http = http;
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let running = bugfield::server::start_with(st, shared_data(), Log::null(), store)
        .await
        .unwrap();
    let addr = running.bound["dispatch"];
    (running, addr)
}

/// One second to ask, one second for an answer to move.
fn one_second() -> HttpSettings {
    HttpSettings {
        request_s: 1,
        stall_s: 1,
    }
}

/// Reads one answer to a request without a body: its head and `Content-Length` bytes.
fn read_answer(s: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let len: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; len];
    s.read_exact(&mut body).unwrap();
    (head, body)
}

/// Whether the server closed `s` within `within` without sending anything more.
fn closed_within(s: &mut std::net::TcpStream, within: Duration) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset};
    s.set_read_timeout(Some(within)).unwrap();
    let mut rest = Vec::new();
    match s.read_to_end(&mut rest) {
        Ok(_) => rest.is_empty(),
        Err(e) => matches!(e.kind(), ConnectionReset | ConnectionAborted | BrokenPipe),
    }
}

const REGION: &[u8] = b"GET /dispatch/region_info HTTP/1.1\r\n\r\n";

/// A connection stays open as long as it keeps asking: requests a bit under the limit apart
/// keep it going well past the limit.
#[tokio::test]
async fn a_connection_lasts_while_it_keeps_asking() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_waiting(dir.path(), one_second()).await;
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let started = Instant::now();
        for i in 0..5 {
            s.write_all(REGION).unwrap();
            let (head, body) = read_answer(&mut s);
            assert!(head.starts_with("HTTP/1.1 200 OK"), "{i}: {head}");
            assert!(
                String::from_utf8_lossy(&body).contains("gate_tcp_ip"),
                "{i}"
            );
            std::thread::sleep(Duration::from_millis(600));
        }
        assert!(
            started.elapsed() > Duration::from_secs(3),
            "past three limits"
        );
    })
    .await
    .unwrap();
}

/// A connection that asks nothing for the limit is closed: new, or after an answer.
#[tokio::test]
async fn a_quiet_connection_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_waiting(dir.path(), one_second()).await;
    tokio::task::spawn_blocking(move || {
        let mut new = std::net::TcpStream::connect(addr).unwrap();
        assert!(
            closed_within(&mut new, Duration::from_secs(3)),
            "never asked"
        );

        let mut asked = std::net::TcpStream::connect(addr).unwrap();
        asked.write_all(REGION).unwrap();
        read_answer(&mut asked);
        assert!(
            closed_within(&mut asked, Duration::from_secs(3)),
            "after an answer"
        );
    })
    .await
    .unwrap();
}

/// A request that arrives slower than the limit, a byte at a time, is closed unanswered.
#[tokio::test]
async fn a_request_trickling_in_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_waiting(dir.path(), one_second()).await;
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let started = Instant::now();
        for byte in b"GET /dispatch/region_info HTTP/1.1\r\nX-Slow: "
            .iter()
            .cycle()
        {
            if started.elapsed() > Duration::from_millis(1500) || s.write_all(&[*byte]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            closed_within(&mut s, Duration::from_secs(3)),
            "closed unanswered"
        );
    })
    .await
    .unwrap();
}

/// A big file (a notice picture) read slowly but steadily arrives whole, however much longer
/// than the limits it takes; then the connection goes on.
#[tokio::test]
async fn a_slow_download_that_keeps_moving_arrives_whole() {
    let dir = tempfile::tempdir().unwrap();
    let notices = dir.path().join("notices");
    std::fs::create_dir_all(&notices).unwrap();
    let big: Vec<u8> = (0..24_000_000u32).map(|i| (i * 13 % 251) as u8).collect();
    std::fs::write(notices.join("big.png"), &big).unwrap();
    let (_running, addr) = dispatch_waiting(dir.path(), one_second()).await;
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /Notices/big.png HTTP/1.1\r\n\r\n")
            .unwrap();
        let started = Instant::now();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let mut got = Vec::with_capacity(big.len());
        let mut piece = vec![0u8; 512 * 1024];
        while got.len() < big.len() {
            let want = piece.len().min(big.len() - got.len());
            let n = s.read(&mut piece[..want]).unwrap();
            assert!(n > 0, "cut off at {} of {}", got.len(), big.len());
            got.extend_from_slice(&piece[..n]);
            std::thread::sleep(Duration::from_millis(60));
        }
        assert!(got == big, "every byte");
        assert!(
            started.elapsed() > Duration::from_secs(2),
            "longer than both limits"
        );
        s.write_all(REGION).unwrap();
        assert!(
            read_answer(&mut s).0.starts_with("HTTP/1.1 200 OK"),
            "then the next"
        );
    })
    .await
    .unwrap();
}

/// A download that stops moving (the reader stopped reading) is cut off after the stall
/// limit: the reader gets less than the file, then the end.
#[tokio::test]
async fn a_download_that_stops_moving_is_cut_off() {
    let dir = tempfile::tempdir().unwrap();
    let notices = dir.path().join("notices");
    std::fs::create_dir_all(&notices).unwrap();
    let len = 48_000_000usize;
    std::fs::write(notices.join("big.png"), vec![7u8; len]).unwrap();
    let (_running, addr) = dispatch_waiting(dir.path(), one_second()).await;
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /Notices/big.png HTTP/1.1\r\n\r\n")
            .unwrap();
        let mut first = vec![0u8; 64 * 1024];
        s.read_exact(&mut first).unwrap();
        std::thread::sleep(Duration::from_secs(3)); // Stopped reading
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut rest = Vec::new();
        s.read_to_end(&mut rest).unwrap();
        assert!(
            first.len() + rest.len() < len,
            "cut off: {} of {len}",
            first.len() + rest.len()
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_large_file_arrives_whole_and_the_connection_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let notices = dir.path().join("notices");
    std::fs::create_dir_all(notices.join("folder.png")).unwrap();
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(notices.join("big.png"), &big).unwrap();
    let (_running, addr) = dispatch_over(dir.path()).await;
    let all = tokio::task::spawn_blocking(move || {
        exchange(
            addr,
            b"GET /Notices/big.png HTTP/1.1\r\n\r\n\
              GET /Notices/folder.png HTTP/1.1\r\n\r\n\
              GET /dispatch/region_info HTTP/1.1\r\n\r\n",
        )
    })
    .await
    .unwrap();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
        big.len()
    );
    assert!(all.starts_with(head.as_bytes()));
    assert_eq!(
        &all[head.len()..head.len() + big.len()],
        &big[..],
        "every byte"
    );
    let rest = String::from_utf8_lossy(&all[head.len() + big.len()..]).to_string();
    assert!(
        rest.starts_with("HTTP/1.1 404 Not Found"),
        "a folder is no file: {rest}"
    );
    assert!(
        rest.contains("\"gate_tcp_ip\""),
        "then the next request: {rest}"
    );
}

#[tokio::test]
async fn a_malformed_request_is_answered_400_and_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_over(dir.path()).await;
    let long_line = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(8192));
    let many: String = (0..40).map(|_| "X: y\r\n").collect();
    let cases: Vec<Vec<u8>> = vec![
        long_line.into_bytes(),
        format!("GET / HTTP/1.1\r\n{many}\r\n").into_bytes(),
        b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".to_vec(),
        b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx".to_vec(),
        b"POST / HTTP/1.1\r\nContent-Length: 70000\r\n\r\n".to_vec(),
        b"nonsense\r\n\r\n".to_vec(),
        // A good request first, then a bad one: the good one is answered.
        b"GET /dispatch/get_notice_url_list HTTP/1.1\r\n\r\nGET /\r\n\r\n".to_vec(),
    ];
    for raw in cases {
        let all = tokio::task::spawn_blocking({
            let raw = raw.clone();
            move || exchange(addr, &raw)
        })
        .await
        .unwrap();
        let text = String::from_utf8_lossy(&all).to_string();
        assert!(
            text.ends_with(
                "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
            "{}: {text}",
            String::from_utf8_lossy(&raw[..raw.len().min(60)])
        );
    }
}

/// The dispatch serves notice pictures and nothing else: update files are the update host's,
/// even where a folder of them sits beside the server; names that are not plain go nowhere.
#[tokio::test]
async fn only_notice_pictures_are_served_never_update_files() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("patches/2026-10-24-12-00-58");
    std::fs::create_dir_all(&program).unwrap();
    std::fs::write(program.join("abc.bundle"), b"bundle bytes").unwrap();
    let notices = dir.path().join("notices");
    std::fs::create_dir_all(&notices).unwrap();
    std::fs::write(notices.join("a.png"), b"png bytes").unwrap();
    std::fs::write(notices.join("b.JPEG"), b"jpeg bytes").unwrap();
    std::fs::write(notices.join("c.txt"), b"text").unwrap();
    std::fs::write(dir.path().join("secret.txt"), b"no").unwrap();
    let (_running, addr) = dispatch_over(dir.path()).await;
    let got = tokio::task::spawn_blocking(move || {
        [
            "/Notices/a.png?t=1",
            "/Notices/b.JPEG",
            "/Resources/2026-10-24-12-00-58/abc.bundle",
            "/Resources/2026-10-24-12-00-58/missing.bundle",
            "/patches/2026-10-24-12-00-58/abc.bundle",
            "/Notices/c.txt",
            "/Notices/missing.png",
            "/Notices/../secret.txt",
            "/Notices/..%2Fsecret.txt",
            "/Notices/.hidden.png",
        ]
        .map(|path| get(addr, path))
    })
    .await
    .unwrap();
    assert_eq!(
        (got[0].0.as_str(), got[0].1.as_slice()),
        ("HTTP/1.1 200 OK", &b"png bytes"[..])
    );
    assert_eq!(
        (got[1].0.as_str(), got[1].1.as_slice()),
        ("HTTP/1.1 200 OK", &b"jpeg bytes"[..])
    );
    for (status, body) in &got[2..] {
        assert_eq!(status, "HTTP/1.1 404 Not Found");
        assert!(body.is_empty());
    }
}

/// Posts a dispatch form and reads the JSON answer.
fn post_form(addr: std::net::SocketAddr, path: &str, form: &str) -> serde_json::Value {
    let raw = format!(
        "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{form}",
        form.len()
    );
    let all = exchange(addr, raw.as_bytes());
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    assert!(all.starts_with(b"HTTP/1.1 200 OK"), "{path} {form}");
    serde_json::from_slice(&all[split + 4..]).unwrap()
}

/// A dispatch whose settings have this Android program (or none).
async fn dispatch_for(
    data: &std::path::Path,
    android_program: Option<&str>,
) -> (bugfield::server::Running, std::net::SocketAddr) {
    let mut st = settings();
    st.data = data.to_path_buf();
    st.android_program = android_program.map(String::from);
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let running = bugfield::server::start_with(st, shared_data(), Log::null(), store)
        .await
        .unwrap();
    let addr = running.bound["dispatch"];
    (running, addr)
}

/// Forms as each client sends them (version = its own program, accountType, os).
const PC_FORM: &str = "version=p&version2=x&accountType=16666&os=0&lastloginsdkuid=1";
const ANDROID_FORM: &str = "version=a&version2=x&accountType=17777&os=1&lastloginsdkuid=1";

/// The update check and the region answer tell each platform its own program with the shared
/// content: Android (os 1) its program, PC (os 0) and any other or missing os the PC one.
#[tokio::test]
async fn each_platform_is_told_its_own_program() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_for(dir.path(), Some("a")).await;
    let answers = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for path in ["/dispatch/client_hot_update", "/dispatch/region_info"] {
            for form in [ANDROID_FORM, PC_FORM, "version=p&os=7", "version=p", ""] {
                out.push((
                    path,
                    form,
                    post_form(addr, path, form)["currentVersion"].clone(),
                ));
            }
        }
        out
    })
    .await
    .unwrap();
    for (path, form, version) in answers {
        let want = if form == ANDROID_FORM { "a_c" } else { "p_c" };
        assert_eq!(version, want, "{path} {form}");
    }
}

/// The update check answers as a public server: the test, GM and client error log switches off,
/// and the caller's own address (two callers at two of this computer's addresses).
#[tokio::test]
async fn the_update_check_tells_a_caller_its_own_address() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_for(dir.path(), Some("a")).await;
    for from in ["127.0.0.1", "127.0.0.2"] {
        for form in [PC_FORM, ANDROID_FORM, ""] {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket
                .bind(std::net::SocketAddr::new(from.parse().unwrap(), 0))
                .unwrap();
            let mut caller = socket.connect(addr).await.unwrap();
            let request = format!(
                "POST /dispatch/client_hot_update HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{form}",
                form.len()
            );
            caller.write_all(request.as_bytes()).await.unwrap();
            caller.shutdown().await.unwrap();
            let mut answer = String::new();
            caller.read_to_string(&mut answer).await.unwrap();
            let (_, body) = answer.split_once("\r\n\r\n").unwrap();
            let told: serde_json::Value = serde_json::from_str(body).unwrap();
            assert_eq!(told["ipAddress"], from, "{form}");
            for off in ["isTestServer", "open_gm", "open_error_log", "open_cs"] {
                assert_eq!(told[off], false, "{off} {from} {form}");
            }
        }
    }
}

/// Without an Android program set, an Android client is told the PC program as before.
#[tokio::test]
async fn without_an_android_program_every_client_gets_the_pc_one() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_for(dir.path(), None).await;
    let versions = tokio::task::spawn_blocking(move || {
        [ANDROID_FORM, PC_FORM].map(|form| {
            post_form(addr, "/dispatch/client_hot_update", form)["currentVersion"].clone()
        })
    })
    .await
    .unwrap();
    assert_eq!(versions, ["p_c", "p_c"]);
}

/// The game (its update check, either platform) and the launcher (`/bugfield/launcher`) are
/// both told the update host: [public] hot_oss_url, wherever it is.
#[tokio::test]
async fn the_game_and_the_launcher_are_told_the_update_host() {
    let updates = settings().public["hot_oss_url"].clone();
    assert!(updates.starts_with("https://updates."), "a host of its own");
    let dir = tempfile::tempdir().unwrap();
    let (_running, addr) = dispatch_for(dir.path(), Some("a")).await;
    let (game, launcher) = tokio::task::spawn_blocking(move || {
        let game = [ANDROID_FORM, PC_FORM]
            .map(|form| post_form(addr, "/dispatch/client_hot_update", form)["hotOssUrl"].clone());
        let (status, body) = get(addr, "/bugfield/launcher");
        assert_eq!(status, "HTTP/1.1 200 OK");
        let launcher: serde_json::Value = serde_json::from_slice(&body).unwrap();
        (game, launcher["updates"].clone())
    })
    .await
    .unwrap();
    assert_eq!(game, [updates.as_str(), updates.as_str()]);
    assert_eq!(launcher, updates.as_str());
}

/// A server with a beta dispatch of these contents beside the usual one, over `dir` (its data and
/// var), and an Android program `a`: the server, the usual dispatch, the beta one.
async fn beta_over(
    dir: &std::path::Path,
    content: Option<&str>,
    android_content: Option<&str>,
) -> (
    bugfield::server::Running,
    std::net::SocketAddr,
    std::net::SocketAddr,
) {
    let mut st = settings();
    st.data = dir.to_path_buf();
    st.var = dir.to_path_buf();
    st.android_program = Some("a".into());
    st.beta_dispatch = Some(BetaDispatch {
        listen: "127.0.0.1:0".parse().unwrap(),
        content: content.map(String::from),
        android_content: android_content.map(String::from),
    });
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let running = bugfield::server::start_with(st, shared_data(), Log::null(), store)
        .await
        .unwrap();
    let (usual, beta) = (running.bound["dispatch"], running.bound["beta_dispatch"]);
    assert_ne!(usual, beta);
    (running, usual, beta)
}

/// Each client's `currentVersion` on the update check and the region answer, at `addr`.
fn versions_at(addr: std::net::SocketAddr) -> Vec<(&'static str, &'static str, Value)> {
    let mut out = Vec::new();
    for path in ["/dispatch/client_hot_update", "/dispatch/region_info"] {
        for form in [ANDROID_FORM, PC_FORM, "version=p&os=7", "version=p", ""] {
            out.push((
                path,
                form,
                post_form(addr, path, form)["currentVersion"].clone(),
            ));
        }
    }
    out
}

/// The beta dispatch tells each platform its beta content, the usual content where it has none;
/// the usual dispatch beside it goes on telling every client the usual version.
#[tokio::test]
async fn the_beta_dispatch_tells_each_platform_its_beta_content() {
    for (content, android_content, pc_want, android_want) in [
        (Some("pb"), Some("ab"), "p_pb", "a_ab"),
        (None, Some("ab"), "p_c", "a_ab"),
        (Some("pb"), None, "p_pb", "a_c"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (_running, usual, beta) = beta_over(dir.path(), content, android_content).await;
        let (usual, beta) =
            tokio::task::spawn_blocking(move || (versions_at(usual), versions_at(beta)))
                .await
                .unwrap();
        for (path, form, version) in usual {
            let want = if form == ANDROID_FORM { "a_c" } else { "p_c" };
            assert_eq!(version, want, "usual {path} {form}");
        }
        for (path, form, version) in beta {
            let want = if form == ANDROID_FORM {
                android_want
            } else {
                pc_want
            };
            assert_eq!(
                version, want,
                "beta {path} {form} ({content:?}, {android_content:?})"
            );
        }
    }
}

/// Apart from the version, both dispatches answer alike: the same gate, client log, update host,
/// pay and photo addresses, the launcher's answer, the notices, notice pictures and maintenance.
#[tokio::test]
async fn both_dispatches_lead_to_the_same_server() {
    let dir = tempfile::tempdir().unwrap();
    let notices = dir.path().join("notices");
    std::fs::create_dir_all(&notices).unwrap();
    std::fs::write(notices.join("a.png"), b"png bytes").unwrap();
    let (_running, usual, beta) = beta_over(dir.path(), Some("pb"), Some("ab")).await;
    let maintenance = dir.path().join("maintenance.txt");
    tokio::task::spawn_blocking(move || {
        let without = |mut v: Value| {
            let answer = v.as_object_mut().unwrap();
            answer.remove("currentVersion");
            answer.remove("serverTime");
            v
        };
        let paths = [
            "/dispatch/client_hot_update",
            "/dispatch/region_info",
            "/dispatch/get_notice_list",
        ];
        for closed in [false, true] {
            if closed {
                std::fs::write(&maintenance, "Back soon\n").unwrap();
            }
            for path in paths {
                for form in [ANDROID_FORM, PC_FORM] {
                    let (u, b) = (post_form(usual, path, form), post_form(beta, path, form));
                    assert_eq!(without(u), without(b), "{path} {form} closed {closed}");
                }
            }
            let region = post_form(beta, "/dispatch/region_info", ANDROID_FORM);
            assert_eq!(region["is_server_open"], !closed);
            assert_eq!(region["text"], if closed { "Back soon" } else { "" });
        }
        let gate = settings().public["gate"].clone();
        let region = post_form(beta, "/dispatch/region_info", ANDROID_FORM);
        let told = format!(
            "{}:{}",
            region["gate_tcp_ip"].as_str().unwrap(),
            region["gate_tcp_port"]
        );
        assert_eq!(told, gate);
        for path in [
            "/bugfield/launcher",
            "/Notices/a.png",
            "/Notices/missing.png",
        ] {
            assert_eq!(get(usual, path), get(beta, path), "{path}");
        }
        assert_eq!(
            get(beta, "/Notices/a.png"),
            ("HTTP/1.1 200 OK".into(), b"png bytes".to_vec())
        );
    })
    .await
    .unwrap();
}

/// Without a [beta_dispatch], no beta port is open.
#[tokio::test]
async fn without_a_beta_dispatch_no_beta_port_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let (running, _addr) = dispatch_for(dir.path(), Some("a")).await;
    assert!(!running.bound.contains_key("beta_dispatch"));
    assert!(running.bound.contains_key("dispatch"));
}

/// The server does not start when the beta port is taken, nor with `beta_dispatch` in [listen]
/// (it is a section of its own).
#[tokio::test]
async fn a_beta_dispatch_that_cannot_open_stops_the_server() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut st = settings();
    st.android_program = Some("a".into());
    st.beta_dispatch = Some(BetaDispatch {
        listen: taken.local_addr().unwrap(),
        content: None,
        android_content: Some("ab".into()),
    });
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let Err(e) = bugfield::server::start_with(st, shared_data(), Log::null(), store).await else {
        panic!("started on a taken port");
    };
    assert!(format!("{e:#}").contains("[beta_dispatch] listen"), "{e:#}");

    let mut st = settings();
    st.listen
        .insert("beta_dispatch".into(), "127.0.0.1:0".parse().unwrap());
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let Err(e) = bugfield::server::start_with(st, shared_data(), Log::null(), store).await else {
        panic!("started with beta_dispatch in [listen]");
    };
    assert!(format!("{e:#}").contains("unknown service"), "{e:#}");
}
