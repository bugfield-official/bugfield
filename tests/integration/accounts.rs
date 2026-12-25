//! The launcher's account service over HTTPS, as the launcher uses it: register or log in,
//! then a game login token per start, which the gate takes.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use bugfield::auth::rules::set_password;
use bugfield::auth::service::AccountService;
use bugfield::config::{AccountSettings, Settings};
use bugfield::game::banners::EventBanners;
use bugfield::log::Log;
use bugfield::proto::{Status, pb};
use bugfield::store::Db;
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::ServerName;
use rustls::pki_types::pem::PemObject;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio_rustls::TlsConnector;

use crate::common::{
    Client, TestServer, login_main, next_named, server_on_settings, settings, shared_data,
    stock_player,
};

/// A server with the account service on loopback, under a fresh self-signed certificate.
struct Accounts {
    server: TestServer,
    addr: SocketAddr,
    connector: TlsConnector,
    _certs: tempfile::TempDir,
}

async fn accounts_with(adjust: impl FnOnce(&mut Settings), prepare: impl FnOnce(&Db)) -> Accounts {
    let certs = tempfile::tempdir().unwrap();
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let (cert, key) = (certs.path().join("cert.pem"), certs.path().join("key.pem"));
    std::fs::write(&cert, made.cert.pem()).unwrap();
    std::fs::write(&key, made.signing_key.serialize_pem()).unwrap();
    let mut s = settings();
    s.account = Some(AccountSettings {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_port: 18443,
        cert: cert.clone(),
        key,
        device_ttl: 3600,
    });
    adjust(&mut s);
    let (server, _) =
        server_on_settings(Db::open_in_memory().unwrap(), &[], s, |db, _| prepare(db)).await;
    let addr = server.running.bound["account"];
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls::pki_types::CertificateDer::from_pem_file(&cert).unwrap())
        .unwrap();
    let config =
        rustls::ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    Accounts {
        server,
        addr,
        connector: TlsConnector::from(Arc::new(config)),
        _certs: certs,
    }
}

async fn accounts() -> Accounts {
    accounts_with(|_| {}, |_| {}).await
}

impl Accounts {
    /// Sends `raw` (a whole HTTP request) over TLS; returns the status and the JSON body.
    async fn send(&self, raw: &[u8]) -> (u16, Value) {
        let tcp = TcpStream::connect(self.addr).await.unwrap();
        let mut tls = self
            .connector
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        tls.write_all(raw).await.unwrap();
        let mut reply = Vec::new();
        tls.read_to_end(&mut reply).await.unwrap();
        let reply = String::from_utf8(reply).unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        assert!(head.contains("Cache-Control: no-store"), "{head}");
        (status, serde_json::from_str(body).unwrap())
    }

    async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        let body = body.to_string();
        let raw = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        self.send(raw.as_bytes()).await
    }

    async fn register(&self, name: &str, password: &str) -> (u16, Value) {
        self.post(
            "/account/register",
            &json!({"name": name, "password": password}),
        )
        .await
    }

    async fn login(&self, name: &str, password: &str) -> (u16, Value) {
        self.post(
            "/account/login",
            &json!({"name": name, "password": password}),
        )
        .await
    }

    async fn play(&self, device: &Value) -> (u16, Value) {
        self.post("/account/play", &json!({"device": device})).await
    }

    async fn check(&self, device: &Value) -> (u16, Value) {
        self.post("/account/check", &json!({"device": device}))
            .await
    }

    async fn change(&self, device: &Value, password: &str, new_password: &str) -> (u16, Value) {
        self.post(
            "/account/password",
            &change_form(device, password, new_password),
        )
        .await
    }
}

fn change_form(device: &Value, password: &str, new_password: &str) -> Value {
    json!({"device": device, "password": password, "new_password": new_password})
}

fn error(code: &str) -> Value {
    json!({ "error": code })
}

async fn gate_status(gate: SocketAddr, uid: &Value, token: &Value) -> i32 {
    let mut c = Client::connect(gate).await;
    c.send(&pb::VerifyLoginTokenReq {
        sdk_uid: uid.as_str().unwrap().into(),
        login_token: token.as_str().unwrap().into(),
        ..Default::default()
    })
    .await;
    c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>().status
}

#[tokio::test]
async fn a_new_account_plays_with_the_token_its_launcher_gets() {
    let a = accounts().await;
    let (status, made) = a.register("Kai", "a long secret").await;
    assert_eq!(status, 200, "{made}");
    assert_eq!(made["name"], "Kai");
    assert_eq!(made["device"].as_str().unwrap().len(), 64);
    let (status, play) = a.play(&made["device"]).await;
    assert_eq!(status, 200, "{play}");
    assert_eq!((&play["uid"], &play["name"]), (&made["uid"], &made["name"]));
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::Ok as i32
    );
}

#[tokio::test]
async fn the_key_exchange_is_post_quantum() {
    let a = accounts().await;
    let tcp = TcpStream::connect(a.addr).await.unwrap();
    let tls = a
        .connector
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let (_, connection) = tls.get_ref();
    assert_eq!(
        connection.negotiated_key_exchange_group().map(|g| g.name()),
        Some(rustls::NamedGroup::X25519MLKEM768)
    );
    assert_eq!(
        connection.protocol_version(),
        Some(rustls::ProtocolVersion::TLSv1_3)
    );
}

#[tokio::test]
async fn plain_http_gets_no_answer() {
    let a = accounts().await;
    let mut tcp = TcpStream::connect(a.addr).await.unwrap();
    tcp.write_all(b"POST /account/login HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}")
        .await
        .unwrap();
    let mut reply = Vec::new();
    let _ = tcp.read_to_end(&mut reply).await;
    assert!(
        !String::from_utf8_lossy(&reply).contains("HTTP/1.1"),
        "no HTTP over plain TCP"
    );
}

