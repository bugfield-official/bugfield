//! The store thread: one SQLite connection, jobs run in arrival order.

use std::{path::PathBuf, sync::mpsc, thread};

use tokio::sync::{oneshot, watch};

use super::{Db, Result};

type Job = Box<dyn FnOnce(&mut Db) + Send>;
type Change = Box<dyn FnOnce(&Db) -> Result<()> + Send>;

/// The writes one request makes, applied together in one transaction.
#[derive(Default)]
pub struct UnitOfWork {
    changes: Vec<Change>,
}

impl UnitOfWork {
    pub fn push(&mut self, f: impl FnOnce(&Db) -> Result<()> + Send + 'static) {
        self.changes.push(Box::new(f));
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn apply(self, db: &mut Db) -> Result<()> {
        db.transaction(|db| self.changes.into_iter().try_for_each(|c| c(db)))
    }
}

#[derive(Clone)]
pub struct StoreHandle {
    tx: mpsc::Sender<Job>,
    /// Its sender lives in the store thread and is dropped with it.
    running: watch::Receiver<()>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("the store thread has stopped")]
    Stopped,
}

impl StoreHandle {
    /// Start the store thread on `path` (":memory:" for a private test database).
    pub fn open(path: PathBuf) -> Result<Self> {
        let db = Db::open(&path)?;
        Ok(Self::start(db))
    }

    pub fn start(mut db: Db) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let (alive, running) = watch::channel(());
        thread::Builder::new()
            .name("store".into())
            .spawn(move || {
                let _alive = alive;
                for job in rx {
                    job(&mut db);
                }
            })
            .expect("store thread");
        Self { tx, running }
    }

    /// Waits until the store thread has ended: a job panicked, and nothing is written any more.
    pub async fn ended(&self) {
        let mut running = self.running.clone();
        while running.changed().await.is_ok() {}
    }

    /// Run `f` on the store thread and wait for its answer.
    pub async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Db) -> Result<T> + Send + 'static,
    ) -> std::result::Result<T, StoreError> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(Box::new(move |db| {
                let _ = tx.send(f(db));
            }))
            .map_err(|_| StoreError::Stopped)?;
        Ok(rx.await.map_err(|_| StoreError::Stopped)??)
    }

    /// Queue a request's writes; `on_error` hears about a failed transaction.
    pub fn commit(&self, uow: UnitOfWork, on_error: impl FnOnce(rusqlite::Error) + Send + 'static) {
        if uow.is_empty() {
            return;
        }
        let _ = self.tx.send(Box::new(move |db| {
            if let Err(e) = uow.apply(db) {
                on_error(e);
            }
        }));
    }
}
