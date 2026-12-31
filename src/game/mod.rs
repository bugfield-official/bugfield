//! The game: one actor task owns all game state (sessions, online players, the world) and
//! handles every request in arrival order, so no state is shared between threads and no lock
//! is taken. Handlers are plain functions over a `Ctx`; anything slow (loading a player,
//! database reads) runs elsewhere and comes back as an `Event::Resume`.
//!
//! Writes leave each request as one `UnitOfWork` for the store thread; replies leave through
//! the session's outbox to its connection's writer.

pub mod aberrant;
pub mod ability;
pub mod abyss;
pub mod abyss_ranks;
pub mod achieve;
pub mod actions;
pub mod activity_quests;
pub mod archive;
pub mod areas;
pub mod atlas;
pub mod attachments;
pub mod bag;
pub mod banners;
pub mod battle_pass;
pub mod bless_trees;
pub mod buffs;
pub mod campfires;
pub mod carousel;
pub mod certificates;
pub mod chairs;
pub mod challenge;
pub mod character;
pub mod character_achievements;
pub mod chat;
pub mod chests;
pub mod collection;
pub mod crafting;
pub mod daily_mails;
pub mod dice;
pub mod dismantle;
pub mod dungeon;
pub mod dye;
pub mod encounters;
pub mod equipment;
pub mod error;
pub mod explore;
pub mod fallen;
pub mod fatigue;
pub mod field_keys;
pub mod fireworks;
pub mod fishing;
pub mod friend;
pub mod friend_info;
pub mod friendship;
pub mod full_pick;
pub mod furniture;
pub mod gacha;
pub mod gacha_news;
pub mod game_coins;
pub mod game_hall;
pub mod gaps;
pub mod garden;
pub mod gates;
pub mod gathering;
pub mod gear;
pub mod gear_lock;
pub mod generic;
pub mod growth;
pub mod handbook;
pub mod hot;
pub mod inventory;
pub mod investigations;
pub mod items;
pub mod kill_drops;
pub mod life;
pub mod likes;
pub mod mail;
pub mod missions;
pub mod moderation;
pub mod month_card;
pub mod moons;
pub mod music;
pub mod new_player;
pub mod notice;
pub mod others;
pub mod outfit;
pub mod periods;
pub mod pets;
pub mod photos;
pub mod play_rewards;
pub mod player;
pub mod poster_book;
pub mod poster_stars;
pub mod pots;
pub mod presets;
pub mod profile;
pub mod puzzles;
pub mod quests;
pub mod redeem;
pub mod regular_events;
pub mod rolls;
pub mod rota;
pub mod router;
pub mod scene;
pub mod session;
pub mod shop;
pub mod side_jobs;
pub mod sign_in;
pub mod snowmen;
pub mod social;
pub mod stamina;
pub mod state;
pub mod strengthen;
pub mod supply_box;
pub mod temp_pack;
pub mod tools;
pub mod turntables;
pub mod vehicles;
pub mod visits;
pub mod watch_step;
pub mod weather;
pub mod wishing;
pub mod words;
pub mod world;
pub mod world_level;

use std::{collections::HashMap, future::Future, sync::Arc};

use tokio::sync::{mpsc, oneshot};

use crate::auth::rules::Limiter;
use crate::config::Settings;
use crate::gamedata::GameData;
use crate::log;
use crate::log::Log;
use crate::proto::{Head, MsgId, pb};
use crate::store::{StoreHandle, UnitOfWork};

pub use error::{HandlerResult, Refused, refuse};
pub use session::{Outbox, Outgoing, Session, SessionId};
pub use state::PlayerState;
pub use world::World;

/// What the game reads and never changes while running (and the item row counter, the wrong
/// redeem codes and the bad photo files).
pub struct Shared {
    pub settings: Settings,
    pub data: Arc<GameData>,
    pub log: Log,
    pub store: StoreHandle,
    /// The last item row id handed out: new bag rows are numbered here, so memory knows a
    /// row's id before the store writes it.
    pub item_rows: std::sync::atomic::AtomicI64,
    /// Each player's wrong redeem codes of late (game::redeem).
    pub wrong_codes: std::sync::Mutex<Limiter>,
    /// Each player's uploads of late that were no pictures of the game (game::photos).
    pub bad_photos: std::sync::Mutex<Limiter>,
    /// The Photo Wall's pictures, and the word that some are to be removed (game::photos::tidy).
    pub pictures: crate::pictures::Pictures,
    pub photo_trash: Arc<tokio::sync::Notify>,
}

