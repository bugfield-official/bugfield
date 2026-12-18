//! bugfield-server: run the Bugfield game server.
//!
//!   bugfield-server [--config PATH] [--ready-file PATH] [--migrate]
//!   bugfield-server [--config PATH] --set-password NAME   (password on stdin)
//!   bugfield-server --routes
//!   bugfield-server --generic
//!
//! By default it opens (and migrates) var/bugfield.db, then serves the dispatch, the gate, the
//! client log and the pay port on the addresses in [listen], and the account service of
//! [account].
//!
//! - `--config`: the settings (default: in the folder it is started in, bugfield.prod.toml if it
//!   is there, else bugfield.toml)
//! - `--ready-file`: written once every port listens
//! - `--migrate`: only brings the database to this build's schema, then exits (operator tools
//!   refuse a database whose schema they do not know)
//! - `--set-password`: gives the account the password from stdin's first line (not an argument,
//!   which anyone could read in the process list), logs its launchers out, then exits
//! - `--routes`: prints every request type the server answers itself, one per line (the rest
//!   are answered MODULE_CLOSE), then each generic request it answers
//!   (`GenericGameAReq/DungeonMulti`)
//! - `--generic`: prints every generic request the client sends, answered or not (game::generic)

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use bugfield::{config::Settings, log, log::Log, server, store::StoreHandle};

/// Jemalloc, with its background thread on: memory freed when players leave goes back to the
/// system after a short delay (glibc keeps every peak until a restart: a launch-day crowd's
/// memory would stay held for the quiet days after).
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Once a minute, jemalloc's own numbers in the log ("memory"):
/// - allocated: what the server's data uses
/// - resident: what the system sees it hold
/// - retained: given back, its address space kept
///
/// `allocated` falling back as players leave shows that nothing leaks.
async fn report_memory(log: Log) {
    use tikv_jemalloc_ctl::{epoch, stats};
    let mb = |b: usize| (b / (1 << 20)) as u64;
    let mut every = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        every.tick().await;
        if epoch::advance().is_err() {
            continue;
        }
        let (Ok(allocated), Ok(resident), Ok(retained)) = (
            stats::allocated::read(),
            stats::resident::read(),
            stats::retained::read(),
        ) else {
            continue;
        };
        log!(
            log,
            "memory",
            allocated_mb = mb(allocated),
            resident_mb = mb(resident),
            retained_mb = mb(retained)
        );
    }
}

/// The settings to use when none are named: your own bugfield.prod.toml, else the shipped
/// bugfield.toml. One that is there but does not open is still chosen, so loading it fails
/// instead of the server starting with the shipped settings.
fn usual_settings() -> PathBuf {
    let own = PathBuf::from("bugfield.prod.toml");
    if own.symlink_metadata().is_ok() {
        own
    } else {
        "bugfield.toml".into()
    }
}

fn main() -> Result<()> {
    let mut config = None;
    let mut ready_file = None;
    let mut migrate_only = false;
    let mut set_password = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => {
                config = Some(PathBuf::from(args.next().context("--config needs a path")?))
            }
            "--ready-file" => {
                ready_file = Some(PathBuf::from(
                    args.next().context("--ready-file needs a path")?,
                ))
            }
            "--migrate" => migrate_only = true,
            "--set-password" => {
                set_password = Some(args.next().context("--set-password needs a name")?)
            }
            "--routes" => {
                for r in bugfield::game::router::handled() {
                    println!("{r}");
                }
                for k in bugfield::game::generic::ANSWERED {
                    println!("{}", bugfield::game::generic::route(*k));
                }
                return Ok(());
            }
            "--generic" => {
                for k in bugfield::game::generic::CLIENT_SENDS {
                    println!("{}", bugfield::game::generic::route(*k));
                }
                return Ok(());
            }
            "-h" | "--help" => {
                println!(
                    "bugfield-server [--config PATH] [--ready-file PATH] [--migrate] \
                     | --set-password NAME | --routes | --generic"
                );
                return Ok(());
            }
            other => bail!("unknown argument {other}"),
        }
    }
    let config = config.unwrap_or_else(usual_settings);
    let settings = Settings::load(&config)?;
    std::fs::create_dir_all(&settings.var)?;
    if let Some(name) = set_password {
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .context("reading the password from stdin")?;
        let password = line.trim_end_matches(['\r', '\n']);
        let mut db = bugfield::store::Db::open(&settings.db_path())?;
        let name = bugfield::auth::rules::set_password(&mut db, &name, password)?;
        println!("password set for {name}; every launcher logged in to it is logged out");
        return Ok(());
    }
    if migrate_only {
        let db = bugfield::store::Db::open(&settings.db_path())?;
        println!("schema version {}", db.schema_version()?);
        return Ok(());
    }
    let log = Log::open_with(&settings.log_path(), &settings.log)?;
    log!(log, "settings", file = config.display().to_string());
    let store = StoreHandle::open(settings.db_path())?;
    let served: Result<()> = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on({
            let log = log.clone();
            async move {
                let running = server::start(settings, log.clone(), store).await?;
                tokio::spawn(report_memory(log.clone()));
                if let Some(p) = ready_file {
                    std::fs::write(p, bugfield::log::unix_now().to_string())?;
                }
                let signal = tokio::select! {
                    signal = until_stopped(&running, &log) => signal?,
                    part = running.failed() => {
                        log!(log, "server-failed", part = part);
                        bail!("{part} failed (its panic is above): ending, to be started again");
                    }
                };
                log!(log, "server-stopping", signal = signal);
                running.stop().await;
                log!(log, "server-stopped");
                Ok(())
            }
        });
    log.flush();
    served
}

/// Waits for Ctrl-C (SIGINT) or SIGTERM (`kill`, server.sh stop/restart) and returns which one
/// came. A SIGUSR1 meanwhile (server.sh maintenance on) sends everyone online away.
async fn until_stopped(running: &server::Running, log: &Log) -> Result<&'static str> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut usr1 = signal(SignalKind::user_defined1())?;
    loop {
        tokio::select! {
            r = tokio::signal::ctrl_c() => return r.map(|_| "SIGINT").map_err(Into::into),
            _ = term.recv() => return Ok("SIGTERM"),
            _ = usr1.recv() => {
                log!(log, "maintenance-signal");
                running.maintenance().await;
            }
        }
    }
}
