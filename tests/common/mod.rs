//! Shared test fixtures: game data from this checkout, a test player, a server on loopback,
//! and a gate client.

pub mod bucket;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bugfield::auth::rules::new_token;
use bugfield::config::Settings;
use bugfield::game::periods::Period;
use bugfield::game::watch_step::ACTIVITY;
use bugfield::gamedata::GameData;
use bugfield::gamedata::dungeons::Dungeon;
use bugfield::log::{Log, unix_now};
use bugfield::proto::{Head, Message, MsgId, Status, frame, name_of, parse_frame, pb};
use bugfield::server::Running;
use bugfield::store::{Db, OutboxMail, PlayerRow, SceneRow, StoreHandle, System};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const CHAR: u32 = 101001;
pub const SECOND: u32 = 202002;
pub const OUTFIT: u32 = 4011013;
pub const OTHER_OUTFIT: u32 = 4011012;
pub const GATHER_TOOL_INSTANCE: u32 = 12;
pub const BATTLE_WEAPON_INSTANCE: u32 = 13;

pub fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("data")
}

/// The game data, loaded once and shared by every test server.
pub fn shared_data() -> std::sync::Arc<GameData> {
    static DATA: OnceLock<std::sync::Arc<GameData>> = OnceLock::new();
    DATA.get_or_init(|| {
        std::sync::Arc::new(
            GameData::load(&data_dir().join("cfg"), 28800)
                .expect("data/cfg: the game data (see README)"),
        )
    })
    .clone()
}

/// The game data with Watch Step's event running whatever the date, all its days open; or over
/// since yesterday.
pub fn watch_step_data(runs: bool) -> std::sync::Arc<GameData> {
    const DAY: i64 = 86_400;
    let mut data = GameData::load(&data_dir().join("cfg"), 28800).unwrap();
    let mut events = data.activity_quests.list.iter_mut();
    let event = events.find(|e| e.activity == ACTIVITY).unwrap();
    let now = unix_now();
    event.opens = Some(now - 20 * DAY);
    event.closes = Some(if runs { now + DAY } else { now - DAY });
    std::sync::Arc::new(data)
}

/// The test servers' log: dropped, unless BUGFIELD_TEST_LOG names a file to append it to (to
/// see which refusals the tests reach: each `refused` line has the source line `at`).
pub fn test_log() -> Log {
    static LOG: OnceLock<Log> = OnceLock::new();
    LOG.get_or_init(|| match std::env::var_os("BUGFIELD_TEST_LOG") {
        Some(p) => Log::open(Some(p.into())).expect("BUGFIELD_TEST_LOG"),
        None => Log::null(),
    })
    .clone()
}

pub fn game_data() -> &'static GameData {
    static DATA: OnceLock<std::sync::Arc<GameData>> = OnceLock::new();
    DATA.get_or_init(shared_data)
}

/// A dungeon like this that anyone may enter at any time: no resource or abyss stage, which open
/// one after another, no event's, none a quest leads to and none that costs a key.
pub fn open_dungeon(like: impl Fn(&Dungeon) -> bool) -> &'static Dungeon {
    let data = game_data();
    let staged = |d: &Dungeon| {
        let mut seasons = data.abyss.seasons.values();
        d.is_resource()
            || d.is_key_field()
            || d.event.is_some()
            || data.gates.dungeons.contains_key(&d.id)
            || seasons.any(|s| s.stage(d.id).is_some())
    };
    (data.dungeons.values())
        .find(|d| !staged(d) && like(d))
        .expect("a dungeon like this")
}

pub fn settings() -> Settings {
    let any = "127.0.0.1:0".parse().unwrap();
    Settings {
        data: data_dir(),
        // Never the server's own var folder: its maintenance.txt would close every test server.
        var: std::env::temp_dir().join("bugfield-tests-var"),
        program: "p".into(),
        android_program: None,
        content: "c".into(),
        region_name: "test".into(),
        time_zone: 28800,
        temp_pack_max: 53,
        token_ttl: 3600,
        account: None,
        beta_dispatch: None,
        gate: Default::default(),
        http: Default::default(),
        // The stage scene is open at any hour (`stage_always_open` under `world` below), so tests
        // do not depend on the clock.
        keychain: Default::default(),
        // Chance left out: kills drop nothing and every encounter carries a chest, unless a test
        // sets the chances itself (kill_drops, encounters).
        battle: bugfield::config::BattleSettings {
            kill_drop_percent: 0,
            encounter_chest_percent: 100,
            ..Default::default()
        },
        fatigue: Default::default(),
        // No Wish Fragments for play, unless a test sets the chances itself (play_rewards).
        log: Default::default(),
        photos: Default::default(),
        pets: Default::default(),
        gaps: Default::default(),
        fragments: bugfield::config::FragmentSettings::NONE,
        world: bugfield::config::WorldSettings {
            stage_always_open: true,
            // No notices that depend on the time of the day (fireworks turns them on; the weather
            // stays as it is).
            fireworks: false,
            always_rain: true,
            // Fishing results at once (the next round), not 6-24 s later.
            fishing_ms_per_s: 0,
            ..Default::default()
        },
        listen: BTreeMap::from([("gate".into(), any), ("dispatch".into(), any)]),
        public: BTreeMap::from([
            ("gate".into(), "127.0.0.1:1".into()),
            ("clientlog".into(), "127.0.0.1:2".into()),
            (
                "hot_oss_url".into(),
                "https://updates.example/Resources".into(),
            ),
        ]),
    }
}

