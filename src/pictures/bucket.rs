//! A bucket of an S3 service (Cloudflare R2): the three requests the pictures need, signed with
//! the bucket's key (AWS Signature Version 4), one connection each.

use std::fmt::Write;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use hmac::{Hmac, KeyInit, Mac};
use rustls::pki_types::ServerName;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::config::BucketSettings;
use crate::log::{civil, unix_now};

/// A request not answered whole by then has failed.
const WITHIN: Duration = Duration::from_secs(20);
/// The longest answer read: a page of a listing.
const MAX_ANSWER: u64 = 4 << 20;
/// For how many seconds a copy on the way to the players is good: a deleted picture is gone
/// after that.
const KEPT: u32 = 300;
/// R2's only region.
const REGION: &str = "auto";

pub struct Bucket {
    host: String,
    port: u16,
    /// None: without TLS (a service on this computer).
    tls: Option<TlsConnector>,
    bucket: String,
    id: String,
    secret: String,
}

/// Without the key.
impl std::fmt::Debug for Bucket {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}/{}", self.host, self.bucket)
    }
}

struct Answer {
    status: u16,
    body: Vec<u8>,
}

impl Bucket {
    /// The bucket the settings name. Its key file has two lines: the key's id and its secret.
    pub fn open(settings: &BucketSettings) -> anyhow::Result<Self> {
        let key = std::fs::read_to_string(&settings.key)
            .with_context(|| format!("[photos.bucket] key {}", settings.key.display()))?;
        let mut lines = key.lines().map(str::trim).filter(|l| !l.is_empty());
        let (Some(id), Some(secret), None) = (lines.next(), lines.next(), lines.next()) else {
            bail!("[photos.bucket] key: two lines, the key's id and its secret");
        };
        let (host, tls) = match settings.endpoint.split_once("://") {
            Some(("https", host)) => (host, Some(connector()?)),
            Some(("http", host)) if on_this_computer(host) => (host, None),
            _ => bail!("[photos.bucket] endpoint: https://<host>"),
        };
        let host = host.trim_end_matches('/');
        let (name, port) = match host.rsplit_once(':') {
            Some((name, port)) => (name, port.parse().context("[photos.bucket] endpoint")?),
            None => (host, 443),
        };
        if name.is_empty() || !plain(name) || settings.name.is_empty() || !plain(&settings.name) {
            bail!("[photos.bucket]: letters, digits, `.` and `-` make a host and a bucket's name");
        }
        Ok(Self {
            host: name.into(),
            port,
            tls,
            bucket: settings.name.clone(),
            id: id.into(),
            secret: secret.into(),
        })
    }

    pub async fn put(&self, name: &str, picture: &[u8]) -> io::Result<()> {
        let answer = self.ask("PUT", name, "", picture).await?;
        self.done(&answer, "PUT", name)
    }

    /// Removes a file; the service is content when there is none.
    pub async fn remove(&self, name: &str) -> io::Result<()> {
        let answer = self.ask("DELETE", name, "", &[]).await?;
        self.done(&answer, "DELETE", name)
    }

    /// The name of every file.
    pub async fn names(&self) -> io::Result<Vec<String>> {
        let mut names: Vec<String> = vec![];
        loop {
            // After the last name so far, in the names' order.
            let after = names.last().map(|n| format!("&start-after={}", quoted(n)));
            let query = format!("list-type=2{}", after.unwrap_or_default());
            let answer = self.ask("GET", "", &query, &[]).await?;
            self.done(&answer, "GET", "the list")?;
            let page = String::from_utf8_lossy(&answer.body);
            let before = names.len();
            names.extend(page.split("<Key>").skip(1).filter_map(|rest| {
                let (name, _) = rest.split_once("</Key>")?;
                Some(name.to_owned())
            }));
            if names.len() == before || !page.contains("<IsTruncated>true</IsTruncated>") {
                return Ok(names);
            }
        }
    }

    fn done(&self, answer: &Answer, method: &str, name: &str) -> io::Result<()> {
        if (200..300).contains(&answer.status) {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&answer.body);
        let code = said
            .split_once("<Code>")
            .and_then(|(_, c)| c.split_once("</Code>"));
        let code = code.map_or("", |(code, _)| code);
        let status = answer.status;
        Err(io::Error::other(format!(
            "{self:?}: {method} {name}: {status} {code}"
        )))
    }

    async fn ask(&self, method: &str, name: &str, query: &str, body: &[u8]) -> io::Result<Answer> {
        let asked = async {
            let sock = TcpStream::connect((self.host.as_str(), self.port)).await?;
            let head = self.head(method, name, query, body, unix_now());
            match &self.tls {
                None => exchange(sock, &head, body).await,
                Some(tls) => {
                    let host = ServerName::try_from(self.host.clone()).map_err(io::Error::other)?;
                    exchange(tls.connect(host, sock).await?, &head, body).await
                }
            }
        };
        let late = |_| io::Error::new(io::ErrorKind::TimedOut, format!("{self:?}: no answer"));
        tokio::time::timeout(WITHIN, asked).await.map_err(late)?
    }

