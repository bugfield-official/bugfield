//! Server configuration (bugfield.prod.toml, else bugfield.toml). Paths in the file are
//! relative to it.

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct Settings {
    pub data: PathBuf,
    pub var: PathBuf,
    /// The PC client's program (the game build); its update files are in the update host's
    /// `<program>/` folder ([public] hot_oss_url).
    pub program: String,
    /// The Android client's program, when Android clients are served (files likewise).
    pub android_program: Option<String>,
    /// The content patch every platform is brought to.
    pub content: String,
    pub region_name: String,
    pub time_zone: i32,
    pub temp_pack_max: u32,
    pub token_ttl: i64,
    /// The launcher's account service; `None` without an [account] section.
    pub account: Option<AccountSettings>,
    /// The beta testers' dispatch; `None` without a [beta_dispatch] section.
    pub beta_dispatch: Option<BetaDispatch>,
    pub world: WorldSettings,
    pub gate: GateSettings,
    pub http: HttpSettings,
    pub keychain: KeychainSettings,
    pub battle: BattleSettings,
    pub fatigue: FatigueSettings,
    pub fragments: FragmentSettings,
    pub pets: PetSettings,
    pub gaps: GapSettings,
    pub photos: PhotoSettings,
    pub log: LogSettings,
    /// Service name (dispatch, gate, clientlog, pay) -> address to listen on.
    pub listen: BTreeMap<String, SocketAddr>,
    /// What the dispatch tells the client (gate, clientlog, pay_url, notice, ...).
    pub public: BTreeMap<String, String>,
}

/// The launcher's account service ([account]): HTTPS only, with the given
/// certificate and key (PEM). Players reach it on the game server's own host.
#[derive(Debug, Clone)]
pub struct AccountSettings {
    pub listen: SocketAddr,
    /// The port players connect to, when it differs from the one listened on (a forwarded
    /// port); the dispatch tells the launcher this one.
    pub public_port: u16,
    pub cert: PathBuf,
    pub key: PathBuf,
    /// Seconds a launcher stays logged in without being used.
    pub device_ttl: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAccount {
    listen: String,
    public_port: Option<u16>,
    cert: PathBuf,
    key: PathBuf,
    #[serde(default = "default_device_days")]
    device_days: i64,
}

fn default_device_days() -> i64 {
    30
}

/// A second dispatch for beta testers ([beta_dispatch]), served by the same server: the same
/// gate, accounts and players. Its clients are told its content in place of [versions] content:
/// PC `content`, Android `android_content`; a platform without one, the usual version.
#[derive(Debug, Clone)]
pub struct BetaDispatch {
    pub listen: SocketAddr,
    pub content: Option<String>,
    pub android_content: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBetaDispatch {
    listen: String,
    content: Option<String>,
    android_content: Option<String>,
}

/// How players share a scene ([world]).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WorldSettings {
    /// The most other players one client is shown at once (the nearest ones). The default, 150, is
    /// above every channel cap, so everyone in a channel is shown. How many a channel takes is the
    /// game's own rule (GlobalConfig, see gamedata::ChannelRules).
    pub view: usize,
    /// A shown player stays shown while among the nearest `view + view_slack`.
    pub view_slack: usize,
    /// Movement is relayed in rounds this many milliseconds apart.
    pub tick_ms: u64,
    /// Who sees whom is worked out again every this many rounds.
    pub view_every: u32,
    /// Seconds between time-of-day pushes.
    pub tod_every_s: u64,
    /// Let players onto the Rota Grand Stage (scene 1000) at any hour (the game opens it 19-24
    /// server time).
    pub stage_always_open: bool,
    /// Rain without a break, to see it at any time.
    pub always_rain: bool,
    /// Rain in the plazas only (game::weather).
    pub rain_in_plaza_only: bool,
    /// The evening's fireworks over the plazas, with their reminders (game::fireworks).
    pub fireworks: bool,
    /// Their clock runs this many seconds ahead, to see them at another time of the day.
    pub fireworks_ahead_s: i64,
    /// A show of our own for a while, and parties of its own ([world.fireworks_show]).
    pub fireworks_show: Option<FireworksShow>,
    /// Real milliseconds per second of a fishing cast's wait (costTime): 1000; tests use 0.
    pub fishing_ms_per_s: u64,
}

impl Default for WorldSettings {
    fn default() -> Self {
        Self {
            view: 150,
            view_slack: 8,
            tick_ms: 250,
            view_every: 4,
            tod_every_s: 61,
            stage_always_open: false,
            always_rain: false,
            rain_in_plaza_only: false,
            fireworks: true,
            fireworks_ahead_s: 0,
            fireworks_show: None,
            fishing_ms_per_s: 1000,
        }
    }
}

/// A show of our own over the plazas ([world.fireworks_show]): the parties that start from `from`
/// and before `until` show FireworksParty row `party` instead of the game's, and one more party
/// begins at each of the `extra` times. Times are unix seconds.
///
/// ```toml
/// [world.fireworks_show]
/// party = 10007
/// from = 1798732800   # 2026-12-31 16:00 UTC
/// until = 1798992000  # 2027-01-03 16:00 UTC
/// extra = [1798732800]
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FireworksShow {
    pub party: u32,
    pub from: i64,
    pub until: i64,
    #[serde(default)]
    pub extra: Vec<i64>,
}

/// What the game gate allows one connection and all of them ([gate]). The limits must let a
/// login's busiest second, a ping every 5 s and 4 movement records a second through.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GateSettings {
    /// Connections open at once.
    pub connections: usize,
    /// Connections open at once from one address (this computer's own are not counted).
    pub per_address: usize,
    /// A connection not logged in this many seconds after it opened is closed.
    pub login_within_s: u64,
    /// A connection that sends nothing for this many seconds is closed.
    pub idle_s: u64,
    /// Frames a connection may send at once ...
    pub burst: u32,
    /// ... and then this many a second; more closes it (this computer's own connections have
    /// no such limit).
    pub per_second: u32,
}