/// An account and its player, team [CHAR], in their plaza.
pub fn insert_player(db: &Db) -> PlayerRow {
    insert_named_player(db, "tester")
}

pub fn insert_named_player(db: &Db, name: &str) -> PlayerRow {
    let uid = db.create_account(name).unwrap();
    let (player_id, label) = db.new_player_ids().unwrap();
    let p = PlayerRow {
        player_id,
        account_uid: uid,
        label,
        name: name.into(),
        level: 10,
        exp: 0,
        head: 0,
        sign: String::new(),
        created: 1_700_000_000,
        last_login: None,
        team: [CHAR, 0, 0],
        scene_id: 9999,
        channel_id: player_id,
        temp_pack_max: Some(53),
        supply_box_next: 0,
        profile: vec![],
    };
    db.insert_player(&p).unwrap();
    // No birthday mails for whoever's day the tests happen to run on.
    db.put_counter(player_id, "daily_mails_day", calendar_day())
        .unwrap();
    p
}

pub fn item(db: &Db, pid: u32, info: pb::ItemInfo, instance: u32) {
    db.add_item(
        pid,
        info.item_id,
        info.item_tag,
        &info.encode_to_vec(),
        instance,
        1,
    )
    .unwrap();
}

/// The quest of the fields the game lacks (4 and 6) and of the stage: no player gets it.
pub const NO_ONES_QUEST: u32 = 9001;

/// A playable player: CHAR wearing OUTFIT, SECOND, five armor pieces, a gathering tool and a
/// battle weapon, a stored plaza, recruitment unlocked, past the story that opens channel
/// switching.
pub fn stock_player(db: &Db, name: &str) -> PlayerRow {
    use pb::item_info::Item as Kind;
    let p = insert_named_player(db, name);
    let pid = p.player_id;
    let mut ch = pb::Character {
        character_id: CHAR,
        level: 10,
        max_level: 20,
        ..Default::default()
    };
    ch.outfit_presets.push(pb::OutfitPreset {
        preset_index: 0,
        clothes: OUTFIT,
        ..Default::default()
    });
    db.put_character(pid, CHAR, &ch.encode_to_vec()).unwrap();
    let second = pb::Character {
        character_id: SECOND,
        level: 5,
        ..Default::default()
    };
    db.put_character(pid, SECOND, &second.encode_to_vec())
        .unwrap();
    give_outfit(db, pid, OUTFIT);
    let opened = game_data().gates.fields.values().map(|g| g.quest);
    for quest in opened.filter(|&q| q != NO_ONES_QUEST) {
        quest_at(db, pid, quest, pb::QuestStatus::Finish);
    }
    let tag = |t: pb::EBagItemTag| t as i32;
    let mut armor_ids: Vec<u32> = game_data()
        .armor_system
        .iter()
        .filter(|(_, s)| (1..=4).contains(*s))
        .map(|(id, _)| *id)
        .collect();
    armor_ids.sort();
    for (i, id) in armor_ids.iter().take(5).enumerate() {
        let a = pb::ArmorInstance {
            armor_id: *id,
            instance_id: 100 + i as u32,
            wearer_id: if i == 0 { CHAR } else { 0 }, // The first piece is worn
            ..Default::default()
        };
        item(
            db,
            pid,
            pb::ItemInfo {
                item_id: *id,
                item_tag: tag(pb::EBagItemTag::Armor),
                item: Some(Kind::Armor(a)),
                ..Default::default()
            },
            100 + i as u32,
        );
    }
    let pick = |system: u32| {
        let mut ids: Vec<u32> = game_data()
            .weapon_system
            .iter()
            .filter(|(_, s)| **s == system)
            .map(|(id, _)| *id)
            .collect();
        ids.sort();
        ids[0]
    };
    for (wid, inst) in [
        (pick(6), GATHER_TOOL_INSTANCE),
        (pick(1), BATTLE_WEAPON_INSTANCE),
    ] {
        let w = pb::WeaponInstance {
            weapon_id: wid,
            instance_id: inst,
            wearer_id: if inst == BATTLE_WEAPON_INSTANCE {
                CHAR
            } else {
                0
            },
            ..Default::default()
        };
        item(
            db,
            pid,
            pb::ItemInfo {
                item_id: wid,
                item_tag: tag(pb::EBagItemTag::Weapon),
                item: Some(Kind::Weapon(w)),
                ..Default::default()
            },
            inst,
        );
    }
    let plaza = pb::SceneData {
        scene_id: 9999,
        ..Default::default()
    };
    db.put_scene(
        pid,
        &SceneRow {
            scene_id: 9999,
            process: 5,
            pos: None,
            rot: None,
            data: plaza.encode_to_vec(),
            source: "capture".into(),
        },
    )
    .unwrap();
    // The starting look every player holds (new players from the start, older ones from
    // migration 26) and the first plaza reward's umbrella, which every new character wears.
    let start = &game_data().new_player;
    for look in [start.badge.unwrap(), start.wallpaper.unwrap(), UMBRELLA] {
        give(db, pid, look, 1);
    }
    give(db, pid, RECRUITMENT, 1);
    finish_story(db, pid, bugfield::game::scene::SWITCHING_STORY);
    p
}

