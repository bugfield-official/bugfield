//! HTTP: the dispatch (the update check, region, notices) and what the launcher needs from it
//! (`/bugfield/launcher`). A small HTTP/1.1 reader: the client sends simple requests.
//! Query strings are never logged: the login SDK's reports carry its token there.
//!
//! The update files (the content patches: each program's manifest, its .hash and the bundles,
//! in the game's YooAsset layout) are not served here: they are on the update host, a host of
//! their own, which [public] hot_oss_url names to the game (the update check) and to the
//! launcher (`/bugfield/launcher`). The update check answers `<program of the form's
//! os>_<content>`: each platform has its own program, so its own folder there. The beta
//! dispatch ([beta_dispatch]) answers the same, with a platform's beta content where it has one.
//!
//! Notices (the game's login screen, the launcher's news): `get_notice_list` answers the ones
//! running (store::board), each in the `language` the game asks or else English, with
//! `serverTime`. Their pictures: `GET /Notices/<file>` -> `<var>/notices/<file>` (PNG or JPEG,
//! the formats the game loads; operators' files, kept beside the database), named in the list
//! under [public] notice_pictures.
//!
//! The Photo Wall's pictures, when they are kept here (crate::pictures): `GET /Photos/<code>` and
//! the small `/Photos/thumb/<code>`, [photos] reads_per_minute for an address, then 429.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use super::limits::{Reads, Slots, next_connection};
use super::request::{self, Malformed};
use crate::config::Settings;
use crate::game::banners::EventBanners;
use crate::log;
use crate::log::{Log, unix_ms, unix_now};
use crate::pictures::Pictures;
use crate::store::StoreHandle;
use crate::store::board::{BoardNotice, ENGLISH};

/// Which service a [`Web`] is: what it answers, and the name its log lines carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    /// [listen] dispatch: the update check, region, notices and the pictures.
    Dispatch,
    /// [beta_dispatch]: the dispatch's answers, with a platform's beta content where it has one.
    BetaDispatch,
    /// [listen] pay: answers nothing.
    Pay,
}

impl Door {
    pub fn name(self) -> &'static str {
        match self {
            Door::Dispatch => "dispatch",
            Door::BetaDispatch => "beta_dispatch",
            Door::Pay => "pay",
        }
    }

    fn dispatches(self) -> bool {
        self != Door::Pay
    }
}

pub struct Web {
    pub settings: Arc<Settings>,
    pub log: Log,
    pub door: Door,
    pub store: StoreHandle,
    /// The game's event banners anyone sees, for `/bugfield/launcher`.
    pub banners: Arc<EventBanners>,
    /// The Photo Wall's pictures, and how many of them an address is given.
    pub pictures: Pictures,
    pub reads: Reads,
}

const MAX_BODY: usize = 64 * 1024;
/// Connections held at once, in all and from one address (this computer's not counted).
pub const CONNECTIONS: usize = 256;
pub const PER_ADDRESS: usize = 16;
/// A served file goes out in pieces this size, each within [http] stall_s.
const PIECE: usize = 64 * 1024;

/// Connections live as long as they keep asking within [http] request_s and their answers keep
/// moving within [http] stall_s, so a long download over one connection is never cut off.
pub async fn serve(listener: TcpListener, web: Arc<Web>) {
    let slots = Slots::new(CONNECTIONS, PER_ADDRESS);
    loop {
        let (sock, peer, slot) =
            next_connection(&listener, &slots, &web.log, web.door.name()).await;
        let web = web.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let _ = web.connection(sock, peer).await;
        });
    }
}

/// Writes all of `bytes`, or fails once a write makes no progress for `stall`.
async fn send(sock: &mut TcpStream, bytes: &[u8], stall: Duration) -> std::io::Result<()> {
    tokio::time::timeout(stall, sock.write_all(bytes))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "answer stalled"))?
}

/// Parses an application/x-www-form-urlencoded body.
pub fn parse_form(body: &str) -> Vec<(String, String)> {
    fn hex(c: u8) -> Option<u8> {
        (c as char).to_digit(16).map(|d| d as u8)
    }
    fn decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push(h << 4 | l);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                },
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

