//! The rules of launcher accounts: which names and passwords are accepted, how passwords are
//! stored (an Argon2id hash, never the password itself), and how many attempts an address or a
//! name may make before further ones are refused for a while.

use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

/// Account names: letters, digits, `_`, `-`, `.`; this many characters.
pub const NAME_LEN: std::ops::RangeInclusive<usize> = 3..=24;
/// Passwords: any characters, this many.
pub const PASSWORD_LEN: std::ops::RangeInclusive<usize> = 8..=128;

/// Why a name or password is refused; each is a code the launcher shows in its own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    BadName,
    BadPassword,
}

impl Refused {
    pub fn code(self) -> &'static str {
        match self {
            Refused::BadName => "bad-name",
            Refused::BadPassword => "bad-password",
        }
    }
}

/// A name a new account may take: [`NAME_LEN`] characters of ASCII letters, digits, `_`, `-`
/// and `.`, starting with a letter or digit, and not all digits (those would read as a
/// player's UID).
pub fn check_name(name: &str) -> Result<(), Refused> {
    let fine = NAME_LEN.contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && !name.bytes().all(|b| b.is_ascii_digit());
    if fine { Ok(()) } else { Err(Refused::BadName) }
}

/// A password: [`PASSWORD_LEN`] characters, not the name itself.
pub fn check_password(name: &str, password: &str) -> Result<(), Refused> {
    let len = password.chars().count();
    if PASSWORD_LEN.contains(&len) && !password.eq_ignore_ascii_case(name) {
        Ok(())
    } else {
        Err(Refused::BadPassword)
    }
}

/// The password's Argon2id hash (OWASP's parameters: 19 MiB, 2 passes), with a fresh salt.
/// Slow on purpose: run it off the async threads.
pub fn hash_password(password: &str) -> String {
    Argon2::default()
        .hash_password(password.as_bytes())
        .expect("hashing a password of checked length")
        .to_string()
}

/// The password matches the stored hash. A hash that does not read matches nothing.
pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| {
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
}

/// Spends the time a real check takes, for a name with no password, so an answer's timing
/// does not tell which names exist.
pub fn verify_nothing(password: &str) {
    static DUMMY: OnceLock<String> = OnceLock::new();
    let hash = DUMMY.get_or_init(|| hash_password("no account has this password"));
    verify_password(password, hash);
}

/// Counts events per key over a sliding window; a key that reached the limit is held back until
/// its oldest event leaves the window.
pub struct Limiter {
    window: Duration,
    max: usize,
    events: HashMap<String, VecDeque<Instant>>,
    /// Past this many keys, keys with nothing left in the window are dropped.
    prune_above: usize,
}

/// The fewest keys a limiter prunes at. After a pruning that still leaves many keys (all
/// within the window), the next one waits until there are twice as many, so pruning costs no
/// more than adding keys, however many there are.
pub const PRUNE_ABOVE: usize = 10_000;

impl Limiter {
    pub fn new(max: usize, window: Duration) -> Self {
        Limiter {
            window,
            max,
            events: HashMap::new(),
            prune_above: PRUNE_ABOVE,
        }
    }

    /// The key may act now.
    pub fn allows(&mut self, key: &str, now: Instant) -> bool {
        match self.events.get_mut(key) {
            Some(times) => {
                forget_before(times, now, self.window);
                times.len() < self.max
            }
            None => true,
        }
    }

    pub fn record(&mut self, key: &str, now: Instant) {
        if self.events.len() > self.prune_above {
            let window = self.window;
            self.events.retain(|_, times| {
                forget_before(times, now, window);
                !times.is_empty()
            });
            self.prune_above = PRUNE_ABOVE.max(self.events.len() * 2);
        }
        self.events
            .entry(key.to_owned())
            .or_default()
            .push_back(now);
    }

    /// Takes back one event recorded for the key at `at` (an attempt counted before its outcome
    /// was known that turned out not to count); the key's other events stay.
    pub fn take_back(&mut self, key: &str, at: Instant) {
        if let Some(times) = self.events.get_mut(key) {
            if let Some(i) = times.iter().position(|t| *t == at) {
                times.remove(i);
            }
            if times.is_empty() {
                self.events.remove(key);
            }
        }
    }

    /// Forgets the key's events (a login that worked).
    pub fn clear(&mut self, key: &str) {
        self.events.remove(key);
    }

    pub fn keys(&self) -> usize {
        self.events.len()
    }
}

fn forget_before(times: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while times
        .front()
        .is_some_and(|t| now.saturating_duration_since(*t) >= window)
    {
        times.pop_front();
    }
}

/// Why `--set-password` did nothing.
#[derive(Debug, thiserror::Error)]
pub enum SetPasswordError {
    #[error("no account is named {0:?}")]
    NoSuchAccount(String),
    #[error("the password must be {min} to {max} characters and not the name", min = PASSWORD_LEN.start(), max = PASSWORD_LEN.end())]
    BadPassword,
    #[error(transparent)]
    Store(#[from] rusqlite::Error),
}

/// Sets the password of the account named `name` (case-insensitive).
///
/// Logs the account out everywhere and revokes its game token at once.
/// Returns the account's name as stored.
pub fn set_password(
    db: &mut crate::store::Db,
    name: &str,
    password: &str,
) -> Result<String, SetPasswordError> {
    let account = db
        .credentials_by_name(name.trim())?
        .ok_or_else(|| SetPasswordError::NoSuchAccount(name.trim().to_owned()))?;
    check_password(&account.name, password).map_err(|_| SetPasswordError::BadPassword)?;
    let hash = hash_password(password);
    db.transaction(|db| db.set_password_hash(account.uid, &hash))?;
    Ok(account.name)
}

/// A fresh random token (64 hex digits): device tokens, game login tokens.
pub fn new_token() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b);
    hex::encode(b)
}
