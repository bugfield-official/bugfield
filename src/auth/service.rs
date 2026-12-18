//! The launcher's account service ([account] in bugfield.toml), served over HTTPS by
//! net::https. JSON in and out, one POST request per connection:
//!
//!   /account/register {name, password}  -> {uid, name, device}   a new account, logged in
//!   /account/login    {name, password}  -> {uid, name, device}
//!   /account/play     {device}          -> {uid, name, token}    a login token for the game
//!   /account/check    {device}          -> {uid, name}           still logged in (no game login)
//!   /account/events   {device}          -> {events}              the event banners the
//!                                                                player's game shows
//!                                                                (game::banners)
//!   /account/logout   {device}          -> {}
//!   /account/password {device, password, new_password}
//!                                       -> {uid, name, device}   the password changed: every
//!                                                                other launcher logged out,
//!                                                                the account's player sent
//!                                                                out of the game
//!
//! `device` keeps a launcher logged in (`[account] device_days`, renewed by each use) without
//! keeping the password; `token` is the game's own login token (`[auth] token_ttl`).
//! Failures are `{"error": code}`, codes the launcher shows on its side.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};

use super::rules::{self, Limiter, new_token};
use crate::config::AccountSettings;
use crate::game::banners::EventBanners;
use crate::game::{Event, PlayerState};
use crate::log;
use crate::log::{Log, unix_now};
use crate::net::limits::address_key;
use crate::store::{self, Account, Db, StoreHandle};

/// Password hashes worked out at once (each is slow and memory-hungry on purpose:
/// rules::hash_password).
const HASHING_AT_ONCE: usize = 2;
/// How long a request may wait for a hashing slot before it is told the server is busy.
const HASHING_WAIT: Duration = Duration::from_secs(5);

pub struct AccountService {
    pub settings: AccountSettings,
    /// Seconds a game login token lasts.
    pub token_ttl: i64,
    pub store: StoreHandle,
    pub log: Log,
    /// The game's event banners, for `/account/events`.
    banners: Arc<EventBanners>,
    /// The game's events: a changed password sends the account's player away
    /// (Event::PasswordChanged).
    game: mpsc::Sender<Event>,
    limits: Mutex<Limits>,
    hashing: Semaphore,
    hashing_wait: Duration,
}

/// Attempts held back, per address as connection limits count it (an IPv6 /64 is one address,
/// limits::address_key). Each attempt is counted before its outcome is known, so attempts
/// sent together cannot all pass the check; it is taken back when it does not count.
struct Limits {
    /// Failed logins from one address. A wrong current password when changing it counts
    /// here too, so a launcher left logged in gives no second way to guess it.
    login_address: Limiter,
    /// Failed logins to one name from one address, wrong current passwords included. Never
    /// per name alone: that would let anyone lock a player out by failing on purpose.
    login_name: Limiter,
    /// Accounts made from one address.
    register_address: Limiter,
    /// Unknown device tokens from one address, to play, check or log out.
    device_address: Limiter,
}

/// Which of [`Limits`] an attempt counts against.
type Pick = fn(&mut Limits) -> &mut Limiter;

/// A password attempt counted against the address and against the address with the name,
/// before it is known whether the password is right.
struct PasswordAttempt {
    address_key: String,
    address_at: Instant,
    name_key: String,
    name_at: Instant,
}

impl Limits {
    fn new() -> Self {
        let minutes = |m: u64| Duration::from_secs(m * 60);
        Limits {
            login_address: Limiter::new(20, minutes(10)),
            login_name: Limiter::new(10, minutes(10)),
            register_address: Limiter::new(5, minutes(60)),
            device_address: Limiter::new(30, minutes(10)),
        }
    }
}

/// An answer: the HTTP status and the JSON body.
#[derive(Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub body: Value,
}

impl Answer {
    fn ok(body: Value) -> Self {
        Answer { status: 200, body }
    }

