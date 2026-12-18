use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use bugfield::config::LogSettings;
use bugfield::log::{Log, civil};
use serde_json::Value;

/// A file size of one megabyte, `keep` finished files.
fn small(keep: u32) -> LogSettings {
    LogSettings {
        max_mb: 1,
        keep,
        ..Default::default()
    }
}

/// Log the events `from..to`, each a line of about a kilobyte.
fn fill(log: &Log, from: u64, to: u64) {
    let pad = "x".repeat(1000);
    for n in from..to {
        bugfield::log!(log, "filler", n = n, pad = pad);
    }
    log.flush();
}

/// The file's events, every line of it a whole one.
fn events(text: &str) -> Vec<Value> {
    assert!(text.is_empty() || text.ends_with('\n'), "a cut-off line");
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn numbers(path: &Path) -> Vec<u64> {
    (events(&std::fs::read_to_string(path).unwrap()).iter())
        .map(|e| e["n"].as_u64().unwrap())
        .collect()
}

fn piece(path: &Path, n: u32) -> PathBuf {
    path.with_file_name(format!("server.log.{n}"))
}

#[test]
fn civil_dates() {
    assert_eq!(civil(0), (1970, 1, 1));
    assert_eq!(civil(20781), (2026, 11, 24));
    assert_eq!(civil(-1), (1969, 12, 31));
}

/// An event keeps its own kind and time even when a field has the same name.
#[test]
fn a_field_cannot_hide_the_event_kind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.log");
    let log = bugfield::log::Log::open(Some(path.clone())).unwrap();
    bugfield::log!(log, "collected", kind = 8, item = 10_100_001);
    drop(log);
    let line = (0..200)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            std::fs::read_to_string(&path)
                .ok()
                .filter(|s| s.ends_with('\n'))
        })
        .expect("the line is written");
    let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(v["kind"], "collected");
    assert_eq!(v["item"], 10_100_001);
    assert!(v["t"].is_string());
}

// --- the file's pieces --------------------------------------------------------------------

#[test]
fn a_full_file_makes_way_and_only_the_newest_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log").join("server.log");
    let log = Log::open_with(&path, &small(2)).unwrap();
    fill(&log, 0, 4000); // four files' worth
    let (old, newer, now) = (
        numbers(&piece(&path, 2)),
        numbers(&piece(&path, 1)),
        numbers(&path),
    );
    assert!(!piece(&path, 3).exists(), "no more than two finished files");
    for p in [piece(&path, 2), piece(&path, 1), path.clone()] {
        assert!(std::fs::metadata(&p).unwrap().len() <= 1_000_000, "{p:?}");
    }
    let all: Vec<u64> = [old, newer, now].concat();
    let expected: Vec<u64> = (all[0]..4000).collect();
    assert_eq!(all, expected, "oldest to newest, no line lost or doubled");
    assert!(all[0] > 0, "the oldest lines are gone");
}

#[test]
fn a_restart_goes_on_in_the_same_file_until_it_is_full() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.log");
    for start in [0, 300, 600] {
        fill(
            &Log::open_with(&path, &small(3)).unwrap(),
            start,
            start + 300,
        );
    }
    assert_eq!(numbers(&path), (0..900).collect::<Vec<_>>());
    assert!(!piece(&path, 1).exists());
    // What the earlier runs wrote counts toward the size.
    fill(&Log::open_with(&path, &small(3)).unwrap(), 900, 1200);
    let all = [numbers(&piece(&path, 1)), numbers(&path)].concat();
    assert_eq!(all, (0..1200).collect::<Vec<_>>());
}

#[test]
fn a_file_past_its_size_at_the_start_makes_way_whole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.log");
    let before = "y".repeat(1_500_000);
    std::fs::write(&path, &before).unwrap();
    fill(&Log::open_with(&path, &small(1)).unwrap(), 0, 1);
    assert_eq!(std::fs::read_to_string(piece(&path, 1)).unwrap(), before);
    assert_eq!(numbers(&path), [0]);
}