impl Default for GateSettings {
    fn default() -> Self {
        Self {
            connections: 4096,
            per_address: 32,
            login_within_s: 15,
            idle_s: 60,
            burst: 240,
            per_second: 60,
        }
    }
}

/// How long the HTTP services (dispatch, pay) wait on a connection ([http]).
/// A connection stays open for as many requests as it sends; only waiting is limited.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HttpSettings {
    /// Seconds to receive one whole request (headers and body), counted from the end of the
    /// last answer; a connection quiet or slower than this is closed.
    pub request_s: u64,
    /// Seconds an answer (a patch file too) may make no progress before the connection is
    /// closed; one that keeps moving is never cut off, however long it takes.
    pub stall_s: u64,
}

impl Default for HttpSettings {
    fn default() -> Self {
        Self {
            request_s: 30,
            stall_s: 30,
        }
    }
}

/// The server's log, `<var>/log/server.log` ([log]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogSettings {
    /// Log the lines every request brings, for development: "gate-in" a game request, "http" a
    /// dispatch one, "tcp-data" what the client log and pay ports are sent.
    pub requests: bool,
    /// Megabytes a file reaches before the next one starts.
    pub max_mb: u64,
    /// Finished files kept (server.log.1 the newest); older ones are deleted.
    pub keep: u32,
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            requests: false,
            max_mb: 200,
            keep: 7,
        }
    }
}

/// What one keychain (supply box) claim gives ([keychain]; no client table holds it).
/// When it is ready again is the game's own rule (GlobalConfig SupplyBox_Random_Time).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct KeychainSettings {
    pub rewards: Vec<KeychainReward>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct KeychainReward {
    pub item: u32,
    pub min: i64,
    pub max: i64,
    /// The share of claims that give this item (0..=1).
    #[serde(default = "always")]
    pub chance: f64,
}

fn always() -> f64 {
    1.0
}

impl Default for KeychainSettings {
    fn default() -> Self {
        let r = |item, min, max, chance| KeychainReward {
            item,
            min,
            max,
            chance,
        };
        Self {
            rewards: vec![
                r(101, 67, 813, 0.75),
                r(109, 190, 667, 0.75),
                r(102, 1, 1, 0.5),
            ],
        }
    }
}

/// What field fights give ([battle]; no client table holds it).
///
/// A won fight gives each team character the same EXP (TeamCharExpUpdateNotice) whatever the
/// map, the fight, the team or the world level, by the player's level; a monster kill gives
/// none, nor any account EXP. A monster killed in a field drops items `kill_drop_percent`
/// times in 100 at the full kill drop rate (game::kill_drops); a field encounter carries a
/// chest `encounter_chest_percent` times in 100 each time it appears (game::encounters).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BattleSettings {
    /// (player level, EXP for each team character), by level: a level between two is
    /// interpolated linearly, one outside takes the nearest.
    pub team_exp: Vec<(u32, u32)>,
    pub kill_drop_percent: u32,
    pub encounter_chest_percent: u32,
}