    pub(crate) fn error(status: u16, code: &str) -> Self {
        Answer {
            status,
            body: json!({ "error": code }),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameAndPassword {
    name: String,
    password: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    device: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewPassword {
    device: String,
    /// The current password: a launcher left logged in is not enough to change it.
    password: String,
    new_password: String,
}

impl AccountService {
    pub fn new(
        settings: AccountSettings,
        token_ttl: i64,
        store: StoreHandle,
        log: Log,
        banners: Arc<EventBanners>,
        game: mpsc::Sender<Event>,
    ) -> Self {
        AccountService {
            settings,
            token_ttl,
            store,
            log,
            banners,
            game,
            limits: Mutex::new(Limits::new()),
            hashing: Semaphore::new(HASHING_AT_ONCE),
            hashing_wait: HASHING_WAIT,
        }
    }

    /// The same service, working out `at_once` password hashes at a time; a request waits `wait`
    /// for a free slot before it is told the server is busy.
    pub fn hashing(mut self, at_once: usize, wait: Duration) -> Self {
        self.hashing = Semaphore::new(at_once);
        self.hashing_wait = wait;
        self
    }

    /// Answers one request from `address`.
    pub async fn handle(&self, method: &str, path: &str, body: &[u8], address: IpAddr) -> Answer {
        if method != "POST" {
            return Answer::error(405, "method");
        }
        let answer = match path {
            "/account/register" => match serde_json::from_slice(body) {
                Ok(form) => self.register(form, address).await,
                Err(_) => Answer::error(400, "bad-request"),
            },
            "/account/login" => match serde_json::from_slice(body) {
                Ok(form) => self.login(form, address).await,
                Err(_) => Answer::error(400, "bad-request"),
            },
            "/account/play" => match serde_json::from_slice(body) {
                Ok(form) => self.play(form, address).await,
                Err(_) => Answer::error(400, "bad-request"),
            },
            "/account/check" => match serde_json::from_slice(body) {
                Ok(form) => self.check_device(form, address).await,
                Err(_) => Answer::error(400, "bad-request"),
            },
            "/account/events" => match serde_json::from_slice(body) {
                Ok(form) => self.events(form, address).await,
                Err(_) => Answer::error(400, "bad-request"),
            },
            "/account/logout" => match serde_json::from_slice(body) {
                Ok(form) => self.logout(form, address).await,
                Err(_) => Answer::error(400, "bad-request"),
            },
            "/account/password" => match serde_json::from_slice(body) {
                Ok(form) => self.change_password(form, address).await,
                Err(_) => Answer::error(400, "bad-request"),
            },
            _ => Answer::error(404, "not-found"),
        };
        log!(
            self.log,
            "account",
            path = path,
            address = address.to_string(),
            status = answer.status,
            error = answer.body.get("error").and_then(Value::as_str)
        );
        answer
    }

    /// Counts an attempt by `key` against the limiter `pick` names. Returns when it was counted,
    /// or `None` when the key is held back.
    fn attempt(&self, pick: Pick, key: &str) -> Option<Instant> {
        let mut limits = self.limits.lock().expect("limits");
        let now = Instant::now();
        let limiter = pick(&mut limits);
        limiter.allows(key, now).then(|| {
            limiter.record(key, now);
            now
        })
    }

    /// Takes back an attempt [`Self::attempt`] counted at `at`.
    fn take_back(&self, pick: Pick, key: &str, at: Instant) {
        pick(&mut self.limits.lock().expect("limits")).take_back(key, at);
    }

    async fn register(&self, form: NameAndPassword, address: IpAddr) -> Answer {
        let name = form.name.trim().to_owned();
        if let Err(refused) =
            rules::check_name(&name).and_then(|()| rules::check_password(&name, &form.password))
        {
            return Answer::error(422, refused.code());
        }
        let key = address_key(address).to_string();
        let Some(tried) = self.attempt(|l| &mut l.register_address, &key) else {
            return Answer::error(429, "too-many-attempts");
        };
        // An attempt that failed for the server's reasons, not the player's, does not count.
        let not_counted = |answer: Answer| {
            self.take_back(|l| &mut l.register_address, &key, tried);
            answer
        };
        let taken = {
            let name = name.clone();
            self.store
                .call(move |db| db.credentials_by_name(&name))
                .await
        };
        match taken {
            Ok(Some(_)) => return Answer::error(409, "name-taken"),
            Ok(None) => {}
            Err(_) => return not_counted(Answer::error(500, "server-error")),
        }
        let Some(hash) = self.hash(form.password).await else {
            return not_counted(Answer::error(503, "busy"));
        };
        let device = new_token();
        let (ttl, issued) = (self.settings.device_ttl, device.clone());
        let created = {
            let name = name.clone();
            self.store
                .call(move |db| {
                    db.transaction(|db| {
                        let uid = db.create_account_with_password(&name, &hash)?;
                        if let Some(uid) = uid {
                            db.issue_device(uid, ttl, &issued)?;
                        }
                        Ok(uid)
                    })
                })
                .await
        };
        match created {
            Ok(Some(uid)) => {
                Answer::ok(json!({"uid": uid.to_string(), "name": name, "device": device}))
            }
            Ok(None) => Answer::error(409, "name-taken"),
            Err(_) => not_counted(Answer::error(500, "server-error")),
        }
    }

    /// Counts a password attempt from `address` against the login limits, before its outcome is
    /// known. Returns its address key and when it was counted, or the answer when held back.
    fn address_attempt(&self, address: IpAddr) -> Result<(String, Instant), Answer> {
        let key = address_key(address).to_string();
        match self.attempt(|l| &mut l.login_address, &key) {
            Some(at) => Ok((key, at)),
            None => Err(Answer::error(429, "too-many-attempts")),
        }
    }

    /// Counts the attempt [`Self::address_attempt`] counted for the address against `name`
    /// too; when the name is held back, the address's attempt is taken back and the answer is
    /// returned.
    fn name_attempt(
        &self,
        (address_key, address_at): (String, Instant),
        name: &str,
    ) -> Result<PasswordAttempt, Answer> {
        let name_key = format!("{address_key} {}", name.to_ascii_lowercase());
        match self.attempt(|l| &mut l.login_name, &name_key) {
            Some(name_at) => Ok(PasswordAttempt {
                address_key,
                address_at,
                name_key,
                name_at,
            }),
            None => {
                self.take_back(|l| &mut l.login_address, &address_key, address_at);
                Err(Answer::error(429, "too-many-attempts"))
            }
        }
    }

    /// The attempt failed for the server's reasons, not the player's: it does not count.
    fn not_counted(&self, tried: &PasswordAttempt, answer: Answer) -> Answer {
        self.take_back(
            |l| &mut l.login_address,
            &tried.address_key,
            tried.address_at,
        );
        self.take_back(|l| &mut l.login_name, &tried.name_key, tried.name_at);
        answer
    }

    /// The password was right: the attempt is taken back, and the address's failures for the
    /// name forgotten; its failures for other names stay.
    fn password_right(&self, tried: &PasswordAttempt) {
        self.take_back(
            |l| &mut l.login_address,
            &tried.address_key,
            tried.address_at,
        );
        self.limits
            .lock()
            .expect("limits")
            .login_name
            .clear(&tried.name_key);
    }

    async fn login(&self, form: NameAndPassword, address: IpAddr) -> Answer {
        let name = form.name.trim().to_owned();
        let from_address = match self.address_attempt(address) {
            Ok(counted) => counted,
            Err(held_back) => return held_back,
        };
        // No account has a name outside the rules, so this is a failed login, and no per-name count
        // is kept for a name that cannot exist.
        if rules::check_name(&name).is_err() {
            return Answer::error(401, "wrong-login");
        }
        let tried = match self.name_attempt(from_address, &name) {
            Ok(tried) => tried,
            Err(held_back) => return held_back,
        };
        let not_counted = |answer| self.not_counted(&tried, answer);
        let found = {
            let name = name.clone();
            self.store
                .call(move |db| db.credentials_by_name(&name))
                .await
        };
        let found = match found {
            Ok(found) => found,
            Err(_) => return not_counted(Answer::error(500, "server-error")),
        };
        let stored = found.as_ref().and_then(|c| c.password_hash.clone());
        let Some(matched) = self.check(form.password, stored).await else {
            return not_counted(Answer::error(503, "busy"));
        };
        let credentials = match found {
            None => return Answer::error(401, "wrong-login"),
            Some(c) if c.password_hash.is_none() => return Answer::error(403, "no-password"),
            Some(_) if !matched => return Answer::error(401, "wrong-login"),
            Some(c) => c,
        };
        self.password_right(&tried);
        let device = new_token();
        let (uid, ttl, issued) = (credentials.uid, self.settings.device_ttl, device.clone());
        match self
            .store
            .call(move |db| db.transaction(|db| db.issue_device(uid, ttl, &issued)))
            .await
        {
            Ok(()) => Answer::ok(json!({
                "uid": credentials.uid.to_string(),
                "name": credentials.name,
                "device": device
            })),
            Err(_) => Answer::error(500, "server-error"),
        }
    }

    async fn play(&self, form: Device, address: IpAddr) -> Answer {
        let token = new_token();
        let (token_ttl, issued) = (self.token_ttl, token.clone());
        let used = self
            .use_device(form, address, move |db, account| {
                db.issue_token(account.uid, token_ttl, &issued)
            })
            .await;
        match used {
            Ok(account) => Answer::ok(json!({
                "uid": account.uid.to_string(),
                "name": account.name,
                "token": token
            })),
            Err(refused) => refused,
        }
    }

    /// Whether a launcher is still logged in: its account, and no game login.
    async fn check_device(&self, form: Device, address: IpAddr) -> Answer {
        match self.use_device(form, address, |_, _| Ok(())).await {
            Ok(account) => Answer::ok(json!({
                "uid": account.uid.to_string(),
                "name": account.name
            })),
            Err(refused) => refused,
        }
    }

    /// The event banners the account's player sees in the game now (game::banners).
    ///
    /// There are none for an account that has not made its player yet. The device is checked
    /// and renewed as /account/check does.
    async fn events(&self, form: Device, address: IpAddr) -> Answer {
        let account = match self.use_device(form, address, |_, _| Ok(())).await {
            Ok(account) => account,
            Err(refused) => return refused,
        };
        let uid = account.uid;
        let stored = self
            .store
            .call(move |db| {
                let Some(row) = db.player_of_account(uid)? else {
                    return Ok(None);
                };
                let data = db.load_player_data(row.player_id)?;
                Ok(Some((row, data)))
            })
            .await;
        let player = match stored {
            Ok(None) => return Answer::ok(json!({"events": []})),
            Ok(Some((row, data))) => PlayerState::load(row, data).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match player {
            Ok(p) => Answer::ok(self.banners.answer(Some(&p), unix_now())),
            Err(error) => {
                log!(self.log, "account-events-unread", uid = uid, error = error);
                Answer::error(500, "server-error")
            }
        }
    }

    /// The account the launcher's device keeps it logged in to.
    ///
    /// The device is renewed for another `device_ttl`, and `then` is done for the account in the
    /// same transaction. An unknown device counts as a guess from `address`; the error is the
    /// answer to send.
    async fn use_device(
        &self,
        form: Device,
        address: IpAddr,
        then: impl FnOnce(&Db, &Account) -> store::Result<()> + Send + 'static,
    ) -> Result<Account, Answer> {
        let key = address_key(address).to_string();
        let Some(tried) = self.attempt(|l| &mut l.device_address, &key) else {
            return Err(Answer::error(429, "too-many-attempts"));
        };
        let device_ttl = self.settings.device_ttl;
        let found = self
            .store
            .call(move |db| {
                db.transaction(|db| {
                    let Some(account) = db.use_device(&form.device, device_ttl)? else {
                        return Ok(None);
                    };
                    then(db, &account)?;
                    Ok(Some(account))
                })
            })
            .await;
        if !matches!(found, Ok(None)) {
            self.take_back(|l| &mut l.device_address, &key, tried);
        }
        match found {
            Ok(Some(account)) => Ok(account),
            Ok(None) => Err(Answer::error(401, "bad-device")),
            Err(_) => Err(Answer::error(500, "server-error")),
        }
    }

    /// Logs a launcher out, and ends the account's game login. The answer is the same whether
    /// the device was known or not, but an unknown one counts as a guess.
    async fn logout(&self, form: Device, address: IpAddr) -> Answer {
        let key = address_key(address).to_string();
        let Some(tried) = self.attempt(|l| &mut l.device_address, &key) else {
            return Answer::error(429, "too-many-attempts");
        };
        match self
            .store
            .call(move |db| db.transaction(|db| db.revoke_device(&form.device)))
            .await
        {
            Ok(known) => {
                if known {
                    self.take_back(|l| &mut l.device_address, &key, tried);
                }
                Answer::ok(json!({}))
            }
            Err(_) => {
                self.take_back(|l| &mut l.device_address, &key, tried);
                Answer::error(500, "server-error")
            }
        }
    }

    /// Changes the password of the account a launcher is logged in to.
    ///
    /// The current password must be given, and a wrong one counts against the same limits as a
    /// wrong login; the new one follows the rules of registering. Every other launcher is logged
    /// out and the game login ends (as the owner's `--set-password` does), and its player, if in
    /// the game, is sent away at once (game::Event::PasswordChanged). This launcher gets a new
    /// device and stays logged in.
    async fn change_password(&self, form: NewPassword, address: IpAddr) -> Answer {
        let device = Device {
            device: form.device,
        };
        let account = match self
            .use_device(device.clone(), address, |_, _| Ok(()))
            .await
        {
            Ok(account) => account,
            Err(refused) => return refused,
        };
        // Refused before counting: a new password outside the rules uses up no attempt.
        if let Err(refused) = rules::check_password(&account.name, &form.new_password) {
            return Answer::error(422, refused.code());
        }
        let tried = match self
            .address_attempt(address)
            .and_then(|counted| self.name_attempt(counted, &account.name))
        {
            Ok(tried) => tried,
            Err(held_back) => return held_back,
        };
        let uid = account.uid;
        let stored = match self.store.call(move |db| db.password_hash(uid)).await {
            Ok(stored) => stored,
            Err(_) => return self.not_counted(&tried, Answer::error(500, "server-error")),
        };
        let has_password = stored.is_some();
        let Some(matched) = self.check(form.password, stored).await else {
            return self.not_counted(&tried, Answer::error(503, "busy"));
        };
        if !has_password {
            return Answer::error(403, "no-password");
        }
        if !matched {
            return Answer::error(401, "wrong-password");
        }
        self.password_right(&tried);
        let Some(hash) = self.hash(form.new_password).await else {
            return Answer::error(503, "busy");
        };
        let fresh = new_token();
        let (ttl, issued) = (self.settings.device_ttl, fresh.clone());
        let changed = self
            .store
            .call(move |db| {
                db.transaction(|db| {
                    // The launcher may have been logged out meanwhile (another change, the
                    // owner's new password, its own logout): then it changes nothing.
                    match db.use_device(&device.device, ttl)? {
                        Some(still) if still.uid == uid => {}
                        _ => return Ok(false),
                    }
                    db.set_password_hash(uid, &hash)?;
                    db.issue_device(uid, ttl, &issued)?;
                    Ok(true)
                })
            })
            .await;
        match changed {
            Ok(true) => {
                log!(self.log, "account-password-changed", uid = uid);
                // The game is stopping when this fails: nobody is left to send away.
                let _ = self.game.send(Event::PasswordChanged { uid }).await;
                Answer::ok(json!({
                    "uid": uid.to_string(),
                    "name": account.name,
                    "device": fresh
                }))
            }
            Ok(false) => Answer::error(401, "bad-device"),
            Err(_) => Answer::error(500, "server-error"),
        }
    }

    /// The password's hash, worked out off the async threads; `None` when no hashing slot came
    /// free in time.
    async fn hash(&self, password: String) -> Option<String> {
        let _slot = tokio::time::timeout(self.hashing_wait, self.hashing.acquire())
            .await
            .ok()?
            .ok()?;
        tokio::task::spawn_blocking(move || rules::hash_password(&password))
            .await
            .ok()
    }

    /// Whether `password` matches `stored`; with nothing stored the same time is spent and the
    /// answer is no. `None` when no hashing slot came free in time.
    async fn check(&self, password: String, stored: Option<String>) -> Option<bool> {
        let _slot = tokio::time::timeout(self.hashing_wait, self.hashing.acquire())
            .await
            .ok()?
            .ok()?;
        tokio::task::spawn_blocking(move || match stored {
            Some(hash) => rules::verify_password(&password, &hash),
            None => {
                rules::verify_nothing(&password);
                false
            }
        })
        .await
        .ok()
    }
}
