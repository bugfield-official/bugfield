//! Structured event log: one JSON object per line, UTC timestamps. Writes go through a
//! bounded queue to one writer thread, so network tasks go on while the disk works: when the
//! queue is full (the disk stalls) lines are dropped, and "log-dropped" says how many once there
//! is room. The file is kept in pieces of a set size ([log] in bugfield.toml).

use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, TrySendError},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Map, Value, json};

use crate::config::LogSettings;

/// Lines that may wait for the writer.
const QUEUE: usize = 65_536;

#[derive(Clone)]
pub struct Log {
    tx: Option<mpsc::SyncSender<Entry>>,
    /// Lines a full queue dropped since the last report.
    dropped: Arc<AtomicU64>,
    requests: bool,
}

enum Entry {
    Line(String),
    /// A wait: the writer replies on this channel once every line sent before it is written.
    Flush(mpsc::Sender<()>),
}

impl Log {
    /// Log to a file with the default settings (`open_with`), or to stderr when `path` is None.
    pub fn open(path: Option<PathBuf>) -> std::io::Result<Self> {
        match path {
            Some(p) => Self::open_with(&p, &LogSettings::default()),
            None => Self::writing_to(std::io::stderr(), QUEUE),
        }
    }

    /// Log to a file, appended to (created along with its folder if missing).
    pub fn open_with(path: &Path, settings: &LogSettings) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = Pieces::open(path, settings.max_mb * 1_000_000, settings.keep)?;
        Ok(Self {
            requests: settings.requests,
            ..Self::writing_to(file, QUEUE)?
        })
    }

    /// Log to `out`, given one whole line a write, with up to `queue` lines waiting.
    pub fn writing_to(out: impl Write + Send + 'static, queue: usize) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(queue);
        let dropped = Arc::new(AtomicU64::new(0));
        let unreported = dropped.clone();
        std::thread::Builder::new()
            .name("log".into())
            .spawn(move || write_lines(&rx, out, &unreported))?;
        Ok(Self {
            tx: Some(tx),
            dropped,
            requests: false,
        })
    }

    /// A log that writes nothing, for tests that don't read it.
    pub fn null() -> Self {
        Self {
            tx: None,
            dropped: Arc::default(),
            requests: false,
        }
    }

    /// Whether the lines every request brings are wanted ([log] requests).
    pub fn requests(&self) -> bool {
        self.requests
    }

    pub fn event(&self, kind: &str, fields: Value) {
        let Some(tx) = &self.tx else { return };
        if let Err(TrySendError::Full(_)) = tx.try_send(Entry::Line(line(kind, fields))) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Wait until every line logged so far is written (before the process exits).
    pub fn flush(&self) {
        let Some(tx) = &self.tx else { return };
        let (done, written) = mpsc::channel();
        if tx.send(Entry::Flush(done)).is_ok() {
            let _ = written.recv();
        }
    }
}

/// An event as its line, newline included.
fn line(kind: &str, fields: Value) -> String {
    // The event's own time and kind go in last, so a field of the same name can't hide them.
    let mut m = match fields {
        Value::Object(f) => f,
        _ => Map::new(),
    };
    m.insert("t".into(), Value::String(utc_now()));
    m.insert("kind".into(), Value::String(kind.into()));
    format!("{}\n", Value::Object(m))
}

/// The writer: every line as it comes, handed to the system whenever the queue is empty. A line
/// the disk refuses is lost and the server goes on.
fn write_lines(rx: &mpsc::Receiver<Entry>, mut out: impl Write, dropped: &AtomicU64) {
    while let Ok(first) = rx.recv() {
        for entry in std::iter::once(first).chain(rx.try_iter()) {
            match entry {
                Entry::Line(line) => {
                    let _ = out.write_all(line.as_bytes());
                }
                Entry::Flush(done) => {
                    report_dropped(&mut out, dropped);
                    let _ = out.flush();
                    let _ = done.send(());
                }
            }
        }
        report_dropped(&mut out, dropped);
        let _ = out.flush();
    }
}

fn report_dropped(out: &mut impl Write, dropped: &AtomicU64) {
    let lost = dropped.swap(0, Ordering::Relaxed);
    if lost > 0 {
        let _ = out.write_all(line("log-dropped", json!({ "lines": lost })).as_bytes());
    }
}

/// A file kept in pieces: one that reached its size becomes `<name>.1`, the older ones move up a
/// number, and past `keep` of them the oldest goes. Each write is one whole line.
struct Pieces {
    path: PathBuf,
    out: BufWriter<File>,
    size: u64,
    max: u64,
    keep: u32,
}

impl Pieces {
    fn open(path: &Path, max: u64, keep: u32) -> std::io::Result<Self> {
        let file = append(path)?;
        Ok(Self {
            size: file.metadata()?.len(),
            out: BufWriter::new(file),
            path: path.into(),
            max,
            keep,
        })
    }

    /// The `n`th newest finished piece.
    fn piece(&self, n: u32) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(format!(".{n}"));
        name.into()
    }

    fn next_piece(&mut self) -> std::io::Result<()> {
        self.out.flush()?;
        for n in (1..self.keep).rev() {
            let from = self.piece(n);
            if from.exists() {
                std::fs::rename(from, self.piece(n + 1))?;
            }
        }
        std::fs::rename(&self.path, self.piece(1))?;
        self.out = BufWriter::new(append(&self.path)?);
        Ok(())
    }
}

impl Write for Pieces {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        let len = line.len() as u64;
        if self.size > 0 && self.size + len > self.max {
            // When the files cannot be moved the log goes on in this one, for another piece's size.
            let _ = self.next_piece();
            self.size = 0;
        }
        self.out.write_all(line)?;
        self.size += len;
        Ok(line.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

fn append(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// `log!(log, "kind", key = value, ...)`
#[macro_export]
macro_rules! log {
    ($log:expr, $kind:expr $(, $k:ident = $v:expr)* $(,)?) => {
        $log.event($kind, serde_json::json!({ $(stringify!($k): $v),* }))
    };
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn utc_now() -> String {
    let s = unix_now();
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    let (y, mo, d) = civil(days);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 -> (year, month, day), proleptic Gregorian. Howard Hinnant's
/// `civil_from_days`: <https://howardhinnant.github.io/date_algorithms.html#civil_from_days>
pub fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}