impl Default for BattleSettings {
    fn default() -> Self {
        Self {
            team_exp: vec![(8, 225), (50, 1012)],
            kill_drop_percent: 35,
            encounter_chest_percent: 10,
        }
    }
}

impl BattleSettings {
    /// The points in level order, one per level (as the file may list them otherwise).
    fn by_level(mut self) -> Self {
        self.team_exp.sort_unstable();
        self.team_exp.dedup_by_key(|p| p.0);
        self
    }

    /// The EXP each team character gets for a won fight at this player level.
    pub fn team_exp(&self, level: u32) -> u32 {
        let points = &self.team_exp;
        let (Some(&(low, at_low)), Some(&(_, at_high))) = (points.first(), points.last()) else {
            return 0;
        };
        if level <= low {
            return at_low;
        }
        for pair in points.windows(2) {
            let ((l0, e0), (l1, e1)) = (pair[0], pair[1]);
            if level <= l1 {
                let t = f64::from(level - l0) / f64::from(l1 - l0);
                return (f64::from(e0) + t * (f64::from(e1) - f64::from(e0))).round() as u32;
            }
        }
        at_high
    }
}

/// Exploration fatigue ([fatigue]; game::fatigue): the points a game day starts with (no
/// client table holds them). Each day raises the Treasure Chest Spawn Points to
/// `daily_chest_points` and the Combat Drop Points to `daily_kill_points`; points above that
/// are kept.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FatigueSettings {
    pub daily_chest_points: i64,
    pub daily_kill_points: i64,
}

impl Default for FatigueSettings {
    fn default() -> Self {
        Self {
            daily_chest_points: 140,
            daily_kill_points: 235,
        }
    }
}

/// Wish Fragments for play ([fragments]; game::play_rewards): how often each kind of play pays,
/// times in 100. No client table holds them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FragmentSettings {
    /// A count of 30 Stamina spent.
    pub stamina_percent: u32,
    /// A monster beaten.
    pub kill_percent: u32,
    /// A side quest claimed.
    pub side_quest_percent: u32,
    /// A gather.
    pub gathering_percent: u32,
    /// A fish caught.
    pub fishing_percent: u32,
    /// A thing cooked, sewn or crafted.
    pub crafting_percent: u32,
    /// A recruitment pull.
    pub recruit_percent: u32,
    /// A chest opened.
    pub chest_percent: u32,
    /// Every 5 likes from others, while online.
    pub likes_percent: u32,
    /// A piece of furniture placed.
    pub furniture_percent: u32,
}

impl FragmentSettings {
    /// No play pays.
    pub const NONE: Self = Self {
        stamina_percent: 0,
        kill_percent: 0,
        side_quest_percent: 0,
        gathering_percent: 0,
        fishing_percent: 0,
        crafting_percent: 0,
        recruit_percent: 0,
        chest_percent: 0,
        likes_percent: 0,
        furniture_percent: 0,
    };
}

impl Default for FragmentSettings {
    fn default() -> Self {
        Self {
            stamina_percent: 75,
            kill_percent: 20,
            side_quest_percent: 100,
            gathering_percent: 12,
            fishing_percent: 22,
            crafting_percent: 50,
            recruit_percent: 30,
            chest_percent: 17,
            likes_percent: 80,
            furniture_percent: 10,
        }
    }
}

/// Gaps ([gaps]; game::investigations, game::gaps; no client table holds them).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GapSettings {
    /// How often a collected investigation uncovers a gap, in percent.
    pub found_percent: f64,
    /// Starstones for everything found in an area: an easy, a middle and a hard one.
    pub perfect: [i64; 3],
    /// How often a gap also gives a season's key, and a Recruit Ticket, in percent.
    pub key_percent: f64,
    pub ticket_percent: f64,
}

impl Default for GapSettings {
    fn default() -> Self {
        Self {
            found_percent: 33.3,
            perfect: [50, 100, 150],
            key_percent: 20.0,
            ticket_percent: 10.0,
        }
    }
}

impl GapSettings {
    fn checked(self) -> Result<Self> {
        for (name, percent) in [
            ("found_percent", self.found_percent),
            ("key_percent", self.key_percent),
            ("ticket_percent", self.ticket_percent),
        ] {
            anyhow::ensure!(
                (0.0..=100.0).contains(&percent),
                "[gaps] {name} must be from 0 to 100"
            );
        }
        anyhow::ensure!(
            self.perfect.iter().all(|&n| n > 0),
            "[gaps] perfect must be three counts above 0"
        );
        Ok(self)
    }
}