impl Web {
    /// The dispatch's answer to a caller at `address`; None: an unknown path.
    fn route(&self, path: &str, form: &[(String, String)], address: IpAddr) -> Option<Value> {
        let st = &self.settings;
        let public = |k: &str| st.public.get(k).cloned().unwrap_or_default();
        if !self.door.dispatches() {
            return None;
        }
        // The client's platform (0 PC, 1 Android) picks the program it is told to update to.
        let os = form
            .iter()
            .find_map(|(k, v)| (k == "os").then_some(v.as_str()))
            .unwrap_or("0");
        let version = match self.door {
            Door::BetaDispatch => st.beta_version_for(os),
            _ => st.version_for(os),
        };
        if path == "/bugfield/launcher" {
            // What the launcher sets up before the game starts: the account service's port
            // (null: no account service) and where update files are, as the game is told,
            // and the game's event banners anyone sees (game::banners).
            return Some(json!({
                "account_port": st.account.as_ref().map(|a| a.public_port),
                "updates": public("hot_oss_url"),
                "events": self.banners.answer(None, unix_now())["events"],
            }));
        }
        if path.ends_with("/get_login_url_list") {
            return Some(Value::String(String::new())); // Answered empty
        }
        if path.ends_with("/client_hot_update") {
            return Some(
                json!({"status": true, "message": "success", "hotOssUrl": public("hot_oss_url"),
                "currentVersion": version, "server": "bugfield", "ssAppId": "", "ssServerUrl": "",
                "open_gm": false, "open_error_log": false, "open_netConnecting_log": false,
                "ipAddress": address.to_string(), "payUrl": public("pay_url"), "isTestServer": false,
                "error_log_level": 2, "server_id": "1", "open_cs": false, "serverTime": unix_ms()}),
            );
        }
        if path.ends_with("/region_info") {
            let (gate_ip, gate_port) = split_addr(&public("gate"));
            let (log_ip, log_port) = split_addr(&public("clientlog"));
            // Closed for maintenance: the client shows the text at the login screen.
            let closed = st.maintenance();
            return Some(
                json!({"status": true, "message": "success", "gate_tcp_ip": gate_ip, "gate_tcp_port": gate_port,
                "is_server_open": closed.is_none(), "text": closed.unwrap_or_default(),
                "client_log_tcp_ip": log_ip, "client_log_tcp_port": log_port,
                "currentVersion": version, "photo_share_cdn_url": public("photo_share_cdn_url")}),
            );
        }
        if path.ends_with("/get_notice_url_list") {
            return Some(json!({"data": []}));
        }
        None
    }

    /// The notices running now, in the language the form asks (`language`; English when it
    /// has none or no number), as the game reads them.
    async fn notice_list(&self, form: &[(String, String)]) -> Value {
        let language = form
            .iter()
            .find(|(k, _)| k == "language")
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(ENGLISH);
        let now = unix_now();
        let notices = match self
            .store
            .call(move |db| db.board_notices(language, now))
            .await
        {
            Ok(notices) => notices,
            Err(e) => {
                log!(self.log, "notices-unread", error = e.to_string());
                Vec::new()
            }
        };
        let pictures = self
            .settings
            .public
            .get("notice_pictures")
            .map(|p| p.trim_end_matches('/').to_owned())
            .unwrap_or_default();
        let data: Vec<Value> = notices.iter().map(|n| notice_json(n, &pictures)).collect();
        json!({"data": data, "serverTime": now})
    }

