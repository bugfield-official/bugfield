//! The account service's HTTPS door: TLS (the certificate read again when renewed), one
//! request per connection, each handed to auth::service and its answer written back. The key
//! exchange prefers the post-quantum hybrid X25519MLKEM768.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use super::limits::{Slots, next_connection};
use super::request::{self, Malformed};
use crate::auth::service::{AccountService, Answer};
use crate::log;
use crate::log::Log;

/// The most connections served at once, in all and from one address (this computer's not
/// counted); more are closed at once.
pub const CONNECTIONS: usize = 128;
pub const PER_ADDRESS: usize = 8;
/// A connection's whole life: handshake, request, answer.
const CONNECTION_TIME: Duration = Duration::from_secs(20);
const MAX_BODY: usize = 4096;
/// How often the certificate files are looked at for a renewal.
const CERT_CHECK: Duration = Duration::from_secs(60);

/// The TLS setup: TLS 1.3 and 1.2, the certificate read from its files again whenever they
/// change (a renewal needs no restart; a renewal that cannot be read is logged, and the
/// certificate in use stays).
pub fn tls_acceptor(cert: &Path, key: &Path, log: Log) -> Result<TlsAcceptor> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let resolver = Arc::new(CertFiles::load(cert, key, provider.clone(), log)?);
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("TLS versions")?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// The certificate and key files, read again when either changes.
struct CertFiles {
    cert: PathBuf,
    key: PathBuf,
    provider: Arc<rustls::crypto::CryptoProvider>,
    current: RwLock<Loaded>,
    log: Log,
}

impl std::fmt::Debug for CertFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CertFiles")
            .field("cert", &self.cert)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Loaded {
    key: Arc<CertifiedKey>,
    /// The file times at which the certificate in use was read.
    changed: FileTimes,
    /// The file times at which a reading last failed: logged once, tried again at the next check.
    failed: Option<FileTimes>,
    checked: Instant,
}

type FileTimes = (Option<SystemTime>, Option<SystemTime>);

impl CertFiles {
    fn load(
        cert: &Path,
        key: &Path,
        provider: Arc<rustls::crypto::CryptoProvider>,
        log: Log,
    ) -> Result<Self> {
        let loaded = read_cert(cert, key, &provider)?;
        Ok(CertFiles {
            cert: cert.to_owned(),
            key: key.to_owned(),
            provider,
            current: RwLock::new(loaded),
            log,
        })
    }
}

impl ResolvesServerCert for CertFiles {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        {
            let current = self.current.read().ok()?;
            if current.checked.elapsed() < CERT_CHECK {
                return Some(current.key.clone());
            }
        }
        let mut current = self.current.write().ok()?;
        current.checked = Instant::now();
        let now = modified(&self.cert, &self.key);
        if now != current.changed {
            // While a renewal is half written, the old certificate stays until the new one reads.
            match read_cert(&self.cert, &self.key, &self.provider) {
                Ok(fresh) => {
                    log!(self.log, "account-cert-reloaded");
                    *current = fresh;
                }
                Err(e) if current.failed != Some(now) => {
                    log!(self.log, "account-cert-unread", why = format!("{e:#}"));
                    current.failed = Some(now);
                }
                Err(_) => {}
            }
        }
        Some(current.key.clone())
    }
}

fn modified(cert: &Path, key: &Path) -> FileTimes {
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    (time(cert), time(key))
}

fn read_cert(cert: &Path, key: &Path, provider: &rustls::crypto::CryptoProvider) -> Result<Loaded> {
    let changed = modified(cert, key);
    let chain = CertificateDer::pem_file_iter(cert)
        .with_context(|| format!("[account] cert {}", cert.display()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .with_context(|| format!("[account] cert {}", cert.display()))?;
    anyhow::ensure!(
        !chain.is_empty(),
        "[account] cert {}: no certificate",
        cert.display()
    );
    let private = PrivateKeyDer::from_pem_file(key)
        .with_context(|| format!("[account] key {}", key.display()))?;
    let certified = CertifiedKey::from_der(chain, private, provider).with_context(|| {
        format!(
            "[account] {} and {} do not match",
            cert.display(),
            key.display()
        )
    })?;
    Ok(Loaded {
        key: Arc::new(certified),
        changed,
        failed: None,
        checked: Instant::now(),
    })
}

pub async fn serve(listener: TcpListener, acceptor: TlsAcceptor, service: Arc<AccountService>) {
    let slots = Slots::new(CONNECTIONS, PER_ADDRESS);
    loop {
        let (sock, peer, slot) = next_connection(&listener, &slots, &service.log, "account").await;
        let (acceptor, service) = (acceptor.clone(), service.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let _ =
                tokio::time::timeout(CONNECTION_TIME, connection(sock, peer, acceptor, service))
                    .await;
        });
    }
}

async fn connection(
    sock: TcpStream,
    peer: SocketAddr,
    acceptor: TlsAcceptor,
    service: Arc<AccountService>,
) -> std::io::Result<()> {
    let tls = acceptor.accept(sock).await?;
    let mut reader = BufReader::new(tls);
    let answer = match request::read(&mut reader, MAX_BODY).await {
        Ok(Some(request)) => {
            service
                .handle(&request.method, &request.path, &request.body, peer.ip())
                .await
        }
        Ok(None) => return Ok(()), // Closed without asking
        Err(Malformed) => Answer::error(400, "bad-request"),
    };
    let body = answer.body.to_string();
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        answer.status,
        reason(answer.status),
        body.len()
    );
    let tls = reader.get_mut();
    tls.write_all(head.as_bytes()).await?;
    tls.write_all(body.as_bytes()).await?;
    tls.shutdown().await
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}