#[tokio::test]
async fn logging_in_gives_a_new_device_and_each_start_a_new_token() {
    let a = accounts().await;
    let (_, made) = a.register("kai", "a long secret").await;
    let (status, logged) = a.login("KAI", "a long secret").await;
    assert_eq!(status, 200, "{logged}");
    assert_eq!(logged["name"], "kai", "the name as registered");
    assert_ne!(logged["device"], made["device"]);
    let (_, first) = a.play(&logged["device"]).await;
    let (_, second) = a.play(&logged["device"]).await;
    assert_ne!(first["token"], second["token"]);
    // One game login per account: the newer token replaces the older.
    assert_eq!(
        gate_status(a.server.gate, &first["uid"], &first["token"]).await,
        Status::InvalidToken as i32
    );
    assert_eq!(
        gate_status(a.server.gate, &second["uid"], &second["token"]).await,
        Status::Ok as i32
    );
    // Both devices work until logged out.
    assert_eq!(a.play(&made["device"]).await.0, 200);
}

#[tokio::test]
async fn a_logged_out_or_unknown_device_cannot_play() {
    let a = accounts().await;
    let (_, made) = a.register("kai", "a long secret").await;
    let (status, out) = a
        .post("/account/logout", &json!({"device": made["device"]}))
        .await;
    assert_eq!((status, out), (200, json!({})));
    assert_eq!(a.play(&made["device"]).await, (401, error("bad-device")));
    assert_eq!(
        a.play(&json!("0".repeat(64))).await,
        (401, error("bad-device"))
    );
    assert_eq!(a.play(&json!("")).await, (401, error("bad-device")));
    // Logging out twice is fine.
    let again = a
        .post("/account/logout", &json!({"device": made["device"]}))
        .await;
    assert_eq!(again.0, 200);
}

/// A check tells the launcher whose login it holds, and neither issues a game login nor ends
/// the one it has.
#[tokio::test]
async fn a_check_tells_who_is_logged_in_and_leaves_the_game_login_alone() {
    let a = accounts().await;
    let (_, made) = a.register("Kai", SECRET).await;
    let (_, play) = a.play(&made["device"]).await;
    assert_eq!(
        a.check(&made["device"]).await,
        (200, json!({"uid": made["uid"], "name": "Kai"})),
        "no token in the answer"
    );
    assert_eq!(a.check(&made["device"]).await.0, 200, "again");
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::Ok as i32,
        "the game login stays"
    );
}

/// A logged-out, unknown or replaced device is refused, so the launcher shows itself logged
/// out; the account's other launchers stay logged in.
#[tokio::test]
async fn a_check_refuses_devices_that_no_longer_log_in() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let (_, other) = a.login("kai", SECRET).await;
    a.post("/account/logout", &json!({"device": made["device"]}))
        .await;
    assert_eq!(a.check(&made["device"]).await, (401, error("bad-device")));
    assert_eq!(a.check(&other["device"]).await.0, 200, "the other launcher");
    assert_eq!(
        a.check(&json!("0".repeat(64))).await,
        (401, error("bad-device"))
    );
    assert_eq!(a.check(&json!("")).await, (401, error("bad-device")));

    let set = a
        .server
        .store
        .call(|db| Ok(set_password(db, "kai", "another long secret").map_err(|e| e.to_string())))
        .await
        .unwrap();
    assert!(set.is_ok());
    assert_eq!(
        a.check(&other["device"]).await,
        (401, error("bad-device")),
        "a new password logs every launcher out"
    );
}

/// A device past its time is refused by a check as by a start.
#[tokio::test]
async fn a_check_refuses_an_expired_device() {
    let a = accounts_with(|s| s.account.as_mut().unwrap().device_ttl = 0, |_| {}).await;
    let (status, made) = a.register("kai", SECRET).await;
    assert_eq!(status, 200, "{made}");
    assert_eq!(a.check(&made["device"]).await, (401, error("bad-device")));
    assert_eq!(a.play(&made["device"]).await, (401, error("bad-device")));
}

#[tokio::test]
async fn guessing_devices_is_held_back() {
    let a = accounts().await;
    for _ in 0..30 {
        assert_eq!(a.play(&json!("x")).await.0, 401);
    }
    assert_eq!(a.play(&json!("x")).await, (429, error("too-many-attempts")));
}

#[tokio::test]
async fn wrong_logins_say_the_same_for_unknown_names() {
    let a = accounts().await;
    a.register("kai", "a long secret").await;
    assert_eq!(
        a.login("kai", "wrong secret").await,
        (401, error("wrong-login"))
    );
    assert_eq!(
        a.login("nobody", "a long secret").await,
        (401, error("wrong-login"))
    );
    assert_eq!(a.login("", "").await, (401, error("wrong-login")));
}

#[tokio::test]
async fn an_account_without_a_password_is_told_so() {
    let a = accounts_with(
        |_| {},
        |db| {
            db.create_account("old").unwrap();
        },
    )
    .await;
    assert_eq!(
        a.login("old", "anything at all").await,
        (403, error("no-password"))
    );
}

#[tokio::test]
async fn an_account_given_a_password_by_the_owner_logs_in() {
    let a = accounts_with(
        |_| {},
        |db| {
            let uid = db.create_account("old").unwrap();
            db.set_password_hash(
                uid,
                &bugfield::auth::rules::hash_password("the owner's choice"),
            )
            .unwrap();
        },
    )
    .await;
    let (status, logged) = a.login("old", "the owner's choice").await;
    assert_eq!(status, 200, "{logged}");
    let (_, play) = a.play(&logged["device"]).await;
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::Ok as i32,
        "its first game login makes its player"
    );
}

#[tokio::test]
async fn too_many_wrong_passwords_hold_the_name_back_from_that_address() {
    let a = accounts().await;
    a.register("kai", "a long secret").await;
    for _ in 0..10 {
        assert_eq!(a.login("kai", "wrong secret").await.0, 401);
    }
    assert_eq!(
        a.login("Kai", "a long secret").await,
        (429, error("too-many-attempts")),
        "even the right password, in any case, until the window passes"
    );
}

#[tokio::test]
async fn a_right_password_clears_the_names_failures() {
    let a = accounts().await;
    a.register("kai", "a long secret").await;
    for _ in 0..9 {
        a.login("kai", "wrong secret").await;
    }
    assert_eq!(a.login("kai", "a long secret").await.0, 200);
    for _ in 0..9 {
        a.login("kai", "wrong secret").await;
    }
    assert_eq!(a.login("kai", "a long secret").await.0, 200);
}