/// Catching pets ([pets]; game::pets; no client table holds them). A tower's two numbers are its
/// chance in percent at the monster's full health and with none left; between them it rises
/// evenly. The Quantum tower always catches.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PetSettings {
    pub basic: (f64, f64),
    /// A seasonal tower in its season, and in another.
    pub in_season: (f64, f64),
    pub off_season: (f64, f64),
    pub standard: (f64, f64),
    /// How often each grade comes, against the others: Flawless first, Incomplete last.
    pub grades: [u32; 6],
}

impl Default for PetSettings {
    fn default() -> Self {
        Self {
            basic: (10.0, 40.0),
            in_season: (30.0, 80.0),
            off_season: (10.0, 40.0),
            standard: (25.0, 70.0),
            grades: [1, 5, 12, 22, 35, 25],
        }
    }
}

impl PetSettings {
    fn checked(self) -> Result<Self> {
        for (name, (full, none)) in [
            ("basic", self.basic),
            ("in_season", self.in_season),
            ("off_season", self.off_season),
            ("standard", self.standard),
        ] {
            let percent = 0.0..=100.0;
            anyhow::ensure!(
                percent.contains(&full) && percent.contains(&none),
                "[pets] {name} must be two numbers from 0 to 100"
            );
        }
        let all: u64 = self.grades.iter().map(|&n| u64::from(n)).sum();
        anyhow::ensure!(
            (1..=u64::from(u32::MAX)).contains(&all),
            "[pets] grades must not all be 0"
        );
        Ok(self)
    }
}

/// The Photo Wall ([photos]; game::photos).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PhotoSettings {
    /// The most megabytes all photos take together; then nothing more is uploaded until some
    /// are deleted.
    pub max_mb: u64,
    /// The most pictures an address gets from this server a minute.
    pub reads_per_minute: usize,
    /// Where the pictures are kept; None: in <var>/photos, and this server gives them out.
    pub bucket: Option<BucketSettings>,
}

impl Default for PhotoSettings {
    fn default() -> Self {
        Self {
            max_mb: 2000,
            reads_per_minute: 600,
            bucket: None,
        }
    }
}

/// A bucket of an S3 service ([photos.bucket]; pictures::Bucket).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BucketSettings {
    /// https://<account>.r2.cloudflarestorage.com
    pub endpoint: String,
    pub name: String,
    /// The file with the bucket's key: its id and its secret, a line each.
    pub key: PathBuf,
}