#[test]
fn a_file_that_cannot_make_way_is_written_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.log");
    std::fs::create_dir(piece(&path, 1)).unwrap(); // a file cannot take a folder's name
    fill(&Log::open_with(&path, &small(1)).unwrap(), 0, 1500);
    assert_eq!(numbers(&path), (0..1500).collect::<Vec<_>>());
}

// --- the queue ----------------------------------------------------------------------------

/// A disk that says when a write reaches it and finishes it when told to.
struct Stalling {
    reached: mpsc::Sender<()>,
    go_on: mpsc::Receiver<()>,
    written: Arc<Mutex<Vec<u8>>>,
}

impl Write for Stalling {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        let _ = self.reached.send(());
        let _ = self.go_on.recv(); // an error: the test let go, every write passes
        self.written.lock().unwrap().extend_from_slice(line);
        Ok(line.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_stalled_disk_drops_lines_past_the_queue_and_says_how_many() {
    let (reached, at_disk) = mpsc::channel();
    let (let_go, go_on) = mpsc::channel();
    let written = Arc::new(Mutex::new(vec![]));
    let disk = Stalling {
        reached,
        go_on,
        written: written.clone(),
    };
    let log = Log::writing_to(disk, 2).unwrap();
    bugfield::log!(log, "e", n = 0);
    at_disk.recv().unwrap(); // the writer holds line 0: the queue is empty
    for n in 1..6 {
        bugfield::log!(log.clone(), "e", n = n); // 1 and 2 wait, 3 to 5 find no room
    }
    drop(let_go);
    log.flush();
    bugfield::log!(log, "e", n = 6);
    log.flush();
    let events = events(&String::from_utf8(written.lock().unwrap().clone()).unwrap());
    let said: Vec<(&str, u64)> = (events.iter())
        .map(|e| match e["kind"].as_str().unwrap() {
            "log-dropped" => ("dropped", e["lines"].as_u64().unwrap()),
            _ => ("line", e["n"].as_u64().unwrap()),
        })
        .collect();
    assert_eq!(
        said,
        [
            ("line", 0),
            ("line", 1),
            ("line", 2),
            ("dropped", 3),
            ("line", 6)
        ],
        "reported once, then the log goes on"
    );
}

/// A disk whose first `failures` writes fail.
struct Failing {
    failures: usize,
    written: Arc<Mutex<Vec<u8>>>,
}

impl Write for Failing {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        if self.failures > 0 {
            self.failures -= 1;
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.written.lock().unwrap().extend_from_slice(line);
        Ok(line.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_line_that_cannot_be_written_does_not_stop_the_log() {
    let written = Arc::new(Mutex::new(vec![]));
    let disk = Failing {
        failures: 2,
        written: written.clone(),
    };
    let log = Log::writing_to(disk, 8).unwrap();
    for n in 0..4 {
        bugfield::log!(log, "e", n = n);
    }
    log.flush();
    let events = events(&String::from_utf8(written.lock().unwrap().clone()).unwrap());
    let kept: Vec<u64> = events.iter().map(|e| e["n"].as_u64().unwrap()).collect();
    assert_eq!(kept, [2, 3]);
}

#[test]
fn request_lines_follow_the_setting() {
    let dir = tempfile::tempdir().unwrap();
    for requests in [true, false] {
        let settings = LogSettings {
            requests,
            ..Default::default()
        };
        let log = Log::open_with(&dir.path().join("server.log"), &settings).unwrap();
        assert_eq!(log.requests(), requests);
        assert_eq!(log.clone().requests(), requests);
    }
    let usual = Log::open(Some(dir.path().join("server.log"))).unwrap();
    assert!(!usual.requests(), "left out unless asked for");
    let null = Log::null();
    assert!(!null.requests());
    bugfield::log!(null, "e");
    null.flush(); // nothing to wait for
}