#[tokio::test]
async fn one_address_trying_many_names_is_held_back() {
    let a = accounts().await;
    for i in 0..20 {
        assert_eq!(a.login(&format!("name{i}"), "wrong secret").await.0, 401);
    }
    assert_eq!(
        a.login("fresh", "wrong secret").await,
        (429, error("too-many-attempts"))
    );
}

// --- a player changing their password ------------------------------------------------------

const NEW_SECRET: &str = "a new long secret";

/// The launcher that changes the password stays logged in with a new device; every other
/// launcher is logged out, the game login ends, and only the new password logs in.
#[tokio::test]
async fn a_changed_password_keeps_this_launcher_and_logs_out_the_rest() {
    let a = accounts().await;
    let (_, made) = a.register("Kai", SECRET).await;
    let (_, other) = a.login("kai", SECRET).await;
    let (_, play) = a.play(&other["device"]).await;

    let (status, changed) = a.change(&made["device"], SECRET, NEW_SECRET).await;
    assert_eq!(status, 200, "{changed}");
    assert_eq!(
        (&changed["uid"], &changed["name"]),
        (&made["uid"], &json!("Kai"))
    );
    assert_eq!(changed["device"].as_str().unwrap().len(), 64);
    assert_ne!(changed["device"], made["device"]);

    assert_eq!(
        a.check(&changed["device"]).await.0,
        200,
        "this launcher, newly"
    );
    assert_eq!(
        a.check(&made["device"]).await,
        (401, error("bad-device")),
        "its old device is replaced"
    );
    assert_eq!(
        a.check(&other["device"]).await,
        (401, error("bad-device")),
        "the other launcher"
    );
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::InvalidToken as i32,
        "the game login"
    );
    assert_eq!(a.login("kai", SECRET).await, (401, error("wrong-login")));
    assert_eq!(a.login("kai", NEW_SECRET).await.0, 200);
    let (_, replay) = a.play(&changed["device"]).await;
    assert_eq!(
        gate_status(a.server.gate, &replay["uid"], &replay["token"]).await,
        Status::Ok as i32,
        "this launcher still starts the game"
    );
}

/// A wrong current password changes nothing: every launcher, the game login and the old
/// password keep working.
#[tokio::test]
async fn a_wrong_current_password_changes_nothing() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let (_, other) = a.login("kai", SECRET).await;
    let (_, play) = a.play(&made["device"]).await;
    for wrong in ["wrong secret", "A LONG SECRET", "", NEW_SECRET] {
        assert_eq!(
            a.change(&made["device"], wrong, NEW_SECRET).await,
            (401, error("wrong-password")),
            "{wrong:?}"
        );
    }
    assert_eq!(a.check(&made["device"]).await.0, 200);
    assert_eq!(a.check(&other["device"]).await.0, 200);
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::Ok as i32
    );
    assert_eq!(a.login("kai", SECRET).await.0, 200);
    assert_eq!(
        a.login("kai", NEW_SECRET).await,
        (401, error("wrong-login"))
    );
}

/// The new password follows the rules of registering (8 to 128 characters, not the name in
/// any case), checked against the account's own name; a refused one changes nothing.
#[tokio::test]
async fn the_new_password_follows_the_rules_of_registering() {
    let a = accounts().await;
    let (_, made) = a.register("kaikai", SECRET).await;
    let too_long = "x".repeat(129);
    for refused in ["", "seven77", "KAIKAI", "kaiKai", too_long.as_str()] {
        assert_eq!(
            a.change(&made["device"], SECRET, refused).await,
            (422, error("bad-password")),
            "{refused:?}"
        );
    }
    assert_eq!(a.check(&made["device"]).await.0, 200, "still logged in");
    assert_eq!(
        a.login("kaikai", SECRET).await.0,
        200,
        "the old password stays"
    );

    let (status, at_most) = a.change(&made["device"], SECRET, &"y".repeat(128)).await;
    assert_eq!(status, 200, "128 characters: {at_most}");
    let (status, at_least) = a
        .change(&at_most["device"], &"y".repeat(128), "eight888")
        .await;
    assert_eq!(status, 200, "8 characters: {at_least}");
    let (status, _) = a.change(&at_least["device"], "eight888", "ünïcödé").await;
    assert_eq!(status, 422, "7 characters, however many bytes");
    let (status, _) = a.change(&at_least["device"], "eight888", "ünïcödé!").await;
    assert_eq!(status, 200, "8 characters of 12 bytes");
    assert_eq!(a.login("kaikai", "ünïcödé!").await.0, 200);
}

/// The current password may be given again as the new one: it stays, and every other
/// launcher is logged out.
#[tokio::test]
async fn the_same_password_again_logs_the_other_launchers_out() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let (_, other) = a.login("kai", SECRET).await;
    let (status, changed) = a.change(&made["device"], SECRET, SECRET).await;
    assert_eq!(status, 200, "{changed}");
    assert_eq!(a.check(&other["device"]).await, (401, error("bad-device")));
    assert_eq!(a.check(&changed["device"]).await.0, 200);
    assert_eq!(a.login("kai", SECRET).await.0, 200);
}

/// The device decides whose password changes: another account's password is a wrong one, and
/// that account is untouched.
#[tokio::test]
async fn only_the_launchers_own_account_changes() {
    let a = accounts().await;
    let (_, kai) = a.register("kai", SECRET).await;
    let (_, lee) = a.register("lee", "lee's own secret").await;
    assert_eq!(
        a.change(&lee["device"], SECRET, NEW_SECRET).await,
        (401, error("wrong-password")),
        "kai's password from lee's launcher"
    );
    assert_eq!(a.login("kai", SECRET).await.0, 200);
    assert_eq!(a.login("lee", "lee's own secret").await.0, 200);
    assert_eq!(a.check(&kai["device"]).await.0, 200);

    let (status, changed) = a
        .change(&lee["device"], "lee's own secret", NEW_SECRET)
        .await;
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["name"], "lee");
    assert_eq!(a.login("lee", NEW_SECRET).await.0, 200);
    assert_eq!(a.login("kai", SECRET).await.0, 200, "kai keeps theirs");
    assert_eq!(a.check(&kai["device"]).await.0, 200, "and stays logged in");
}