impl Shared {
    /// Counts a player's redeem code as wrong until it turns out right; false when they were
    /// wrong too often already.
    pub fn redeem_try(&self, player_id: u32, at: std::time::Instant) -> bool {
        attempt(&self.wrong_codes, player_id, at)
    }

    pub fn redeem_try_was_right(&self, player_id: u32, at: std::time::Instant) {
        take_back(&self.wrong_codes, player_id, at);
    }

    /// Counts a player's photo file as bad until it turns out good; false when too many were bad
    /// already.
    pub fn bad_photo(&self, player_id: u32, at: std::time::Instant) -> bool {
        attempt(&self.bad_photos, player_id, at)
    }

    pub fn photo_was_good(&self, player_id: u32, at: std::time::Instant) {
        take_back(&self.bad_photos, player_id, at);
    }

    pub fn new_item_row(&self) -> i64 {
        self.item_rows
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1
    }
}

/// Counts a player's attempt as failed until it turns out right; false when too many failed.
fn attempt(failed: &std::sync::Mutex<Limiter>, player_id: u32, at: std::time::Instant) -> bool {
    let mut failed = (failed.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = player_id.to_string();
    let allowed = failed.allows(&key, at);
    if allowed {
        failed.record(&key, at);
    }
    allowed
}

fn take_back(failed: &std::sync::Mutex<Limiter>, player_id: u32, at: std::time::Instant) {
    let mut failed = (failed.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
    failed.take_back(&player_id.to_string(), at);
}

pub enum Event {
    Connected {
        sid: SessionId,
        peer: String,
        outbox: Outbox,
    },
    Frame {
        sid: SessionId,
        head: Head,
        body: Vec<u8>,
    },
    Closed {
        sid: SessionId,
    },
    /// The rest of a request, after work that ran off the game task.
    Resume(Box<dyn FnOnce(&mut Game) + Send>),
    /// Time for a world round (movement relay; see world::World::round).
    Round,
    /// A request's writes did not reach the database: the player's state in memory is no
    /// longer what is saved, so their session ends and the next login loads the saved one.
    SaveFailed {
        player_id: u32,
    },
    /// The server is stopping: every online player leaves as at a logout (position and logout
    /// time saved), `done` hears it, and the game task ends.
    Stop {
        done: oneshot::Sender<()>,
    },
    /// Maintenance was turned on (SIGUSR1 from server.sh maintenance on): if it is on, every
    /// online player leaves as when the server stops.
    Maintenance,
    /// The account's password was changed (the account service): its player, if online, is
    /// sent away at once as when the account logs in elsewhere, and its old login cannot bring
    /// them back.
    PasswordChanged {
        uid: i64,
    },
}

/// Requests that may wait for the game task before the gate slows its reader.
pub const EVENT_QUEUE: usize = 65536;

pub struct Game {
    pub shared: Arc<Shared>,
    pub sessions: HashMap<SessionId, Session>,
    /// Online players' state.
    pub players: HashMap<u32, PlayerState>,
    /// Player id -> the session they are online with.
    online: HashMap<u32, SessionId>,
    pub world: World,
    events: mpsc::Sender<Event>,
    /// Mail stored while a login was loading: that player's mailbox may have been read before
    /// (mail::arrived).
    late_mail: Vec<(u32, crate::proto::pb::MailBriefData)>,
    rounds: u64,
    /// When fireworks were last looked for (game::fireworks).
    fireworks_seen: Option<i64>,
    /// The weather everyone was last told.
    weather: crate::proto::pb::WeatherType,
}

/// One request being handled: the session, its player, the world, and the request's writes.
pub struct Ctx<'a> {
    pub shared: &'a Shared,
    pub session: &'a mut Session,
    pub player: &'a mut PlayerState,
    /// The other online players (the handled one is in `player`).
    pub others: &'a HashMap<u32, PlayerState>,
    pub world: &'a mut World,
    pub uow: UnitOfWork,
    pub pkt: Option<u32>,
    /// What is being handled: the request name, or the server task (for the bag log).
    pub request: &'static str,
    /// The bag changes of this request, sent as one PackNotice after the reply.
    pub bag: inventory::Changes,
    /// The quests this request changed, sent as one QuestNotice after the bag's.
    pub quests: quests::Changes,
    /// The goals this request moved, sent as one AchieveNotice between those two.
    pub goals: achieve::Moved,
    events: &'a mpsc::Sender<Event>,
}

impl Ctx<'_> {
    /// Where the player is, for logs: scene, channel, dungeon (0: none), the last known
    /// position and facing (None before the first move in a scene).
    pub fn place(&self) -> serde_json::Value {
        serde_json::json!({
            "scene": self.player.row.scene_id,
            "channel": self.player.row.channel_id,
            "dungeon": self.session.dungeon_id,
            "pos": self.session.pos,
            "rot": self.session.rot,
        })
    }

    pub fn reply<T: MsgId>(&mut self, msg: &T) {
        self.session.reply(msg, self.pkt);
    }

    pub fn notify<T: MsgId>(&mut self, msg: &T) {
        self.session.notify(msg);
    }

    /// Answer a refusal the router can't: one after a wait, or one whose reply carries more
    /// than the status (`rsp` builds it from the status). Logged as the router logs them.
    pub fn refused<R: MsgId>(&mut self, req: &str, r: Refused, rsp: impl FnOnce(i32) -> R) {
        log!(
            self.shared.log,
            "refused",
            msg = req,
            player = self.player.id(),
            status = r.status.as_str_name(),
            why = r.why,
            at = r.place(),
            place = self.place()
        );
        self.reply(&rsp(r.status as i32));
    }

    pub fn data(&self) -> &GameData {
        &self.shared.data
    }

    pub fn log(&self, kind: &str, fields: serde_json::Value) {
        self.shared.log.event(kind, fields);
    }

    /// Run `work` off the game task, then `then` back on it (see `Game::defer`).
    pub fn defer<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Game, T) + Send + 'static,
    ) {
        defer(self.events.clone(), work, then);
    }
}