    /// The request's lines before its body.
    fn head(&self, method: &str, name: &str, query: &str, body: &[u8], now: i64) -> String {
        let host = match self.port {
            443 => self.host.clone(),
            port => format!("{}:{port}", self.host),
        };
        let path = format!("/{}/{name}", self.bucket);
        let path = path.trim_end_matches('/');
        let request = Signed {
            method,
            host: &host,
            path,
            query,
            body_hash: &hex::encode(Sha256::digest(body)),
            time: &timestamp(now),
        };
        let authorization = sign(&request, REGION, &self.id, &self.secret);
        let mark = if query.is_empty() { "" } else { "?" };
        let mut head = format!("{method} {path}{mark}{query} HTTP/1.1\r\nHost: {host}\r\n");
        let _ = write!(
            head,
            "Connection: close\r\nContent-Length: {}\r\nx-amz-content-sha256: {}\r\n\
             x-amz-date: {}\r\nAuthorization: {authorization}\r\n",
            body.len(),
            request.body_hash,
            request.time
        );
        if method == "PUT" {
            let _ = write!(
                head,
                "Content-Type: image/webp\r\nCache-Control: public, max-age={KEPT}\r\n"
            );
        }
        head + "\r\n"
    }
}

fn plain(name: &str) -> bool {
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

fn on_this_computer(host: &str) -> bool {
    host.starts_with("127.0.0.1:")
}

fn connector() -> anyhow::Result<TlsConnector> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

/// Sends a request and reads the answer to its end.
async fn exchange(
    mut sock: impl AsyncRead + AsyncWrite + Unpin,
    head: &str,
    body: &[u8],
) -> io::Result<Answer> {
    sock.write_all(head.as_bytes()).await?;
    sock.write_all(body).await?;
    sock.flush().await?;
    let mut all = vec![];
    if let Err(e) = (&mut sock).take(MAX_ANSWER).read_to_end(&mut all).await
        && e.kind() != io::ErrorKind::UnexpectedEof
    // Closed without TLS's goodbye.
    {
        return Err(e);
    }
    read_answer(&all).ok_or_else(|| io::Error::other("an answer cut short or not HTTP"))
}

/// The status and body of a whole answer; None when it is not whole.
fn read_answer(all: &[u8]) -> Option<Answer> {
    let end = all.windows(4).position(|w| w == b"\r\n\r\n")?;
    let (head, body) = (std::str::from_utf8(&all[..end]).ok()?, &all[end + 4..]);
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let header = |name: &str| {
        let mut lines = head.split("\r\n").skip(1).filter_map(|l| l.split_once(':'));
        lines.find_map(|(n, v)| n.eq_ignore_ascii_case(name).then_some(v.trim()))
    };
    let chunked = header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked"));
    let body = if chunked {
        joined(body)?
    } else if status == 204 {
        vec![]
    } else {
        let length: usize = header("content-length")?.parse().ok()?;
        body.get(..length)?.to_vec()
    };
    Some(Answer { status, body })
}

/// The content of a chunked body.
fn joined(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    loop {
        let end = body.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&body[..end]).ok()?;
        let size = usize::from_str_radix(size.split(';').next()?.trim(), 16).ok()?;
        body = &body[end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend(body.get(..size)?);
        body = body.get(size.checked_add(2)?..)?;
    }
}

/// A value as a query string carries it.
fn quoted(value: &str) -> String {
    value.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b.into());
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

/// 20130524T000000Z
fn timestamp(now: i64) -> String {
    let (year, month, day) = civil(now.div_euclid(86_400));
    let s = now.rem_euclid(86_400);
    let (hour, minute, second) = (s / 3600, s / 60 % 60, s % 60);
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

/// What a signature covers.
pub struct Signed<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    /// The body's SHA-256, hex.
    pub body_hash: &'a str,
    /// 20130524T000000Z
    pub time: &'a str,
}

/// The Authorization header of a request.
pub fn sign(r: &Signed, region: &str, id: &str, secret: &str) -> String {
    const HEADERS: &str = "host;x-amz-content-sha256;x-amz-date";
    let canonical = format!(
        "{}\n{}\n{}\nhost:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n\n{HEADERS}\n{}",
        r.method, r.path, r.query, r.host, r.body_hash, r.time, r.body_hash
    );
    let day = &r.time[..8];
    let scope = format!("{day}/{region}/s3/aws4_request");
    let hash = hex::encode(Sha256::digest(canonical));
    let text = format!("AWS4-HMAC-SHA256\n{}\n{scope}\n{hash}", r.time);
    let first = format!("AWS4{secret}").into_bytes();
    let key = [day, region, "s3", "aws4_request"]
        .iter()
        .fold(first, |key, part| mac(&key, part));
    let signature = hex::encode(mac(&key, &text));
    format!(
        "AWS4-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders={HEADERS}, Signature={signature}"
    )
}

fn mac(key: &[u8], text: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("a key of any length");
    mac.update(text.as_bytes());
    mac.finalize().into_bytes().to_vec()
}