/// A launcher no longer logged in (logged out, unknown, expired, logged out by another
/// change) cannot change anything, even with the right password.
#[tokio::test]
async fn a_launcher_no_longer_logged_in_cannot_change_the_password() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let (_, other) = a.login("kai", SECRET).await;
    a.post("/account/logout", &json!({"device": made["device"]}))
        .await;
    assert_eq!(
        a.change(&made["device"], SECRET, NEW_SECRET).await,
        (401, error("bad-device")),
        "logged out"
    );
    for unknown in [json!("0".repeat(64)), json!("")] {
        assert_eq!(
            a.change(&unknown, SECRET, NEW_SECRET).await,
            (401, error("bad-device")),
            "{unknown}"
        );
    }
    let (_, third) = a.login("kai", SECRET).await;
    assert_eq!(a.change(&other["device"], SECRET, NEW_SECRET).await.0, 200);
    assert_eq!(
        a.change(&third["device"], NEW_SECRET, "yet another secret")
            .await,
        (401, error("bad-device")),
        "logged out by the other launcher's change"
    );
    assert_eq!(
        a.login("kai", NEW_SECRET).await.0,
        200,
        "nothing changed again"
    );

    let expired = accounts_with(|s| s.account.as_mut().unwrap().device_ttl = 0, |_| {}).await;
    let (_, made) = expired.register("kai", SECRET).await;
    assert_eq!(
        expired.change(&made["device"], SECRET, NEW_SECRET).await,
        (401, error("bad-device")),
        "expired"
    );
    assert_eq!(expired.login("kai", SECRET).await.0, 200);
}

/// An account kept logged in on a launcher but with no password (set to none by hand) is
/// told so, and nothing changes.
#[tokio::test]
async fn an_account_without_a_password_cannot_change_it() {
    let device = bugfield::auth::rules::new_token();
    let issued = device.clone();
    let a = accounts_with(
        |_| {},
        move |db| {
            let uid = db.create_account("old").unwrap();
            db.issue_device(uid, 3600, &issued).unwrap();
        },
    )
    .await;
    assert_eq!(
        a.change(&json!(device), "anything at all", NEW_SECRET)
            .await,
        (403, error("no-password"))
    );
    assert_eq!(
        a.login("old", NEW_SECRET).await,
        (403, error("no-password"))
    );
    assert_eq!(a.check(&json!(device)).await.0, 200, "still logged in");
}

#[tokio::test]
async fn a_password_change_must_name_all_three_fields() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let device = &made["device"];
    for body in [
        json!({}),
        json!({"device": device}),
        json!({"device": device, "password": SECRET}),
        json!({"device": device, "new_password": NEW_SECRET}),
        json!({"password": SECRET, "new_password": NEW_SECRET}),
        json!({"device": device, "password": SECRET, "new_password": 12345678}),
        json!({"device": device, "password": SECRET, "new_password": NEW_SECRET, "name": "lee"}),
    ] {
        assert_eq!(
            a.post("/account/password", &body).await,
            (400, error("bad-request")),
            "{body}"
        );
    }
    assert_eq!(a.login("kai", SECRET).await.0, 200, "nothing changed");
}

// --- the service as seen from several addresses (its requests handed over directly) --------

const SECRET: &str = "a long secret";

fn v4(last: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(203, 0, 113, last))
}

fn v6(text: &str) -> IpAddr {
    IpAddr::V6(text.parse().unwrap())
}

/// A second account service on the test server's store, with limits of its own, to be handed
/// requests from any address.
fn direct(a: &Accounts) -> Arc<AccountService> {
    direct_keeping(a, 3600)
}

/// [`direct`], keeping launchers logged in for `device_ttl` seconds from each use.
fn direct_keeping(a: &Accounts, device_ttl: i64) -> Arc<AccountService> {
    Arc::new(service_on(a, device_ttl))
}

/// [`direct`] that never has a hashing slot free: every answer that needs a password hash
/// is `busy`.
fn always_busy(a: &Accounts) -> Arc<AccountService> {
    Arc::new(service_on(a, 3600).hashing(0, Duration::from_millis(10)))
}

fn service_on(a: &Accounts, device_ttl: i64) -> AccountService {
    let settings = AccountSettings {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_port: 18443,
        cert: "unused".into(),
        key: "unused".into(),
        device_ttl,
    };
    let banners = Arc::new(EventBanners::new(&crate::common::settings(), shared_data()));
    AccountService::new(
        settings,
        3600,
        a.server.store.clone(),
        Log::null(),
        banners,
        a.server.running.game_events(),
    )
}

/// A busy server (no hashing slot in time) counts no registration against the address:
/// more than its five an hour are all told `busy`, none held back.
#[tokio::test]
async fn a_busy_server_counts_no_registration() {
    let a = accounts().await;
    let s = always_busy(&a);
    for i in 0..8 {
        let form = json!({"name": format!("player{i}"), "password": SECRET});
        assert_eq!(
            ask(&s, v4(1), "/account/register", form).await,
            (503, error("busy")),
            "{i}"
        );
    }
    let taken = json!({"name": "kai", "password": SECRET});
    a.register("kai", SECRET).await;
    assert_eq!(
        ask(&s, v4(1), "/account/register", taken).await,
        (409, error("name-taken")),
        "a taken name is answered before any hashing"
    );
}

/// Nor any login: past both the address's twenty and the name's ten, still `busy`.
#[tokio::test]
async fn a_busy_server_counts_no_login() {
    let a = accounts().await;
    a.register("kai", SECRET).await;
    let s = always_busy(&a);
    for i in 0..25 {
        assert_eq!(
            login_from(&s, v4(1), "kai", SECRET).await,
            (503, error("busy")),
            "{i}"
        );
    }
}

async fn ask(s: &AccountService, from: IpAddr, path: &str, body: Value) -> (u16, Value) {
    let answer = s
        .handle("POST", path, body.to_string().as_bytes(), from)
        .await;
    (answer.status, answer.body)
}

async fn login_from(s: &AccountService, from: IpAddr, name: &str, password: &str) -> (u16, Value) {
    let form = json!({"name": name, "password": password});
    ask(s, from, "/account/login", form).await
}

