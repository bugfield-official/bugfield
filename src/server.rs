//! Starting the server: game data, the store, the world directory, the game task, every
//! service in [listen], the beta testers' dispatch of [beta_dispatch] and the account service
//! of [account].

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::auth::service::AccountService;
use crate::config::Settings;
use crate::game::abyss_ranks::Rankings;
use crate::game::banners::EventBanners;
use crate::game::gaps::Gaps;
use crate::game::world::Known;
use crate::game::{Event, Game, Shared, World, photos, redeem};
use crate::gamedata::GameData;
use crate::log;
use crate::log::{Log, unix_now};
use crate::net::http::Door;
use crate::net::limits::Reads;
use crate::net::{gate, http, https, sink};
use crate::pictures::Pictures;
use crate::proto::{Message, pb};
use crate::store::{StoreHandle, System};

pub struct Running {
    /// Service name -> the address it listens on.
    pub bound: BTreeMap<String, SocketAddr>,
    events: tokio::sync::mpsc::Sender<Event>,
    store: StoreHandle,
    /// The game task: ends with it.
    game: watch::Receiver<()>,
}

/// Runs `part` as a task; the receiver's sender is dropped when it ends, also when it panics.
pub fn watched(part: impl Future<Output = ()> + Send + 'static) -> watch::Receiver<()> {
    let (alive, running) = watch::channel(());
    tokio::spawn(async move {
        let _alive = alive;
        part.await;
    });
    running
}

impl Running {
    /// Waits until a part nobody can play without has ended by itself (it panicked) and names
    /// it. The rest of the process would go on with every port open, so it is to end too and be
    /// started again: what the game wrote until then is in the database when this returns.
    pub async fn failed(&self) -> &'static str {
        let mut game = self.game.clone();
        let game = async { while game.changed().await.is_ok() {} };
        tokio::select! {
            () = game => {
                let _ = self.store.call(|_| Ok(())).await;
                "the game"
            }
            () = self.store.ended() => "the database",
        }
    }

    /// Stop the game: every online player saved as at a logout, then every write queued so far
    /// in the database. The services end with the process.
    pub async fn stop(&self) {
        let (done, stopped) = tokio::sync::oneshot::channel();
        if self.events.send(Event::Stop { done }).await.is_ok() {
            let _ = stopped.await;
        }
        // The store runs jobs in order: this one ends after every write before it.
        let _ = self.store.call(|_| Ok(())).await;
    }

    /// The game's event queue, for a service started beside it.
    pub fn game_events(&self) -> tokio::sync::mpsc::Sender<Event> {
        self.events.clone()
    }

    /// Maintenance was turned on: the game sends everyone online away (Event::Maintenance).
    pub async fn maintenance(&self) {
        let _ = self.events.send(Event::Maintenance).await;
    }
}

pub async fn start(settings: Settings, log: Log, store: StoreHandle) -> Result<Running> {
    let data = Arc::new(GameData::load(
        &settings.data.join("cfg"),
        settings.time_zone.into(),
    )?);
    start_with(settings, data, log, store).await
}