#[derive(Deserialize)]
struct Raw {
    paths: RawPaths,
    versions: RawVersions,
    #[serde(default)]
    game: RawGame,
    #[serde(default)]
    auth: RawAuth,
    account: Option<RawAccount>,
    beta_dispatch: Option<RawBetaDispatch>,
    #[serde(default)]
    world: WorldSettings,
    #[serde(default)]
    gate: GateSettings,
    #[serde(default)]
    http: HttpSettings,
    #[serde(default)]
    keychain: KeychainSettings,
    #[serde(default)]
    battle: BattleSettings,
    #[serde(default)]
    fatigue: FatigueSettings,
    #[serde(default)]
    fragments: FragmentSettings,
    #[serde(default)]
    pets: PetSettings,
    #[serde(default)]
    gaps: GapSettings,
    #[serde(default)]
    photos: PhotoSettings,
    #[serde(default)]
    log: LogSettings,
    #[serde(default)]
    listen: BTreeMap<String, String>,
    #[serde(default)]
    public: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RawPaths {
    data: PathBuf,
    var: PathBuf,
}

#[derive(Deserialize)]
struct RawVersions {
    program: String,
    #[serde(default)]
    android_program: Option<String>,
    content: String,
}

#[derive(Deserialize)]
#[serde(default)]
struct RawGame {
    region_name: String,
    time_zone: i32,
    temp_pack_max: u32,
}

impl Default for RawGame {
    fn default() -> Self {
        Self {
            region_name: "jp_global_prod".into(),
            time_zone: 28800,
            temp_pack_max: 30,
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct RawAuth {
    token_ttl: i64,
}

impl Default for RawAuth {
    fn default() -> Self {
        Self {
            token_ttl: 12 * 3600,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let raw: Raw =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new("."));
        let mut listen = BTreeMap::new();
        for (name, addr) in raw.listen {
            let a = addr
                .parse()
                .with_context(|| format!("[listen] {name} = {addr:?}"))?;
            listen.insert(name, a);
        }
        let account = match raw.account {
            None => None,
            Some(a) => {
                let addr: SocketAddr = a
                    .listen
                    .parse()
                    .with_context(|| format!("[account] listen = {:?}", a.listen))?;
                anyhow::ensure!(a.device_days > 0, "[account] device_days must be above 0");
                Some(AccountSettings {
                    listen: addr,
                    public_port: a.public_port.unwrap_or(addr.port()),
                    cert: base.join(a.cert),
                    key: base.join(a.key),
                    device_ttl: a.device_days * 86_400,
                })
            }
        };
        let beta_dispatch = match raw.beta_dispatch {
            None => None,
            Some(b) => {
                let listen = b
                    .listen
                    .parse()
                    .with_context(|| format!("[beta_dispatch] listen = {:?}", b.listen))?;
                anyhow::ensure!(
                    b.content.is_some() || b.android_content.is_some(),
                    "[beta_dispatch] names no content: set content, android_content or both"
                );
                for (key, value) in [
                    ("content", &b.content),
                    ("android_content", &b.android_content),
                ] {
                    anyhow::ensure!(
                        value.as_ref().is_none_or(|v| !v.trim().is_empty()),
                        "[beta_dispatch] {key} is empty"
                    );
                }
                anyhow::ensure!(
                    b.android_content.is_none() || raw.versions.android_program.is_some(),
                    "[beta_dispatch] android_content needs [versions] android_program"
                );
                Some(BetaDispatch {
                    listen,
                    content: b.content,
                    android_content: b.android_content,
                })
            }
        };
        anyhow::ensure!(
            raw.log.max_mb > 0 && raw.log.keep > 0,
            "[log] max_mb and keep must be above 0"
        );
        Ok(Self {
            data: base.join(raw.paths.data),
            var: base.join(raw.paths.var),
            program: raw.versions.program,
            android_program: raw.versions.android_program,
            content: raw.versions.content,
            region_name: raw.game.region_name,
            time_zone: raw.game.time_zone,
            temp_pack_max: raw.game.temp_pack_max,
            token_ttl: raw.auth.token_ttl,
            account,
            beta_dispatch,
            world: raw.world,
            gate: raw.gate,
            http: raw.http,
            keychain: raw.keychain,
            battle: raw.battle.by_level(),
            fatigue: raw.fatigue,
            fragments: raw.fragments,
            pets: raw.pets.checked()?,
            gaps: raw.gaps.checked()?,
            photos: PhotoSettings {
                bucket: raw.photos.bucket.map(|b| BucketSettings {
                    key: base.join(b.key),
                    ..b
                }),
                ..raw.photos
            },
            log: raw.log,
            listen,
            public: raw.public,
        })
    }

    /// The version the dispatch reports to a client of this `os` (the form's own field):
    /// its platform's program and the shared content patch. Android (os 1) has its own
    /// program when `android_program` is set; every other client gets `program`.
    pub fn version_for(&self, os: &str) -> String {
        format!("{}_{}", self.program_for(os), self.content)
    }

    /// The version the beta dispatch reports: the client's program (as `version_for`) with the
    /// beta content of its platform, Android's for a client given the Android program and PC's
    /// for every other; the usual content where its platform has none, or without a
    /// [beta_dispatch].
    pub fn beta_version_for(&self, os: &str) -> String {
        let beta = self.beta_dispatch.as_ref().and_then(|b| {
            if self.android_program_for(os).is_some() {
                b.android_content.as_ref()
            } else {
                b.content.as_ref()
            }
        });
        format!("{}_{}", self.program_for(os), beta.unwrap_or(&self.content))
    }

    fn program_for(&self, os: &str) -> &str {
        self.android_program_for(os).unwrap_or(&self.program)
    }

    /// The Android program, for an Android client (os 1) when one is set.
    fn android_program_for(&self, os: &str) -> Option<&str> {
        self.android_program.as_deref().filter(|_| os == "1")
    }

    pub fn db_path(&self) -> PathBuf {
        self.var.join("bugfield.db")
    }

    /// The word filter's list (game::words).
    pub fn words_path(&self) -> PathBuf {
        self.var.join("words.txt")
    }

    /// Maintenance: while `<var>/maintenance.txt` exists the server takes no new logins, and its
    /// text is what the client is told (create or delete the file to turn it on or off). Read
    /// at each login, so it turns on and off without a restart.
    pub fn maintenance(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.var.join("maintenance.txt")).ok()?;
        Some(match text.trim() {
            "" => "The server is under maintenance.".into(),
            t => t.into(),
        })
    }

    pub fn log_path(&self) -> PathBuf {
        self.var.join("log").join("server.log")
    }
}