async fn logout_from(s: &AccountService, from: IpAddr, device: &Value) -> u16 {
    ask(s, from, "/account/logout", json!({"device": device}))
        .await
        .0
}

/// Wrong passwords hold a name back only for the address that sent them: nobody can lock a
/// player out by failing on purpose. The address may still try other names.
#[tokio::test]
async fn a_name_is_held_back_for_one_address_never_for_everyone() {
    let a = accounts().await;
    a.register("kai", SECRET).await;
    let s = direct(&a);
    for _ in 0..10 {
        assert_eq!(login_from(&s, v4(1), "kai", "wrong secret").await.0, 401);
    }
    assert_eq!(
        login_from(&s, v4(1), "Kai", SECRET).await,
        (429, error("too-many-attempts"))
    );
    assert_eq!(
        login_from(&s, v4(2), "kai", SECRET).await.0,
        200,
        "another address logs in"
    );
    assert_eq!(
        login_from(&s, v4(1), "nobody", "wrong secret").await.0,
        401,
        "10 of the address's 20 used; the held-back attempt was not counted"
    );
}

/// Addresses in one IPv6 /64 are one address to the limits; the next /64 is another.
#[tokio::test]
async fn an_ipv6_64_network_is_held_back_as_one_address() {
    let a = accounts().await;
    a.register("kai", SECRET).await;
    let s = direct(&a);
    for i in 0..10 {
        let from = v6(&format!("2001:db8::{}", i + 1));
        assert_eq!(login_from(&s, from, "kai", "wrong secret").await.0, 401);
    }
    assert_eq!(
        login_from(&s, v6("2001:db8::ffff"), "kai", SECRET).await.0,
        429
    );
    assert_eq!(
        login_from(&s, v6("2001:db8:0:1::1"), "kai", SECRET).await.0,
        200
    );
}

/// Each attempt is counted before its password is checked: 30 sent at once from one address
/// for one name get 10 answers (the name's limit for an address), the rest are held back.
#[tokio::test]
async fn attempts_sent_together_cannot_pass_a_limit_together() {
    let a = accounts().await;
    a.register("kai", SECRET).await;
    // Ten checks, two at a time: none waits so long that it is told the server is busy.
    let s = Arc::new(service_on(&a, 3600).hashing(2, Duration::from_secs(60)));
    let mut sent = JoinSet::new();
    for _ in 0..30 {
        let s = s.clone();
        sent.spawn(async move { login_from(&s, v4(1), "kai", "wrong secret").await.0 });
    }
    let mut statuses = sent.join_all().await;
    statuses.sort_unstable();
    let count = |status| statuses.iter().filter(|s| **s == status).count();
    assert_eq!((count(401), count(429)), (10, 20), "{statuses:?}");
}

/// A name no account can have (too long, other characters) is a wrong login at once, counted
/// for the address; no count is kept for the name itself.
#[tokio::test]
async fn a_name_outside_the_rules_is_a_wrong_login_for_the_address() {
    let a = accounts().await;
    let s = direct(&a);
    let long = "n".repeat(3000);
    let names = [long.as_str(), "has spaces", "ab", "12345"];
    for i in 0..20 {
        let name = names[i % names.len()];
        assert_eq!(
            login_from(&s, v4(1), name, SECRET).await,
            (401, error("wrong-login")),
            "{i}"
        );
    }
    assert_eq!(login_from(&s, v4(1), "kai", SECRET).await.0, 429);
}

/// Logging out with an unknown device counts as a guess, as playing with one does (one limit
/// for both); logging known devices out never counts.
#[tokio::test]
async fn logging_out_unknown_devices_is_held_back() {
    let a = accounts().await;
    a.register("kai", SECRET).await;
    let s = direct(&a);
    for i in 0..31 {
        let (status, logged) = login_from(&s, v4(2), "kai", SECRET).await;
        assert_eq!(status, 200, "{i}");
        assert_eq!(logout_from(&s, v4(2), &logged["device"]).await, 200, "{i}");
    }
    assert_eq!(
        logout_from(&s, v4(2), &json!("x")).await,
        200,
        "not held back"
    );

    for i in 0..30 {
        assert_eq!(logout_from(&s, v4(1), &json!("x")).await, 200, "{i}");
    }
    assert_eq!(logout_from(&s, v4(1), &json!("x")).await, 429);
    let play = ask(&s, v4(1), "/account/play", json!({"device": "x"})).await;
    assert_eq!(play, (429, error("too-many-attempts")), "the same limit");
}

/// Checking unknown devices counts against the same limit as starting and logging out with
/// them; checking a known device never counts.
#[tokio::test]
async fn checking_unknown_devices_is_held_back() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let s = direct(&a);
    let check = |from, device: &Value| ask(&s, from, "/account/check", json!({"device": device}));
    for i in 0..31 {
        assert_eq!(check(v4(2), &made["device"]).await.0, 200, "{i}");
    }
    assert_eq!(check(v4(2), &json!("x")).await.0, 401, "not held back");

    for i in 0..30 {
        assert_eq!(check(v4(1), &json!("x")).await.0, 401, "{i}");
    }
    assert_eq!(
        check(v4(1), &made["device"]).await,
        (429, error("too-many-attempts")),
        "held back even for a known device until the window passes"
    );
    assert_eq!(
        logout_from(&s, v4(1), &json!("x")).await,
        429,
        "the same limit"
    );
    let play = ask(&s, v4(1), "/account/play", json!({"device": "x"})).await;
    assert_eq!(play, (429, error("too-many-attempts")));
}

/// A check is a use: it keeps the launcher logged in for the service's `device_days` from
/// now, as a start does.
#[tokio::test]
async fn a_check_renews_the_login_from_now() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let check = |s: Arc<AccountService>| {
        let device = made["device"].clone();
        async move {
            ask(&s, v4(1), "/account/check", json!({"device": device}))
                .await
                .0
        }
    };
    assert_eq!(
        check(direct_keeping(&a, 0)).await,
        200,
        "found, then kept for 0 s"
    );
    assert_eq!(
        check(direct(&a)).await,
        401,
        "the check set its end to now: the hour from registering is gone"
    );
}

