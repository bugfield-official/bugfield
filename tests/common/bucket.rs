//! A stand-in for an S3 bucket on this computer: it keeps files in memory, takes only requests
//! signed with its key, lists three names a page, and fails on demand.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use bugfield::config::BucketSettings;
use bugfield::pictures::{Signed, sign};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const NAME: &str = "wall";
const ID: &str = "the-id";
const SECRET: &str = "the/secret+key";
const PAGE: usize = 3;

#[derive(Default)]
pub struct State {
    pub files: BTreeMap<String, Vec<u8>>,
    /// Requests of this method and a name that ends so are answered 500.
    pub failing: Option<(&'static str, &'static str)>,
    /// Every request taken: method and name.
    pub asked: Vec<String>,
}

#[derive(Clone)]
pub struct FakeBucket {
    state: Arc<Mutex<State>>,
    pub endpoint: String,
}

impl FakeBucket {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bucket = Self {
            state: Default::default(),
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
        };
        let serving = bucket.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let bucket = serving.clone();
                tokio::spawn(async move { bucket.answer(sock).await });
            }
        });
        bucket
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn names(&self) -> Vec<String> {
        self.state().files.keys().cloned().collect()
    }

    /// Settings with the right key, its file in `folder`.
    pub fn settings(&self, folder: &Path) -> BucketSettings {
        self.settings_with(folder, &format!("{ID}\n{SECRET}\n"))
    }

    pub fn settings_with(&self, folder: &Path, key: &str) -> BucketSettings {
        let file: PathBuf = folder.join("bucket.key");
        std::fs::write(&file, key).unwrap();
        BucketSettings {
            endpoint: self.endpoint.clone(),
            name: NAME.into(),
            key: file,
        }
    }

    async fn answer(&self, mut sock: TcpStream) {
        let mut all = vec![];
        let mut piece = [0; 65_536];
        let (head, body) = loop {
            let n = sock.read(&mut piece).await.unwrap_or(0);
            if n == 0 {
                return;
            }
            all.extend(&piece[..n]);
            let Some(end) = all.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8(all[..end].to_vec()).unwrap();
            let length: usize = header(&head, "content-length").parse().unwrap();
            if all.len() >= end + 4 + length {
                break (head, all[end + 4..].to_vec());
            }
        };
        let answer = self.take(&head, body);
        let _ = sock.write_all(&answer).await;
    }

    fn take(&self, head: &str, body: Vec<u8>) -> Vec<u8> {
        let mut words = head.lines().next().unwrap().split(' ');
        let (method, target) = (words.next().unwrap(), words.next().unwrap());
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let hash = hex::encode(Sha256::digest(&body));
        let request = Signed {
            method,
            host: header(head, "host"),
            path,
            query,
            body_hash: &hash,
            time: header(head, "x-amz-date"),
        };
        if header(head, "authorization") != sign(&request, "auto", ID, SECRET) {
            return plain(403, "<Error><Code>SignatureDoesNotMatch</Code></Error>");
        }
        let name = path.strip_prefix(&format!("/{NAME}")).unwrap();
        let name = name.trim_start_matches('/').to_owned();
        let mut state = self.state();
        state.asked.push(format!("{method} {name}"));
        if let Some((failing, end)) = state.failing
            && failing == method
            && name.ends_with(end)
        {
            return plain(500, "<Error><Code>InternalError</Code></Error>");
        }
        match method {
            "PUT" => {
                assert_eq!(header(head, "content-type"), "image/webp");
                assert_eq!(header(head, "cache-control"), "public, max-age=300");
                state.files.insert(name, body);
                plain(200, "")
            }
            "DELETE" => {
                state.files.remove(&name);
                b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_vec()
            }
            "GET" if name.is_empty() => {
                let after = query.split_once("start-after=").map_or("", |(_, a)| a);
                let after = after.replace("%2F", "/");
                let mut names = state.files.keys().filter(|n| **n > after);
                let page: Vec<_> = names.by_ref().take(PAGE).collect();
                let more = names.next().is_some();
                let keys: String = (page.iter())
                    .map(|n| format!("<Contents><Key>{n}</Key><Size>1</Size></Contents>"))
                    .collect();
                chunked(&format!(
                    "<ListBucketResult><IsTruncated>{more}</IsTruncated>{keys}</ListBucketResult>"
                ))
            }
            other => panic!("{other}"),
        }
    }
}

fn header<'a>(head: &'a str, name: &str) -> &'a str {
    let mut lines = head.lines().skip(1).filter_map(|l| l.split_once(": "));
    let found = lines.find(|(n, _)| n.eq_ignore_ascii_case(name));
    found.map_or("", |(_, value)| value)
}

fn plain(status: u16, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// As R2 sends its lists: in pieces.
fn chunked(body: &str) -> Vec<u8> {
    let mut out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for piece in body.as_bytes().chunks(40) {
        out.extend(format!("{:x}\r\n", piece.len()).bytes());
        out.extend(piece);
        out.extend(b"\r\n");
    }
    out.extend(b"0\r\n\r\n");
    out
}