impl Game {
    pub fn new(
        shared: Arc<Shared>,
        world: World,
    ) -> (Self, mpsc::Receiver<Event>, mpsc::Sender<Event>) {
        let (tx, rx) = mpsc::channel(EVENT_QUEUE);
        let weather = weather::now(&world.settings, crate::log::unix_now());
        (
            Self {
                shared,
                sessions: HashMap::new(),
                players: HashMap::new(),
                online: HashMap::new(),
                world,
                events: tx.clone(),
                late_mail: Vec::new(),
                rounds: 0,
                fireworks_seen: None,
                weather,
            },
            rx,
            tx,
        )
    }

    pub async fn run(mut self, mut rx: mpsc::Receiver<Event>) {
        while let Some(ev) = rx.recv().await {
            let last = matches!(ev, Event::Stop { .. });
            self.on_event(ev);
            if last {
                return;
            }
        }
    }

    fn stop(&mut self) {
        let n = self.disconnect_all("server stopping");
        log!(self.shared.log, "game-stopped", sessions = n);
    }

    /// Tells one player, if they are online.
    pub fn tell<T: MsgId>(&mut self, player_id: u32, msg: &T) {
        let sid = self.online.get(&player_id);
        if let Some(s) = sid.and_then(|sid| self.sessions.get_mut(sid)) {
            s.notify(msg);
        }
    }

    /// A notice for every player online (game::notice). Returns how many got it.
    pub fn tell_online<T: MsgId>(&mut self, msg: &T) -> usize {
        let sids: Vec<SessionId> = self.online.values().copied().collect();
        for sid in &sids {
            if let Some(s) = self.sessions.get_mut(sid) {
                s.notify(msg);
            }
        }
        sids.len()
    }