/// Logging out ends the account's game login too: the token the launcher was given no longer
/// gets into the game.
#[tokio::test]
async fn logging_out_ends_the_game_login() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let (_, play) = a.play(&made["device"]).await;
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::Ok as i32
    );
    let (status, _) = a
        .post("/account/logout", &json!({"device": made["device"]}))
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::InvalidToken as i32
    );
}

/// The owner's new password ends the game login and logs every launcher out.
#[tokio::test]
async fn a_new_password_ends_the_game_login() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let (_, play) = a.play(&made["device"]).await;
    let set = a
        .server
        .store
        .call(|db| Ok(set_password(db, "kai", "another long secret").map_err(|e| e.to_string())))
        .await
        .unwrap();
    assert_eq!(set, Ok("kai".to_owned()));
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::InvalidToken as i32
    );
    assert_eq!(a.play(&made["device"]).await, (401, error("bad-device")));
    assert_eq!(a.login("kai", "another long secret").await.0, 200);
}

#[tokio::test]
async fn registration_checks_the_name_and_password() {
    let a = accounts().await;
    assert_eq!(
        a.register("ab", "a long secret").await,
        (422, error("bad-name"))
    );
    assert_eq!(
        a.register("12345", "a long secret").await,
        (422, error("bad-name"))
    );
    assert_eq!(
        a.register("kai", "short").await,
        (422, error("bad-password"))
    );
    assert_eq!(
        a.register("kaikai", "KAIKAI").await,
        (422, error("bad-password"))
    );
    assert_eq!(a.register("kai", "a long secret").await.0, 200);
    assert_eq!(
        a.register("KAI", "another secret").await,
        (409, error("name-taken"))
    );
    assert_eq!(
        a.login("kai", "another secret").await,
        (401, error("wrong-login")),
        "the taken name keeps its password"
    );
}

#[tokio::test]
async fn one_address_makes_few_accounts() {
    let a = accounts().await;
    for i in 0..5 {
        assert_eq!(
            a.register(&format!("player{i}"), "a long secret").await.0,
            200
        );
    }
    assert_eq!(
        a.register("player5", "a long secret").await,
        (429, error("too-many-attempts"))
    );
}

#[tokio::test]
async fn requests_that_do_not_read_are_refused() {
    let a = accounts().await;
    let get = a
        .send(b"GET /account/login HTTP/1.1\r\nHost: x\r\n\r\n")
        .await;
    assert_eq!(get, (405, error("method")));
    assert_eq!(
        a.post("/account/other", &json!({})).await,
        (404, error("not-found"))
    );
    assert_eq!(
        a.post("/account/login", &json!({"name": "kai"})).await,
        (400, error("bad-request"))
    );
    for body in [
        json!({}),
        json!({"device": 5}),
        json!({"device": "x", "name": "kai"}),
    ] {
        assert_eq!(
            a.post("/account/check", &body).await,
            (400, error("bad-request")),
            "{body}"
        );
    }
    assert_eq!(
        a.post(
            "/account/login",
            &json!({"name": "kai", "password": "a long secret", "admin": true})
        )
        .await,
        (400, error("bad-request")),
        "unknown fields"
    );
    let not_json = a
        .send(b"POST /account/login HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc")
        .await;
    assert_eq!(not_json, (400, error("bad-request")));
    let big = format!(
        "POST /account/login HTTP/1.1\r\nContent-Length: 5000\r\n\r\n{}",
        "x".repeat(5000)
    );
    assert_eq!(a.send(big.as_bytes()).await, (400, error("bad-request")));
    let chunked = a
        .send(b"POST /account/login HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n")
        .await;
    assert_eq!(chunked, (400, error("bad-request")));
    let long_line = format!("POST /{} HTTP/1.1\r\n\r\n", "a".repeat(5000));
    assert_eq!(
        a.send(long_line.as_bytes()).await,
        (400, error("bad-request"))
    );
    let many: String = (0..40).map(|i| format!("X-{i}: y\r\n")).collect();
    let raw = format!("POST /account/login HTTP/1.1\r\n{many}\r\n");
    assert_eq!(a.send(raw.as_bytes()).await, (400, error("bad-request")));
}

#[tokio::test]
async fn the_dispatch_tells_the_launcher_the_account_port_and_update_files() {
    let a = accounts().await;
    let reply = http_get(a.server.dispatch, "/bugfield/launcher").await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    // No [public] notice_pictures in the test settings: no event banners (banners.rs).
    assert!(
        reply.ends_with(
            r#"{"account_port":18443,"events":[],"updates":"https://updates.example/Resources"}"#
        ),
        "{reply}"
    );

    let (plain, _) = crate::common::server(&[]).await;
    let reply = http_get(plain.dispatch, "/bugfield/launcher").await;
    assert!(
        reply.ends_with(
            r#"{"account_port":null,"events":[],"updates":"https://updates.example/Resources"}"#
        ),
        "without [account]: {reply}"
    );
    // The old name is gone.
    let reply = http_get(plain.dispatch, "/bugfield/account").await;
    assert!(reply.starts_with("HTTP/1.1 404"), "{reply}");
}

#[tokio::test]
async fn there_is_no_login_by_name_alone() {
    let (server, _) = crate::common::server(&[]).await;
    let reply = http_post_form(server.dispatch, "/bugfield/login", "name=kai").await;
    assert!(reply.starts_with("HTTP/1.1 404"), "{reply}");
    assert!(!reply.contains("token"), "{reply}");
}

async fn http_get(addr: SocketAddr, path: &str) -> String {
    http(
        addr,
        format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
    )
    .await
}

async fn http_post_form(addr: SocketAddr, path: &str, form: &str) -> String {
    http(
        addr,
        format!(
            "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{form}",
            form.len()
        ),
    )
    .await
}

/// One request to the dispatch (which keeps connections open): the reply's head and body.
async fn http(addr: SocketAddr, raw: String) -> String {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    tcp.write_all(raw.as_bytes()).await.unwrap();
    let mut reply = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), tcp.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        reply.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&reply);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            if body.len() >= length || n == 0 {
                return text.into_owned();
            }
        }
        if n == 0 {
            return text.into_owned();
        }
    }
}