/// The unlock item of recruitment (game::gacha).
pub const RECRUITMENT: u32 = 100_000_007;

/// The umbrella every new character wears (game::inventory::add_character).
pub const UMBRELLA: u32 = 4050;

/// Put a quest in progress for a player, every condition at 0.
pub fn in_progress(db: &Db, player_id: u32, quest_id: u32) {
    let cfg = game_data().quests.quest(quest_id).unwrap();
    let q = pb::Quest {
        quest_id,
        conditions: (cfg.conditions.iter())
            .map(|&condition_id| pb::Condition {
                condition_id,
                status: pb::QuestStatus::InProgress as i32,
                ..Default::default()
            })
            .collect(),
        status: pb::QuestStatus::InProgress as i32,
        bonus_times: 1,
        ..Default::default()
    };
    db.put_record(
        player_id,
        System::Quests,
        0,
        quest_id.into(),
        &q.encode_to_vec(),
    )
    .unwrap();
}

/// The start of the game day now (04:00 server time), as the server keys daily things.
pub fn game_day_start() -> i64 {
    Period::Day.start_at(unix_now(), settings().time_zone.into())
}

/// Today (days since 1970, from 00:00 server time), as the daily mails count.
pub fn calendar_day() -> i64 {
    (unix_now() + i64::from(settings().time_zone)).div_euclid(86_400)
}

/// Today's game day (days since 1970, from 04:00 server time), as the sign-ins count login days.
pub fn game_day() -> i64 {
    bugfield::game::periods::day_number(unix_now(), settings().time_zone.into())
}

/// The player's login counted today for the sign-ins (game::sign_in). Every stock player is, so
/// a login sends one sign-in notice; a test of the day's count sets "sign_in_day" back.
pub fn sign_ins_counted(db: &Db, player_id: u32) {
    db.put_counter(player_id, "sign_in_day", game_day())
        .unwrap();
}

/// The quest of a regular event's daily prize (game::regular_events) in this status: Completed
/// (offered) or Finish (claimed).
pub fn prize_quest(activity: u32, achieve: u32, status: pb::QuestStatus) -> pb::Quest {
    let status = status as i32;
    pb::Quest {
        conditions: vec![pb::Condition {
            condition_id: achieve,
            progress: 1,
            status,
        }],
        status,
        complete_count: u32::from(status == pb::QuestStatus::Finish as i32),
        bonus_times: 1,
        activity_id: activity,
        ..Default::default()
    }
}

/// The running regular events' daily prizes offered, unclaimed: every stock player's login day
/// is counted today (`sign_ins_counted`), so its prizes are out.
pub fn daily_prizes_offered(db: &Db, player_id: u32) {
    for e in game_data().regular_events.open_at(unix_now()) {
        for p in &e.daily {
            let q = prize_quest(e.activity, p.achieve, pb::QuestStatus::Completed);
            db.put_record(
                player_id,
                System::Quests,
                EVENT_QUEST,
                p.achieve.into(),
                &q.encode_to_vec(),
            )
            .unwrap();
        }
    }
}

/// Every running event's quests (game::activity_quests) and the running battle pass's quests
/// (game::battle_pass, for today and this week) claimed. Every stock player has them claimed,
/// so their counts never move in other systems' tests and a login makes none; a test of either
/// system deletes them (`no_event_quests`, `no_pass_quests`).
pub fn event_quests_claimed(db: &Db, player_id: u32) {
    let now = unix_now();
    let data = game_data();
    let events =
        (data.activity_quests.open_at(now)).flat_map(|e| e.quests.keys().map(|a| (e.activity, *a)));
    let pass = (data.battle_passes.running(now).into_iter())
        .flat_map(|p| p.quests.keys().map(|a| (p.activity, *a)));
    for (activity, achieve) in events.chain(pass) {
        claimed_quest(db, player_id, activity, achieve);
    }
    let tz: i64 = settings().time_zone.into();
    db.put_counter(player_id, "battle_pass_day", game_day())
        .unwrap();
    db.put_counter(
        player_id,
        "battle_pass_week",
        Period::Week.start_at(now, tz),
    )
    .unwrap();
}

/// An event quest (questId 0, its activity, one condition) Finished.
pub fn claimed_quest(db: &Db, player_id: u32, activity: u32, achieve: u32) {
    const FINISH: i32 = pb::QuestStatus::Finish as i32;
    let q = pb::Quest {
        conditions: vec![pb::Condition {
            condition_id: achieve,
            progress: 0,
            status: FINISH,
        }],
        status: FINISH,
        complete_count: 1,
        bonus_times: 1,
        activity_id: activity,
        ..Default::default()
    };
    db.put_record(
        player_id,
        System::Quests,
        EVENT_QUEST,
        achieve.into(),
        &q.encode_to_vec(),
    )
    .unwrap();
}