    async fn connection(&self, sock: TcpStream, peer: SocketAddr) -> std::io::Result<()> {
        let (address, peer) = (peer.ip().to_canonical(), peer.to_string());
        let limits = &self.settings.http;
        let (request_time, stall) = (
            Duration::from_secs(limits.request_s),
            Duration::from_secs(limits.stall_s),
        );
        let mut rd = BufReader::new(sock);
        loop {
            let Ok(read) =
                tokio::time::timeout(request_time, request::read(&mut rd, MAX_BODY)).await
            else {
                return Ok(()); // Quiet or too slow: closed
            };
            let request = match read {
                Ok(Some(request)) => request,
                Ok(None) => return Ok(()),
                Err(Malformed) => {
                    log!(
                        self.log,
                        "http-malformed",
                        at = self.door.name(),
                        peer = peer
                    );
                    let sock = rd.get_mut();
                    send(
                        sock,
                        b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        stall,
                    )
                    .await?;
                    return sock.shutdown().await;
                }
            };
            let (method, path) = (request.method, request.path);
            if method == "GET"
                && let Some((file, kind)) = self.served_file(&path)
            {
                if photo_asked(&path).is_some() && !self.reads.take(address, Instant::now()) {
                    let busy = b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n";
                    send(rd.get_mut(), busy, stall).await?;
                    continue;
                }
                self.send_file(rd.get_mut(), &file, kind, &peer, &method, &path, stall)
                    .await?;
                continue;
            }
            let form = parse_form(&String::from_utf8_lossy(&request.body));
            let reply = if self.door.dispatches() && path.ends_with("/get_notice_list") {
                Some(self.notice_list(&form).await)
            } else {
                self.route(&path, &form, address)
            };
            if self.log.requests() {
                let logged: serde_json::Map<String, Value> = form
                    .into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect();
                log!(
                    self.log,
                    "http",
                    at = self.door.name(),
                    peer = peer,
                    method = method,
                    path = path,
                    form = logged,
                    answered = reply.is_some()
                );
            }
            let (status, data) = match reply {
                None => ("404 Not Found", Vec::new()),
                Some(Value::String(s)) => ("200 OK", s.into_bytes()),
                Some(v) => ("200 OK", v.to_string().into_bytes()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
                data.len()
            );
            let sock = rd.get_mut();
            send(sock, head.as_bytes(), stall).await?;
            send(sock, &data, stall).await?;
        }
    }
}

impl Web {
    /// A served file (a notice picture) of content type `kind`, streamed from disk in
    /// pieces (never read whole into memory), each piece within `stall`; 404 when missing.
    #[allow(clippy::too_many_arguments)]
    async fn send_file(
        &self,
        sock: &mut TcpStream,
        file: &std::path::Path,
        kind: &str,
        peer: &str,
        method: &str,
        path: &str,
        stall: Duration,
    ) -> std::io::Result<()> {
        let opened = match tokio::fs::File::open(file).await {
            Ok(f) => match f.metadata().await {
                Ok(m) if m.is_file() => Some((f, m.len())),
                _ => None,
            },
            Err(_) => None,
        };
        if self.log.requests() {
            log!(
                self.log,
                "http",
                at = self.door.name(),
                peer = peer,
                method = method,
                path = path,
                file_bytes = opened.as_ref().map(|(_, len)| *len),
                answered = opened.is_some()
            );
        }
        let Some((mut f, len)) = opened else {
            return send(
                sock,
                b"HTTP/1.1 404 Not Found\r\nContent-Type: application/octet-stream\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n",
                stall,
            )
            .await;
        };
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {len}\r\nConnection: keep-alive\r\n\r\n"
        );
        send(sock, head.as_bytes(), stall).await?;
        let mut piece = vec![0u8; PIECE];
        let mut left = len;
        while left > 0 {
            let want = piece.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            let n = f.read(&mut piece[..want]).await?;
            if n == 0 {
                // The file shrank under the download: the client must not take it as whole.
                return Err(std::io::Error::other("file changed while sent"));
            }
            send(sock, &piece[..n], stall).await?;
            left -= n as u64;
        }
        Ok(())
    }

    /// The file a path names and its content type, on the dispatch only: a notice picture
    /// (`/Notices/<file>`, PNG or JPEG, in `<var>/notices/`), or a photo kept
    /// in this server's folder (photo_asked). The name must be plain
    /// (letters, digits, `.`, `_`, `-`; not starting with `.`), so a request can never leave
    /// that folder.
    fn served_file(&self, path: &str) -> Option<(std::path::PathBuf, &'static str)> {
        if !self.door.dispatches() {
            return None;
        }
        if let Some((code, small)) = photo_asked(path) {
            return Some((self.pictures.file(code, small)?, "image/webp"));
        }
        let file = path.strip_prefix("/Notices/").filter(|f| plain(f))?;
        let (_, extension) = file.rsplit_once('.')?;
        let kind = match extension.to_ascii_lowercase().as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            _ => return None,
        };
        Some((self.settings.var.join("notices").join(file), kind))
    }
}

/// The photo a path names (`/Photos/<code>`, the small one `/Photos/thumb/<code>`).
fn photo_asked(path: &str) -> Option<(i64, bool)> {
    let photo = path.strip_prefix("/Photos/")?;
    match photo.strip_prefix("thumb/") {
        Some(code) => Some((code_of(code)?, true)),
        None => Some((code_of(photo)?, false)),
    }
}

/// A photo's code, digits alone.
fn code_of(name: &str) -> Option<i64> {
    let digits = !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| name.parse().ok()).flatten()
}

/// A plain file or folder name: letters, digits, `.`, `_`, `-`, not starting with `.`.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A notice as the game reads it: one part, the picture (if any) above the text. Each
/// language's text is a notice of its own, so noticeId and oriNoticeId are one here.
fn notice_json(n: &BoardNotice, pictures: &str) -> Value {
    let mut part = json!({"orderId": 1, "text": n.text.body});
    if let (Some((file, height)), false) = (&n.text.picture, pictures.is_empty()) {
        part["imageUrl"] = json!(format!("{pictures}/{file}"));
        part["imageHeight"] = json!(height);
    }
    json!({
        "noticeId": n.id,
        "oriNoticeId": n.id,
        "title": n.text.title,
        "content": [part],
        "startTime": n.start,
        "endTime": n.end,
        "lastUpdTime": n.updated,
        "orderId": n.sort,
        "beforeLoginPopup": n.popup,
        "language": n.text.language,
    })
}

fn split_addr(a: &str) -> (String, u16) {
    let (h, p) = a.rsplit_once(':').unwrap_or((a, "0"));
    (h.to_string(), p.parse().unwrap_or(0))
}
