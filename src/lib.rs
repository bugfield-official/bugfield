//! Bugfield: OverField game server replication.
//!
//! A request goes `net/` -> `game/` -> `store/`:
//! - `net/`: the ports: gate (the game's TCP), dispatch (HTTP), launcher accounts (HTTPS), logs
//! - `game/`: sessions, request handlers and the world
//! - `store/`: the SQLite database, written by one thread
//!
//! Beside them:
//! - `gamedata/`: reads the client's tables (data/cfg) at start
//! - `proto.rs`: the client's protocol
//! - `auth/`: launcher accounts: name, password and token rules, and the service the launcher
//!   talks to
//! - `log.rs`: the server log
//! - `server.rs`: starts everything from `config.rs`

pub mod auth;
pub mod config;
pub mod game;
pub mod gamedata;
pub mod log;
pub mod net;
pub mod proto;
pub mod server;
pub mod store;