/// A player without the running battle pass's quests and day counts: their next login makes
/// them as for a new pass.
pub fn no_pass_quests(db: &Db, player_id: u32) {
    if let Some(p) = game_data().battle_passes.running(unix_now()) {
        for &achieve in p.quests.keys() {
            db.delete_record(player_id, System::Quests, EVENT_QUEST, achieve.into())
                .unwrap();
        }
    }
    db.put_counter(player_id, "battle_pass_day", 0).unwrap();
    db.put_counter(player_id, "battle_pass_week", 0).unwrap();
}

/// The quest records' kind for event quests (game::quests).
pub const EVENT_QUEST: i64 = 4;
/// The quest records' kind for an import's quests without an id, kept by their condition.
pub const LOOSE_QUEST: i64 = 1;

/// A player without any event quest yet: their first login makes them.
pub fn no_event_quests(db: &Db, player_id: u32) {
    for e in game_data().activity_quests.open_at(unix_now()) {
        for &achieve in e.quests.keys() {
            db.delete_record(player_id, System::Quests, EVENT_QUEST, achieve.into())
                .unwrap();
        }
    }
}

/// Today's daily wishing tasks for a player: these quests in slots 1.., in progress.
///
/// Every stock player starts with none drawn today (`daily_tasks(db, id, &[])`), so a login
/// draws nothing; a test that wants the draw sets "wish_tasks_day" back.
pub fn daily_tasks(db: &Db, player_id: u32, quests: &[u32]) {
    db.put_counter(player_id, "wish_tasks_day", game_day_start())
        .unwrap();
    for slot in 1..=4 {
        let q = quests.get(slot - 1).copied().unwrap_or(0);
        db.put_counter(player_id, &format!("wish_task_{slot}"), q.into())
            .unwrap();
        if q != 0 {
            in_progress(db, player_id, q);
        }
    }
}

/// A story's last quest: its quest group's last (what quests::story_done reads).
pub fn story_last_quest(story: u32) -> u32 {
    let q = &game_data().quests;
    let group = q.quest(q.stories[&story].quest).unwrap().group;
    *q.groups[&group].last().unwrap()
}

/// So many things of a scene found, by the count the map shows.
pub fn explored(db: &Db, player_id: u32, scene_id: u32, process: u32) {
    let data = pb::SceneData {
        scene_id,
        ..Default::default()
    };
    let row = SceneRow {
        scene_id,
        process,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "imported".into(),
    };
    db.put_scene(player_id, &row).unwrap();
}

/// A quest in this state; Locked: never taken.
pub fn quest_at(db: &Db, player_id: u32, quest_id: u32, status: pb::QuestStatus) {
    let id = quest_id.into();
    if status == pb::QuestStatus::Locked {
        return db.delete_record(player_id, System::Quests, 0, id).unwrap();
    }
    let q = pb::Quest {
        quest_id,
        status: status as i32,
        complete_count: u32::from(status == pb::QuestStatus::Finish),
        ..Default::default()
    };
    db.put_record(player_id, System::Quests, 0, id, &q.encode_to_vec())
        .unwrap();
}

/// A field shut to the player: its quest never taken.
pub fn shut(db: &Db, player_id: u32, scene_id: u32) {
    let quest = game_data().gates.fields[&scene_id].quest;
    quest_at(db, player_id, quest, pb::QuestStatus::Locked);
}

/// A player no story step has shown anything to: every field is shut.
pub fn before_the_story(db: &Db, player_id: u32) {
    for &scene in game_data().gates.fields.keys() {
        shut(db, player_id, scene);
    }
}

/// A player every quest's dungeon entrance is shown to.
pub fn past_the_story(db: &Db, player_id: u32) {
    for gate in game_data().gates.dungeons.values() {
        quest_at(db, player_id, gate.quest, pb::QuestStatus::Finish);
    }
}

/// Mark a story finished: its last quest Finished.
pub fn finish_story(db: &Db, player_id: u32, story: u32) {
    let last = story_last_quest(story);
    quest_at(db, player_id, last, pb::QuestStatus::Finish);
}

pub fn gather_tool_weapon_id() -> u32 {
    let mut ids: Vec<u32> = game_data()
        .weapon_system
        .iter()
        .filter(|(_, s)| **s == 6)
        .map(|(id, _)| *id)
        .collect();
    ids.sort();
    ids[0]
}

pub struct TestServer {
    pub gate: SocketAddr,
    pub dispatch: SocketAddr,
    pub store: StoreHandle,
    pub running: Running,
}

/// A server on loopback over a private database, with these players (name -> login token).
pub async fn server(names: &[&str]) -> (TestServer, Vec<(PlayerRow, String)>) {
    server_with(names, |_, _| {}).await
}