/// Start with game data already loaded (for tests, only one copy is shared).
pub async fn start_with(
    settings: Settings,
    data: Arc<GameData>,
    log: Log,
    store: StoreHandle,
) -> Result<Running> {
    let directory = store
        .call(|db| db.directory())
        .await
        .context("reading the player directory")?;
    let mut world = World::new(
        settings.world.clone(),
        data.channel_rules(),
        directory.into_iter().map(|(player_id, label, name)| Known {
            player_id,
            label,
            name,
        }),
    );
    let abyss = store
        .call(|db| db.record_of_all(System::Abyss, 0, 0))
        .await
        .context("reading the abyss records")?;
    let abyss = (abyss.into_iter())
        .filter_map(|(player, b)| Some((player, pb::AbyssInfo::decode(b.as_slice()).ok()?)));
    world.abyss = Rankings::new(&data.abyss, unix_now(), abyss);
    let (found, open) = store
        .call(|db| Ok((db.found_gaps()?, db.open_gaps()?)))
        .await
        .context("reading the gaps")?;
    world.gaps = Gaps::new(found, open);
    let max_item = store
        .call(|db| db.max_item_id())
        .await
        .context("reading the item rows")?;
    store
        .call(|db| db.remove_unfinished_photos())
        .await
        .context("clearing unfinished photos")?;
    let pictures = Pictures::open(&settings.var, &settings.photos)?;
    let trash = Arc::new(tokio::sync::Notify::new());
    let settings = Arc::new(settings);
    let banners = Arc::new(EventBanners::new(&settings, data.clone()));
    let shared = Arc::new(Shared {
        settings: (*settings).clone(),
        data,
        log: log.clone(),
        store: store.clone(),
        item_rows: max_item.into(),
        wrong_codes: redeem::limiter().into(),
        bad_photos: photos::limiter().into(),
        pictures: pictures.clone(),
        photo_trash: trash.clone(),
    });
    tokio::spawn(photos::tidy(
        pictures.clone(),
        store.clone(),
        log.clone(),
        trash,
    ));
    let (game, rx, events) = Game::new(shared, world);
    let game = watched(game.run(rx));
    // World rounds (movement relay); a round the game is too busy for is skipped, not queued.
    let (rounds, tick) = (events.clone(), settings.world.tick_ms.max(10));
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_millis(tick));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            every.tick().await;
            if rounds.send(Event::Round).await.is_err() {
                return;
            }
        }
    });

    let web = |door| {
        Arc::new(http::Web {
            settings: settings.clone(),
            log: log.clone(),
            door,
            store: store.clone(),
            banners: banners.clone(),
            pictures: pictures.clone(),
            reads: Reads::new(settings.photos.reads_per_minute),
        })
    };
    let mut bound = BTreeMap::new();
    for (name, addr) in &settings.listen {
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("[listen] {name} {addr}"))?;
        bound.insert(name.clone(), listener.local_addr()?);
        match name.as_str() {
            "gate" => drop(tokio::spawn(gate::serve(
                listener,
                events.clone(),
                log.clone(),
                settings.gate.clone(),
            ))),
            "dispatch" => drop(tokio::spawn(http::serve(listener, web(Door::Dispatch)))),
            "pay" => drop(tokio::spawn(http::serve(listener, web(Door::Pay)))),
            "clientlog" => drop(tokio::spawn(sink::serve(
                listener,
                "clientlog",
                log.clone(),
            ))),
            other => anyhow::bail!("[listen] {other}: unknown service"),
        }
    }
    if let Some(beta) = &settings.beta_dispatch {
        let listener = TcpListener::bind(beta.listen)
            .await
            .with_context(|| format!("[beta_dispatch] listen {}", beta.listen))?;
        bound.insert(Door::BetaDispatch.name().into(), listener.local_addr()?);
        drop(tokio::spawn(http::serve(listener, web(Door::BetaDispatch))));
    }
    if let Some(account) = &settings.account {
        let acceptor = https::tls_acceptor(&account.cert, &account.key, log.clone())?;
        let listener = TcpListener::bind(account.listen)
            .await
            .with_context(|| format!("[account] listen {}", account.listen))?;
        bound.insert("account".into(), listener.local_addr()?);
        let service = Arc::new(AccountService::new(
            account.clone(),
            settings.token_ttl,
            store.clone(),
            log.clone(),
            banners.clone(),
            events.clone(),
        ));
        drop(tokio::spawn(https::serve(listener, acceptor, service)));
    }
    let shown: BTreeMap<&String, String> = bound.iter().map(|(k, v)| (k, v.to_string())).collect();
    log!(
        log,
        "ready",
        listening = shown,
        db = settings.db_path().display().to_string()
    );
    Ok(Running {
        bound,
        events,
        store,
        game,
    })
}