#[tokio::test]
async fn the_sdk_token_in_a_query_never_reaches_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.log");
    let with_requests = bugfield::config::LogSettings {
        requests: true,
        ..Default::default()
    };
    let log = bugfield::log::Log::open_with(&path, &with_requests).unwrap();
    let store = bugfield::store::StoreHandle::start(Db::open_in_memory().unwrap());
    let running =
        bugfield::server::start_with(settings(), crate::common::shared_data(), log.clone(), store)
            .await
            .unwrap();
    let reply = http_get(
        running.bound["dispatch"],
        "/userCenter/onlineHeartbeat?format=json&timeCheck=60&authToken=SECRET4242&deviceId=",
    )
    .await;
    assert!(reply.starts_with("HTTP/1.1 404"), "{reply}");
    log.flush();
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("/userCenter/onlineHeartbeat"),
        "the request is logged"
    );
    assert!(!written.contains("SECRET4242"), "but not its query");
}

// --- password changes against the limits (requests handed over directly) -------------------

async fn change_from(
    s: &AccountService,
    from: IpAddr,
    device: &Value,
    password: &str,
    new_password: &str,
) -> (u16, Value) {
    let form = change_form(device, password, new_password);
    ask(s, from, "/account/password", form).await
}

/// A wrong current password counts as a wrong login for the name from that address: ten of
/// either, mixed, hold the name back there, even a right password; another address is not
/// held back. A launcher left logged in gives no second way to guess.
#[tokio::test]
async fn wrong_current_passwords_count_as_wrong_logins() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let s = direct(&a);
    let device = &made["device"];
    for i in 0..5 {
        assert_eq!(
            change_from(&s, v4(1), device, "wrong secret", NEW_SECRET).await,
            (401, error("wrong-password")),
            "{i}"
        );
        assert_eq!(
            login_from(&s, v4(1), "kai", "wrong secret").await.0,
            401,
            "{i}"
        );
    }
    assert_eq!(
        change_from(&s, v4(1), device, SECRET, NEW_SECRET).await,
        (429, error("too-many-attempts"))
    );
    assert_eq!(login_from(&s, v4(1), "KAI", SECRET).await.0, 429);
    assert_eq!(
        change_from(&s, v4(2), device, SECRET, NEW_SECRET).await.0,
        200,
        "another address"
    );
}

/// The address's own limit covers changes too: twenty wrong passwords over several accounts
/// hold the address back for every name.
#[tokio::test]
async fn one_address_guessing_through_launchers_is_held_back() {
    let a = accounts().await;
    let s = direct(&a);
    let mut devices = Vec::new();
    for i in 0..3 {
        let (_, made) = a.register(&format!("player{i}"), SECRET).await;
        devices.push(made["device"].clone());
    }
    for i in 0..20 {
        let device = &devices[i % devices.len()];
        assert_eq!(
            change_from(&s, v4(1), device, "wrong secret", NEW_SECRET)
                .await
                .0,
            401,
            "{i}"
        );
    }
    assert_eq!(
        change_from(&s, v4(1), &devices[0], SECRET, NEW_SECRET).await,
        (429, error("too-many-attempts"))
    );
    assert_eq!(login_from(&s, v4(1), "fresh", "wrong secret").await.0, 429);
}

/// The right current password clears the name's failures from that address, as a right login
/// does.
#[tokio::test]
async fn a_right_current_password_clears_the_names_failures() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let s = direct(&a);
    for _ in 0..9 {
        login_from(&s, v4(1), "kai", "wrong secret").await;
    }
    let (status, changed) = change_from(&s, v4(1), &made["device"], SECRET, NEW_SECRET).await;
    assert_eq!(status, 200, "{changed}");
    for _ in 0..9 {
        assert_eq!(
            change_from(&s, v4(1), &changed["device"], "wrong secret", SECRET)
                .await
                .0,
            401
        );
    }
    assert_eq!(login_from(&s, v4(1), "kai", NEW_SECRET).await.0, 200);
}

/// A new password outside the rules is refused before anything is counted: many such
/// requests leave every limit as it was.
#[tokio::test]
async fn a_refused_new_password_uses_up_no_attempt() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let s = direct(&a);
    for i in 0..25 {
        assert_eq!(
            change_from(&s, v4(1), &made["device"], "wrong secret", "short").await,
            (422, error("bad-password")),
            "{i}"
        );
    }
    assert_eq!(
        change_from(&s, v4(1), &made["device"], SECRET, NEW_SECRET)
            .await
            .0,
        200
    );
}

/// Changing with unknown devices counts against the device limit shared with starting,
/// checking and logging out.
#[tokio::test]
async fn changing_with_unknown_devices_is_held_back() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let s = direct(&a);
    for i in 0..30 {
        assert_eq!(
            change_from(&s, v4(1), &json!("x"), SECRET, NEW_SECRET).await,
            (401, error("bad-device")),
            "{i}"
        );
    }
    assert_eq!(
        change_from(&s, v4(1), &made["device"], SECRET, NEW_SECRET).await,
        (429, error("too-many-attempts")),
        "even a known device until the window passes"
    );
    let play = ask(&s, v4(1), "/account/play", json!({"device": "x"})).await;
    assert_eq!(play, (429, error("too-many-attempts")), "the same limit");
    assert_eq!(
        change_from(&s, v4(2), &made["device"], SECRET, NEW_SECRET)
            .await
            .0,
        200,
        "another address"
    );
}

/// A busy server (no hashing slot in time) counts no attempt and changes nothing: past both
/// login limits, still `busy`.
#[tokio::test]
async fn a_busy_server_counts_no_password_change() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let s = always_busy(&a);
    for i in 0..25 {
        assert_eq!(
            change_from(&s, v4(1), &made["device"], SECRET, NEW_SECRET).await,
            (503, error("busy")),
            "{i}"
        );
    }
    assert_eq!(a.login("kai", SECRET).await.0, 200, "the password stays");
    assert_eq!(a.check(&made["device"]).await.0, 200, "and the launcher");
}