/// A server whose database `prepare` fills further before it starts (the server owns the
/// database while it runs).
pub async fn server_with(
    names: &[&str],
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> (TestServer, Vec<(PlayerRow, String)>) {
    server_on(Db::open_in_memory().unwrap(), names, prepare).await
}

/// The same over a given database (a file another connection can reach).
pub async fn server_on(
    db: Db,
    names: &[&str],
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> (TestServer, Vec<(PlayerRow, String)>) {
    server_on_settings(db, names, settings(), prepare).await
}

/// The same with other settings.
pub async fn server_on_settings(
    db: Db,
    names: &[&str],
    settings: Settings,
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> (TestServer, Vec<(PlayerRow, String)>) {
    server_on_data(db, names, settings, shared_data(), prepare).await
}

/// The same with game data of its own (an event at another time, say).
pub async fn server_on_data(
    mut db: Db,
    names: &[&str],
    settings: Settings,
    data: std::sync::Arc<GameData>,
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> (TestServer, Vec<(PlayerRow, String)>) {
    let mut players = Vec::new();
    for n in names {
        let p = stock_player(&db, n);
        daily_tasks(&db, p.player_id, &[]);
        sign_ins_counted(&db, p.player_id);
        daily_prizes_offered(&db, p.player_id);
        event_quests_claimed(&db, p.player_id);
        let token = new_token();
        db.transaction(|db| db.issue_token(p.account_uid, 3600, &token))
            .unwrap();
        players.push((p, token));
    }
    let rows: Vec<PlayerRow> = players.iter().map(|(p, _)| p.clone()).collect();
    prepare(&db, &rows);
    let store = StoreHandle::start(db);
    let running = bugfield::server::start_with(settings, data, test_log(), store.clone())
        .await
        .unwrap();
    (
        TestServer {
            gate: running.bound["gate"],
            dispatch: running.bound["dispatch"],
            store,
            running,
        },
        players,
    )
}

pub struct Frame {
    pub name: &'static str,
    pub head: Head,
    pub body: Vec<u8>,
}

impl Frame {
    pub fn msg<T: MsgId>(&self) -> T {
        assert_eq!(self.name, T::NAME, "expected {} got {}", T::NAME, self.name);
        T::decode(self.body.as_slice()).unwrap()
    }
}

pub struct Client {
    sock: TcpStream,
    buf: Vec<u8>,
    pub pkt: u32,
}

impl Client {
    pub async fn connect(addr: SocketAddr) -> Self {
        Self {
            sock: TcpStream::connect(addr).await.unwrap(),
            buf: Vec::new(),
            pkt: 0,
        }
    }

    pub async fn send<T: MsgId>(&mut self, msg: &T) {
        self.send_together(std::slice::from_ref(msg)).await;
    }

    /// Several requests in one write, so the server reads them together.
    pub async fn send_together<T: MsgId>(&mut self, msgs: &[T]) {
        let mut wire = Vec::new();
        for msg in msgs {
            self.pkt += 1;
            wire.extend(frame(
                Head {
                    packet_id: Some(self.pkt),
                    msg_id: T::ID,
                    seq: None,
                },
                &msg.encode_to_vec(),
            ));
        }
        self.sock.write_all(&wire).await.unwrap();
    }

    pub async fn recv(&mut self, n: usize) -> Vec<Frame> {
        let mut out = Vec::new();
        while out.len() < n {
            if let Some((head, body, used)) = parse_frame(&self.buf).unwrap() {
                self.buf.drain(..used);
                out.push(Frame {
                    name: name_of(head.msg_id).unwrap_or("?"),
                    head,
                    body,
                });
                continue;
            }
            let got = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                self.sock.read_buf(&mut self.buf),
            )
            .await;
            match got {
                Ok(Ok(0)) => panic!(
                    "server closed the connection after {:?}",
                    out.iter().map(|f| f.name).collect::<Vec<_>>()
                ),
                Ok(Ok(_)) => {}
                Ok(Err(e)) => panic!("{e}"),
                Err(_) => panic!(
                    "timed out waiting: got {:?}",
                    out.iter().map(|f| f.name).collect::<Vec<_>>()
                ),
            }
        }
        out
    }

    /// One frame if it arrives within `wait`.
    pub async fn try_recv(&mut self, wait: std::time::Duration) -> Option<Frame> {
        loop {
            if let Some((head, body, used)) = parse_frame(&self.buf).unwrap() {
                self.buf.drain(..used);
                return Some(Frame {
                    name: name_of(head.msg_id).unwrap_or("?"),
                    head,
                    body,
                });
            }
            match tokio::time::timeout(wait, self.sock.read_buf(&mut self.buf)).await {
                Ok(Ok(n)) if n > 0 => {}
                _ => return None,
            }
        }
    }
    pub async fn recv_one(&mut self) -> Frame {
        self.recv(1).await.remove(0)
    }

    /// The server closed the connection (frames still queued before the close are skipped).
    pub async fn closed(&mut self) -> bool {
        loop {
            match tokio::time::timeout(
                std::time::Duration::from_secs(2),
                self.sock.read_buf(&mut self.buf),
            )
            .await
            {
                Ok(Ok(0)) | Ok(Err(_)) => return true,
                Ok(Ok(_)) => self.buf.clear(),
                Err(_) => return false,
            }
        }
    }

    /// Nothing arrives within `ms`.
    pub async fn silent(&mut self, ms: u64) -> bool {
        parse_frame(&self.buf).unwrap().is_none()
            && tokio::time::timeout(
                std::time::Duration::from_millis(ms),
                self.sock.read_buf(&mut self.buf),
            )
            .await
            .is_err()
    }
}

/// Number of notices the server sends after PlayerMainDataRsp.
pub const LOGIN_NOTICES: usize = 25;

/// Log in as a player: returns the client and the login notices.
pub async fn login(gate: SocketAddr, player: &PlayerRow, token: &str) -> (Client, Vec<Frame>) {
    let (c, _, notices) = login_main(gate, player, token).await;
    (c, notices)
}

/// Log in: returns the client, PlayerMainDataRsp and the login's notices (any sent between the
/// two replies, such as mail and rewards, first).
pub async fn login_main(
    gate: SocketAddr,
    player: &PlayerRow,
    token: &str,
) -> (Client, pb::PlayerMainDataRsp, Vec<Frame>) {
    let mut c = Client::connect(gate).await;
    c.send(&pb::VerifyLoginTokenReq {
        sdk_uid: player.account_uid.to_string(),
        login_token: token.into(),
        ..Default::default()
    })
    .await;
    let v = c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>();
    assert_eq!(v.status, bugfield::proto::Status::Ok as i32);
    c.send(&pb::PlayerLoginReq::default()).await;
    c.send(&pb::PlayerMainDataReq::default()).await;
    c.recv_one().await.msg::<pb::PlayerLoginRsp>();
    let mut notices = vec![];
    let main = loop {
        let f = c.recv_one().await;
        if f.name == pb::PlayerMainDataRsp::NAME {
            break f.msg::<pb::PlayerMainDataRsp>();
        }
        notices.push(f);
    };
    notices.extend(c.recv(LOGIN_NOTICES).await);
    assert_eq!(main.player_label, player.label);
    (c, main, notices)
}

/// The next ServerSceneSyncDataNotice with one change (UPDATE_*, ENTER, LEAVE): whose, and what.
/// Movement notices before it are skipped.
pub async fn update(c: &mut Client) -> (u32, pb::SceneServerData) {
    loop {
        let f = c.recv_one().await;
        if f.name == "PlayerSceneSyncDataNotice" {
            continue;
        }
        let mut n = f.msg::<pb::ServerSceneSyncDataNotice>();
        assert_eq!(n.data.len(), 1, "one change: {n:?}");
        let d = n.data.remove(0);
        assert_eq!(d.server_data.len(), 1);
        return (d.player_id, d.server_data.into_iter().next().unwrap());
    }
}

/// `a` and `b` friends on both sides, at `intimacy` (in `server_with`'s prepare).
pub fn befriend(db: &Db, a: u32, b: u32, intimacy: u32) {
    let entry = pb::FriendBriefInfo {
        friend_intimacy: intimacy,
        ..Default::default()
    }
    .encode_to_vec();
    for (me, other) in [(a, b), (b, a)] {
        db.put_record(
            me,
            System::Friends,
            pb::FriendListType::Friend as i64,
            other.into(),
            &entry,
        )
        .unwrap();
    }
}

/// Put `num` of a stackable item in a player's bag (in `server_with`'s prepare). Vitality runs
/// from now on: a player whose clock never ran is new and gets all of it at login.
pub fn give(db: &Db, player_id: u32, item_id: u32, num: i64) {
    if item_id == bugfield::game::stamina::VITALITY {
        (db.put_counter(player_id, "vitality_at", unix_now())).unwrap();
    }
    let tag = game_data().items.tag(item_id).expect("a known item");
    let info = pb::ItemInfo {
        item_id,
        item_tag: tag,
        item: Some(pb::item_info::Item::BaseItem(pb::BaseItem { item_id, num })),
        ..Default::default()
    };
    db.add_item(player_id, item_id, tag, &info.encode_to_vec(), 0, num)
        .unwrap();
}

/// Give a player an outfit piece, its first dye scheme open (in `server_with`'s prepare).
pub fn give_outfit(db: &Db, player_id: u32, outfit_id: u32) {
    let outfit = pb::Outfit {
        outfit_id,
        dye_schemes: vec![pb::OutfitDyeScheme {
            scheme_index: 0,
            is_un_lock: true,
            ..Default::default()
        }],
    };
    let info = pb::ItemInfo {
        item_id: outfit_id,
        item_tag: pb::EBagItemTag::Fashion as i32,
        item: Some(pb::item_info::Item::Outfit(outfit)),
        ..Default::default()
    };
    item(db, player_id, info, 0);
}

/// Give a player the 5 character commemorative badges placing characters in a plaza needs (in
/// `server_with`'s prepare): Fei's, Flavoure's, Hikari's, Gazetter's, Shiika's.
pub fn give_badges(db: &Db, player_id: u32) {
    for badge in [51_101, 51_102, 51_103, 51_104, 51_201] {
        give(db, player_id, badge, 1);
    }
}

/// Have one of a player's characters wear this badge (in `server_with`'s prepare).
pub fn wear_badge(db: &Db, player_id: u32, char_id: u32, badge: u32) {
    let data = db
        .character(player_id, char_id)
        .unwrap()
        .expect("character");
    let mut ch = pb::Character::decode(data.as_slice()).unwrap();
    ch.character_appearance.get_or_insert_default().badge = badge;
    db.put_character(player_id, char_id, &ch.encode_to_vec())
        .unwrap();
}

/// Give a player's scene 1 closed field chests (box 10105, as chest 74 is) at these
/// indexes (in `server_with`'s prepare).
pub fn field_chests(db: &Db, player_id: u32, indexes: impl IntoIterator<Item = u32>) {
    let data = pb::SceneData {
        scene_id: 1,
        treasure_boxes: indexes
            .into_iter()
            .map(|index| pb::TreasureBoxData {
                index,
                box_id: 10105,
                r#type: pb::ETreasureBoxType::Normal as i32,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let row = SceneRow {
        scene_id: 1,
        process: 0,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "capture".into(),
    };
    db.put_scene(player_id, &row).unwrap();
}

/// The login's PackNotice: the whole bag.
pub fn login_pack(frames: &[Frame]) -> pb::PackNotice {
    (frames.iter())
        .find(|f| f.name == "PackNotice")
        .map(|f| f.msg())
        .expect("the login's PackNotice")
}

/// How many of an item the login's bag lists.
pub fn held(frames: &[Frame], item: u32) -> i64 {
    held_in(&login_pack(frames), item)
}

/// How many of an item a PackNotice lists (0 if not listed).
pub fn held_in(pack: &pb::PackNotice, item: u32) -> i64 {
    (pack.items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .find(|m| m.item_id == item)
        .map_or(0, |m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => b.num,
            _ => 1,
        })
}

/// Give a player a scene whose collection of this type (ECollectionType) holds these items, as
/// an imported scene keeps it (level/exp 0: saved before they were set), in `server_with`'s
/// prepare.
pub fn found_before(
    db: &Db,
    player_id: u32,
    scene_id: u32,
    kind: u32,
    items: impl IntoIterator<Item = u32>,
) {
    let data = pb::SceneData {
        scene_id,
        collections: vec![pb::CollectionData {
            r#type: kind,
            item_map: items
                .into_iter()
                .map(|item_id| {
                    let r = pb::PbCollectionRewardData {
                        item_id,
                        status: pb::RewardStatus::NotReward as i32,
                    };
                    (item_id, r)
                })
                .collect(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let row = SceneRow {
        scene_id,
        process: 0,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "capture".into(),
    };
    db.put_scene(player_id, &row).unwrap();
}

/// A movement record: the leader (CHAR) walking at x (y 50, z 900).
pub fn moving(x: i32) -> pb::PlayerRecorderData {
    pb::PlayerRecorderData {
        ping: 77,
        char_recorder_data_lst: vec![pb::CharacterRecorderData {
            char_id: CHAR,
            data_lst: vec![pb::SyncRecorderProperty {
                sync_type: 1,
                pos: Some(pb::Vector3 {
                    x,
                    y: 50,
                    z: 900,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// The next frame of this name, skipping the others.
pub async fn next_named(c: &mut Client, name: &str) -> Frame {
    loop {
        let f = c.recv_one().await;
        if f.name == name {
            return f;
        }
    }
}

/// Every frame up to the server going quiet.
pub async fn until_quiet(c: &mut Client) -> Vec<Frame> {
    let mut got = Vec::new();
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        got.push(f);
    }
    got
}

/// The next frame of this name, or None when frames stop for `ms` first.
pub async fn try_named(c: &mut Client, name: &str, ms: u64) -> Option<Frame> {
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(ms)).await {
        if f.name == name {
            return Some(f);
        }
    }
    None
}

/// The reply of this name (it carries the request's packet id), skipping notices, even those
/// of the same name (others' sitting also comes as SceneSitChairRsp).
pub async fn reply_named(c: &mut Client, name: &str) -> Frame {
    loop {
        let f = next_named(c, name).await;
        if f.head.packet_id.is_some() {
            return f;
        }
    }
}

/// The settings screen's "Auto-Join Popular Channel", as the client changes it
/// (GenericGameAReq 9; its toggle is on for 0, off for 1).
pub async fn auto_join(c: &mut Client, on: bool) {
    c.send(&pb::GenericGameAReq {
        generic_msg_id: 9,
        params: vec![pb::CommonParam {
            int_value: if on { 0 } else { 1 },
            ..Default::default()
        }],
        ..Default::default()
    })
    .await;
    let r = reply_named(c, "GenericGameARsp").await;
    assert_eq!(r.msg::<pb::GenericGameARsp>().status, Status::Ok as i32);
}

/// Enter scene 1 without choosing a channel, with Auto-Join Popular Channel on (so players
/// meet in a public channel); returns the channel and the players listed in SceneDataNotice.
pub async fn enter_field(c: &mut Client) -> (u32, Vec<u32>) {
    let (channel, players) = enter_field_seeing(c).await;
    (channel, players.iter().map(|p| p.player_id).collect())
}

/// As `enter_field`, with the card of each player shown there.
pub async fn enter_field_seeing(c: &mut Client) -> (u32, Vec<pb::ScenePlayer>) {
    auto_join(c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let got = c.recv(4).await;
    let channel = got[0].msg::<pb::ChangeSceneChannelRsp>().channel_id;
    let data = got[1].msg::<pb::SceneDataNotice>().data.unwrap();
    (channel, data.players)
}

/// Give a player a poster (`poster_id`: its Poster/Item id) as this instance.
pub fn give_poster(db: &Db, player_id: u32, poster_id: u32, instance_id: u32) {
    let x = pb::PosterInstance {
        poster_id,
        instance_id,
        ..Default::default()
    };
    item(
        db,
        player_id,
        pb::ItemInfo {
            item_id: poster_id,
            item_tag: pb::EBagItemTag::Poster as i32,
            item: Some(pb::item_info::Item::Poster(x)),
            ..Default::default()
        },
        instance_id,
    );
}

/// Give a player a weapon with this durability (in `server_with`'s prepare): the Fishing Pole
/// is 1006001, durability 1000.
pub fn give_weapon(db: &Db, player_id: u32, weapon_id: u32, instance_id: u32, durability: u32) {
    let w = pb::WeaponInstance {
        weapon_id,
        instance_id,
        durability,
        ..Default::default()
    };
    item(
        db,
        player_id,
        pb::ItemInfo {
            item_id: weapon_id,
            item_tag: pb::EBagItemTag::Weapon as i32,
            item: Some(pb::item_info::Item::Weapon(w)),
            ..Default::default()
        },
        instance_id,
    );
}

/// Queue a mail with these items ("id:count,...") for everyone (in `server_with`'s prepare).
pub fn queue_items(db: &Db, title: &str, items: &str) {
    db.queue_mail(&OutboxMail {
        player_id: None,
        sender: "Bugfield".into(),
        title: title.into(),
        content: "For everyone".into(),
        items: items.into(),
        keep_days: 30,
        template: None,
    })
    .unwrap();
}

/// The mail with this title, once the server has taken it from the outbox (within 10 s).
pub async fn mail_titled(c: &mut Client, title: &str) -> pb::MailBriefData {
    for _ in 0..200 {
        c.send(&pb::GetMailsReq::default()).await;
        let mails = next_named(c, "GetMailsRsp")
            .await
            .msg::<pb::GetMailsRsp>()
            .mails;
        if let Some(m) = mails.into_iter().find(|m| m.title == title) {
            return m;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no mail {title:?}");
}

/// Give a player a pet (in `server_with`'s prepare): the Pudding Pup is 200001205.
pub fn give_pet(db: &Db, player_id: u32, pet_id: u32, instance_id: u32, name: &str) {
    let p = pb::PetInstance {
        item_id: pet_id,
        instance_id,
        name: name.into(),
        level: 1,
        ..Default::default()
    };
    put_pet(db, player_id, p);
}

/// Give a player this pet (in `server_with`'s prepare).
pub fn put_pet(db: &Db, player_id: u32, pet: pb::PetInstance) {
    let instance_id = pet.instance_id;
    item(
        db,
        player_id,
        pb::ItemInfo {
            item_id: pet.item_id,
            item_tag: pb::EBagItemTag::Pet as i32,
            item: Some(pb::item_info::Item::Pet(Box::new(pet))),
            ..Default::default()
        },
        instance_id,
    );
}

/// Give a player an armor piece (in `server_with`'s prepare).
pub fn give_armor(db: &Db, player_id: u32, armor_id: u32, instance_id: u32) {
    let a = pb::ArmorInstance {
        armor_id,
        instance_id,
        ..Default::default()
    };
    item(
        db,
        player_id,
        pb::ItemInfo {
            item_id: armor_id,
            item_tag: pb::EBagItemTag::Armor as i32,
            item: Some(pb::item_info::Item::Armor(a)),
            ..Default::default()
        },
        instance_id,
    );
}

/// A character's default outfit pieces (hat, hair, clothes, ornaments), sorted.
pub fn default_outfit(char_id: u32) -> Vec<u32> {
    let c = &game_data().characters[&char_id];
    let mut pieces: Vec<u32> = [c.hat, c.hair, c.cloth]
        .into_iter()
        .flatten()
        .chain(c.orns.iter().copied())
        .collect();
    pieces.sort_unstable();
    pieces.dedup();
    pieces
}

/// The outfits a PackNotice lists, sorted, each with its open dye slots.
pub fn outfits(pack: &pb::PackNotice) -> Vec<(u32, Vec<u32>)> {
    let mut got: Vec<(u32, Vec<u32>)> = (pack.items.iter())
        .filter_map(|d| match &d.main_item.as_ref()?.item {
            Some(pb::item_info::Item::Outfit(o)) => Some(o),
            _ => None,
        })
        .map(|o| {
            let open = (o.dye_schemes.iter())
                .filter(|s| s.is_un_lock)
                .map(|s| s.scheme_index);
            (o.outfit_id, open.collect())
        })
        .collect();
    got.sort();
    got
}