    /// Every session ends, as when the server stops (SERVER_SHUTDOWN, the client's nearest reason
    /// for maintenance). Returns how many there were.
    fn disconnect_all(&mut self, why: &'static str) -> usize {
        let sids: Vec<SessionId> = self.sessions.keys().copied().collect();
        for &sid in &sids {
            if let Some(s) = self.sessions.get_mut(&sid) {
                player::tell_offline(s, pb::PlayerOfflineReason::ServerShutdown);
            }
            self.disconnect(sid, why);
        }
        sids.len()
    }

    pub fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Connected { sid, peer, outbox } => {
                log!(self.shared.log, "gate-open", peer = peer);
                self.sessions.insert(sid, Session::new(sid, peer, outbox));
            }
            Event::Frame { sid, head, body } => {
                router::on_frame(self, sid, head, body);
                self.drop_if_closing(sid);
            }
            Event::Closed { sid } => self.disconnect(sid, "closed"),
            Event::Resume(f) => f(self),
            Event::Round => self.round(),
            Event::SaveFailed { player_id } => {
                if let Some(sid) = self.session_of(player_id) {
                    self.disconnect(sid, "save failed");
                }
            }
            Event::Maintenance => {
                if self.shared.settings.maintenance().is_some() {
                    let n = self.disconnect_all("maintenance");
                    log!(self.shared.log, "maintenance-closed", sessions = n);
                }
            }
            Event::PasswordChanged { uid } => {
                let sent = self.send_away_account(uid, "password changed");
                log!(
                    self.shared.log,
                    "password-changed",
                    uid = uid,
                    sent_away = sent
                );
            }
            Event::Stop { done } => {
                self.stop();
                let _ = done.send(());
            }
        }
        self.drop_unreachable();
    }

    fn round(&mut self) {
        self.rounds += 1;
        self.world.round();
        self.world.burn_out(crate::log::unix_now());
        let w = &self.world.settings;
        let tod_rounds = (w.tod_every_s * 1000 / w.tick_ms.max(1)).max(1);
        let mail_rounds = (mail::OUTBOX_EVERY_S * 1000 / w.tick_ms.max(1)).max(1);
        let prune_rounds = (notice::PRUNE_EVERY_S * 1000 / w.tick_ms.max(1)).max(1);
        let world_prune_rounds = (world::PRUNE_EVERY_S * 1000 / w.tick_ms.max(1)).max(1);
        let second_rounds = (1000 / w.tick_ms.max(1)).max(1);
        let renew_ms = player::renew_logins_every_ms(self.shared.settings.token_ttl);
        let login_rounds = (renew_ms / w.tick_ms.max(1)).max(1);
        if self.rounds.is_multiple_of(second_rounds) {
            self.close_unlogged();
            fireworks::due(self, crate::log::unix_now());
            self.turn_weather();
        }
        if self.rounds.is_multiple_of(login_rounds) {
            player::renew_logins(self);
        }
        fishing::finish_due(self);
        life::finish_due(self);
        buffs::end_due(self);
        stamina::recover_due(self);
        game_hall::due(self);
        watch_step::due(self);
        if self.rounds.is_multiple_of(mail_rounds) {
            mail::take_outbox(self);
            notice::take_outbox(self);
        }
        // Before the first message, then as often as the operator's other work.
        if self.rounds == 1 || self.rounds.is_multiple_of(mail_rounds) {
            words::refresh(self);
            moderation::refresh(self);
        }
        if self.rounds == 1 || self.rounds.is_multiple_of(prune_rounds) {
            notice::prune(self);
        }
        if self.rounds.is_multiple_of(world_prune_rounds) {
            self.world.prune(crate::log::unix_ms());
        }
        if self.rounds.is_multiple_of(tod_rounds) {
            self.world.broadcast(&scene::tod_notice());
        }
    }

    /// Tells the players of a change of the weather, in the second it comes.
    fn turn_weather(&mut self) {
        let now = weather::now(&self.world.settings, crate::log::unix_now());
        if now != self.weather {
            self.weather = now;
            self.world.tell_weather(&weather::change_notice(now));
        }
    }

    /// Closes the connections not logged in [gate] login_within_s after they opened, including one
    /// whose token is still being checked (the check takes far less time).
    fn close_unlogged(&mut self) {
        let within = std::time::Duration::from_secs(self.shared.settings.gate.login_within_s);
        let late: Vec<SessionId> = self
            .sessions
            .values()
            .filter(|s| s.player_id.is_none() && s.opened.elapsed() >= within)
            .map(|s| s.id)
            .collect();
        for sid in late {
            self.disconnect(sid, "not logged in in time");
        }
    }

    /// Players the world could not send to (their outbox is full: not reading) are dropped.
    fn drop_unreachable(&mut self) {
        for pid in self.world.take_broken() {
            if let Some(sid) = self.session_of(pid) {
                self.disconnect(sid, "outbox full");
            }
        }
    }

    /// Run `work` off the game task, then `then` back on it with the result.
    pub fn defer<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Game, T) + Send + 'static,
    ) {
        defer(self.events.clone(), work, then);
    }

    /// Handle part of a request for a logged-in session: builds the `Ctx`, then commits its
    /// writes. Returns None if the session or its player is gone.
    pub fn with_ctx<R>(
        &mut self,
        sid: SessionId,
        pkt: Option<u32>,
        f: impl FnOnce(&mut Ctx) -> R,
    ) -> Option<R> {
        let session = self.sessions.get_mut(&sid)?;
        let pid = session.player_id?;
        let mut player = self.players.remove(&pid)?;
        let mut ctx = Ctx {
            shared: &self.shared,
            session,
            player: &mut player,
            others: &self.players,
            world: &mut self.world,
            uow: UnitOfWork::default(),
            pkt,
            request: "server",
            bag: Default::default(),
            quests: Default::default(),
            goals: Default::default(),
            events: &self.events,
        };
        let r = f(&mut ctx);
        if ctx.session.main_data_sent && wishing::new_day(&mut ctx) {
            let tasks = wishing::update_notice(&ctx);
            ctx.notify(&tasks);
        }
        if ctx.session.main_data_sent {
            side_jobs::new_day(&mut ctx);
        }
        // A login day for the sign-ins: at the day's first login, after its notices, or
        // online across 04:00.
        if ctx.session.main_data_sent && sign_in::new_day(&mut ctx) {
            // The day batch: the regular events' daily prizes again, first.
            regular_events::new_day(&mut ctx);
            let regular = regular_events::data_notice(&ctx);
            ctx.notify(&regular);
            let sign_ins = sign_in::data_notice(&ctx);
            ctx.notify(&sign_ins);
            gaps::new_day(&mut ctx);
            // The event quests' openDay moved on too.
            let events = activity_quests::data_notice(&ctx);
            ctx.notify(&events);
            // The pass's daily (and on Monday weekly) quests again (at login: done already).
            if battle_pass::refresh(&mut ctx) {
                let pass = battle_pass::info_notice(&ctx);
                ctx.notify(&pass);
            }
            quests::on(&mut ctx, quests::Event::LoginDay);
        }
        // Day 1 of a sign-in whose dates opened while the player is online.
        if ctx.session.main_data_sent && sign_in::opened_online(&mut ctx) {
            let sign_ins = sign_in::data_notice(&ctx);
            ctx.notify(&sign_ins);
        }
        // The Monthly Pass's pay of the day, after the day's other notices.
        if ctx.session.main_data_sent {
            pots::new_day(&mut ctx);
            month_card::pay_today(&mut ctx);
            daily_mails::settle(&mut ctx);
            // A level gained or a breakthrough battle cleared moves the world-level goals.
            world_level::settle(&mut ctx);
        }
        if !ctx.bag.is_empty() || !ctx.quests.is_empty() {
            quests::holding(&mut ctx);
        }
        inventory::flush(&mut ctx);
        achieve::flush(&mut ctx);
        quests::flush(&mut ctx);
        if let Err(e) = wishing::settle(&mut ctx) {
            log!(
                ctx.shared.log,
                "wishing-error",
                player = pid,
                why = format!("{e:?}")
            );
        }
        let uow = std::mem::take(&mut ctx.uow);
        self.players.insert(pid, player);
        let (log, events) = (self.shared.log.clone(), self.events.clone());
        self.shared.store.commit(uow, move |e| {
            log!(log, "store-error", player = pid, why = e.to_string());
            // On the store thread, outside the runtime: waiting for room is fine.
            let _ = events.blocking_send(Event::SaveFailed { player_id: pid });
        });
        self.drop_if_closing(sid);
        Some(r)
    }

    fn drop_if_closing(&mut self, sid: SessionId) {
        // Taken, not read: disconnecting runs one more request context (saving the player).
        if let Some(why) = self.sessions.get_mut(&sid).and_then(|s| s.closing.take()) {
            self.disconnect(sid, why);
        }
    }

    /// Close a session: its player leaves the world with their position saved, and their state
    /// is handed back (a newer login of the same player keeps it). Dropping the session drops
    /// its outbox, which closes the connection.
    pub fn take_over(&mut self, sid: SessionId) -> Option<PlayerState> {
        if self.sessions.get(&sid).and_then(|s| s.player_id).is_some() {
            self.with_ctx(sid, None, |ctx| {
                scene::save_position(ctx);
                let now = crate::log::unix_now();
                ctx.player
                    .set_counter(scene::LAST_LOGOUT, now, &mut ctx.uow);
                ctx.player
                    .set_last_online(crate::log::unix_ms(), &mut ctx.uow);
                game_hall::gone(ctx);
                temp_pack::left_the_game(ctx); // The drops left behind, mailed
                ctx.world.leave(ctx.player.id());
                ctx.world.chat.leave(ctx.player.id());
            });
        }
        let s = self.sessions.remove(&sid)?;
        log!(
            self.shared.log,
            "gate-close",
            peer = s.peer,
            player = s.player_id
        );
        let pid = s.player_id?;
        if self.online.get(&pid) == Some(&sid) {
            self.online.remove(&pid);
        }
        self.players.remove(&pid)
    }

    /// The session is now this player's (after a login).
    pub fn bind(&mut self, sid: SessionId, player_id: u32) {
        self.online.insert(player_id, sid);
    }

    pub fn disconnect(&mut self, sid: SessionId, why: &str) {
        if self.sessions.contains_key(&sid) {
            log!(self.shared.log, "gate-disconnect", why = why);
            self.take_over(sid);
        }
    }

    /// Sends the player of account `uid` away, if online, as when the account logs in
    /// elsewhere: the client is told ANOTHER_LOGIN, then the session closes as at a logout
    /// (position and logout time saved). True when one was online.
    pub fn send_away_account(&mut self, uid: i64, why: &str) -> bool {
        let Some(sid) = self
            .players
            .iter()
            .find(|(_, p)| p.row.account_uid == uid)
            .and_then(|(pid, _)| self.session_of(*pid))
        else {
            return false;
        };
        self.end(sid, pb::PlayerOfflineReason::AnotherLogin, why);
        true
    }

    /// Sends a player away, told why; false when they are not online.
    pub fn send_away(
        &mut self,
        player_id: u32,
        reason: pb::PlayerOfflineReason,
        why: &str,
    ) -> bool {
        let Some(sid) = self.session_of(player_id) else {
            return false;
        };
        self.end(sid, reason, why);
        true
    }

    fn end(&mut self, sid: SessionId, reason: pb::PlayerOfflineReason, why: &str) {
        if let Some(s) = self.sessions.get_mut(&sid) {
            player::tell_offline(s, reason);
        }
        self.disconnect(sid, why);
    }

    /// The session a player is online with.
    pub fn session_of(&self, player_id: u32) -> Option<SessionId> {
        self.online.get(&player_id).copied()
    }
}

fn defer<T: Send + 'static>(
    events: mpsc::Sender<Event>,
    work: impl Future<Output = T> + Send + 'static,
    then: impl FnOnce(&mut Game, T) + Send + 'static,
) {
    tokio::spawn(async move {
        let v = work.await;
        let _ = events
            .send(Event::Resume(Box::new(move |g| then(g, v))))
            .await;
    });
}