/// Two changes sent together from one launcher: one goes through, the other finds the launcher
/// logged out by it and changes nothing.
#[tokio::test]
async fn two_changes_at_once_from_one_launcher_make_one_change() {
    let a = accounts().await;
    let (_, made) = a.register("kai", SECRET).await;
    let s = direct(&a);
    let mut sent = JoinSet::new();
    for new in ["first new secret", "second new secret"] {
        let (s, device) = (s.clone(), made["device"].clone());
        sent.spawn(async move { (new, change_from(&s, v4(1), &device, SECRET, new).await) });
    }
    let answers = sent.join_all().await;
    let won: Vec<_> = answers
        .iter()
        .filter(|(_, (status, _))| *status == 200)
        .collect();
    assert_eq!(won.len(), 1, "{answers:?}");
    let lost: Vec<_> = answers
        .iter()
        .filter(|(_, (status, _))| *status != 200)
        .collect();
    assert_eq!(lost[0].1, (401, error("bad-device")), "{answers:?}");
    let (new, (_, changed)) = won[0];
    assert_eq!(
        a.login("kai", new).await.0,
        200,
        "the change that went through"
    );
    assert_eq!(a.check(&changed["device"]).await.0, 200);
}

// --- a changed password and the game ---------------------------------------------------------

/// A server whose accounts `names` are stock players with the password SECRET.
async fn players_with_passwords(names: &'static [&'static str]) -> Accounts {
    accounts_with(
        |_| {},
        move |db| {
            for name in names {
                let row = stock_player(db, name);
                db.set_password_hash(
                    row.account_uid,
                    &bugfield::auth::rules::hash_password(SECRET),
                )
                .unwrap();
            }
        },
    )
    .await
}

/// `name` logged in on a launcher and in the game with the token it got: the launcher's login,
/// the game's token and the game's connection.
async fn in_game(a: &Accounts, name: &str) -> (Value, Value, Client) {
    let (status, logged) = a.login(name, SECRET).await;
    assert_eq!(status, 200, "{logged}");
    let (_, play) = a.play(&logged["device"]).await;
    let uid: i64 = logged["uid"].as_str().unwrap().parse().unwrap();
    let row = a
        .server
        .store
        .call(move |db| db.player_of_account(uid))
        .await
        .unwrap()
        .expect("a stock player");
    let (c, _, _) = login_main(a.server.gate, &row, play["token"].as_str().unwrap()).await;
    (logged, play, c)
}

/// The game's connection is still in: a ping is answered, with no PlayerOfflineRsp before it
/// (a player in the game also gets notices of the world meanwhile).
async fn still_in_game(c: &mut Client) -> bool {
    c.send(&pb::PlayerPingReq { client_time_ms: 7 }).await;
    loop {
        match c.try_recv(Duration::from_secs(2)).await {
            Some(f) if f.name == "PlayerPingRsp" => return true,
            Some(f) if f.name == "PlayerOfflineRsp" => return false,
            Some(_) => {}
            None => return false,
        }
    }
}

async fn told_offline(c: &mut Client) -> i32 {
    next_named(c, "PlayerOfflineRsp")
        .await
        .msg::<pb::PlayerOfflineRsp>()
        .reason
}

/// A password changed on another device sends the account's player out of the game at once,
/// told it was logged in elsewhere, and the game's old login cannot bring them back; the new
/// password does.
#[tokio::test]
async fn a_changed_password_sends_the_player_out_of_the_game() {
    let a = players_with_passwords(&["kai"]).await;
    let (_, play, mut game) = in_game(&a, "kai").await;
    let (_, phone) = a.login("kai", SECRET).await;

    let (status, changed) = a.change(&phone["device"], SECRET, NEW_SECRET).await;
    assert_eq!(status, 200, "{changed}");
    assert_eq!(
        told_offline(&mut game).await,
        pb::PlayerOfflineReason::AnotherLogin as i32
    );
    assert!(game.closed().await, "the game's connection is closed");
    assert_eq!(
        gate_status(a.server.gate, &play["uid"], &play["token"]).await,
        Status::InvalidToken as i32,
        "the old game login does not get back in"
    );

    let (_, again) = a.play(&changed["device"]).await;
    let row_uid: i64 = again["uid"].as_str().unwrap().parse().unwrap();
    let row = a
        .server
        .store
        .call(move |db| db.player_of_account(row_uid))
        .await
        .unwrap()
        .unwrap();
    login_main(a.server.gate, &row, again["token"].as_str().unwrap()).await;
}

/// Only the account whose password changed leaves the game; other players stay.
#[tokio::test]
async fn a_changed_password_sends_only_its_own_player_out() {
    let a = players_with_passwords(&["kai", "lee"]).await;
    let (kai, _, mut kai_game) = in_game(&a, "kai").await;
    let (_, _, mut lee_game) = in_game(&a, "lee").await;
    assert_eq!(a.change(&kai["device"], SECRET, NEW_SECRET).await.0, 200);
    assert_eq!(
        told_offline(&mut kai_game).await,
        pb::PlayerOfflineReason::AnotherLogin as i32
    );
    assert!(still_in_game(&mut lee_game).await, "lee stays in");
}

/// A change that does not go through (wrong current password, new one outside the rules, a
/// launcher no longer logged in) leaves the player in the game.
#[tokio::test]
async fn a_change_that_fails_leaves_the_player_in_the_game() {
    let a = players_with_passwords(&["kai"]).await;
    let (kai, _, mut game) = in_game(&a, "kai").await;
    assert_eq!(
        a.change(&kai["device"], "wrong secret", NEW_SECRET).await,
        (401, error("wrong-password"))
    );
    assert_eq!(
        a.change(&kai["device"], SECRET, "short").await,
        (422, error("bad-password"))
    );
    assert_eq!(
        a.change(&json!("0".repeat(64)), SECRET, NEW_SECRET).await,
        (401, error("bad-device"))
    );
    assert!(still_in_game(&mut game).await, "the player stays in");
}

/// Changing the password of an account whose player is not in the game sends nobody away and
/// goes through as usual.
#[tokio::test]
async fn a_changed_password_with_nobody_in_the_game_goes_through() {
    let a = players_with_passwords(&["kai", "lee"]).await;
    let (_, _, mut lee_game) = in_game(&a, "lee").await;
    let (_, kai) = a.login("kai", SECRET).await;
    assert_eq!(a.change(&kai["device"], SECRET, NEW_SECRET).await.0, 200);
    assert!(still_in_game(&mut lee_game).await, "lee stays in");
    assert_eq!(a.login("kai", NEW_SECRET).await.0, 200);
}
