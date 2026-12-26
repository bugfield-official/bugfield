//! A client connection as the game sees it: who it is, where it stands, and its outbox.
//!
//! Frames leave through the outbox to the connection's own writer (net::gate), which numbers
//! them (seq) as it writes, so frames stay in order whichever task queued them. A client that
//! stops reading fills its outbox; it is then disconnected instead of growing memory.

use tokio::sync::mpsc;

use crate::proto::MsgId;
use crate::store::Vec3;

pub type SessionId = u64;

/// Frames a client may have queued before it counts as not reading.
pub const OUTBOX_FRAMES: usize = 4096;

#[derive(Debug)]
pub struct Outgoing {
    pub msg_id: u32,
    pub packet_id: Option<u32>,
    /// Carries the next seq number (everything after the login replies).
    pub numbered: bool,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Outbox {
    tx: mpsc::Sender<Outgoing>,
}

impl Outbox {
    pub fn new() -> (Self, mpsc::Receiver<Outgoing>) {
        let (tx, rx) = mpsc::channel(OUTBOX_FRAMES);
        (Self { tx }, rx)
    }

    /// Queue a frame; false if the client is gone or not reading.
    pub fn send(&self, o: Outgoing) -> bool {
        self.tx.try_send(o).is_ok()
    }

    pub fn send_msg<T: MsgId>(&self, msg: &T, packet_id: Option<u32>, numbered: bool) -> bool {
        self.send(Outgoing {
            msg_id: T::ID,
            packet_id,
            numbered,
            body: msg.encode_to_vec(),
        })
    }
}

#[derive(Debug)]
pub struct Session {
    pub id: SessionId,
    pub peer: String,
    pub outbox: Outbox,
    pub player_id: Option<u32>,
    pub account_uid: i64,
    /// PlayerLoginReq answered: game requests are taken from now on (game::router).
    pub logged_in: bool,
    /// The chat messages sent lately (game::chat, kept to the client's own pace).
    pub chat_sent: super::chat::Sent,
    /// The Photo Wall's lists this session leafs through (game::photos).
    pub photos: super::photos::Browsing,
    /// Last reported position in the current scene (not while in a dungeon).
    pub pos: Option<Vec3>,
    pub rot: Option<Vec3>,
    /// The dungeon the player is in, 0 in a scene.
    pub dungeon_id: u32,
    /// How often the player was put somewhere (scene or dungeon entry): a scene change that
    /// waited for the database applies only if no other came in between (game::scene).
    pub moves: u64,
    /// The dungeon run: when it started (DungeonOperate START) and how long it took (END), ms.
    pub run_started_ms: Option<i64>,
    pub run_ms: Option<i64>,
    /// The abyss bonus tier (AbyssRankType) the runs count for: the last team saved.
    pub abyss_tier: i32,
    /// Chests dropped by won fights this session (game::chests).
    pub drops: super::chests::Drops,
    /// Items kills dropped this session, not yet picked up (game::kill_drops).
    pub kill_drops: super::kill_drops::Held,
    /// Whether each field encounter that appeared carries a chest (game::encounters).
    pub encounter_chests: super::encounters::Chests,
    /// What the dungeon run holds while the player is in it (game::dungeon).
    pub dungeon_run: super::dungeon::Run,
    /// A resource stage's next run asked to count several times, until the next dungeon
    /// entry (game::dungeon::multiply).
    pub dungeon_times: Option<super::dungeon::Times>,
    /// How many snowmen's drops a won run can still ask for (game::snowmen).
    pub snowmen: Option<u32>,
    /// A fishing cast waiting for its result (game::fishing).
    pub fishing: Option<super::fishing::Cast>,
    /// The field challenge the player started and has not ended (game::challenge).
    pub challenge: Option<u32>,
    /// The world puzzle the player started and has not ended (game::puzzles).
    pub puzzle: Option<u32>,
    /// The game day the moons and pots were last told for (game::pots).
    pub moon_day: Option<i64>,
    /// The characters that died since the player entered the scene (game::fallen).
    pub fallen: std::collections::BTreeSet<u32>,
    /// When the next life skill study ends, unix s (game::life).
    pub study_due: Option<i64>,
    /// When the player's next buff ends, unix s (game::buffs).
    pub buff_due: Option<i64>,
    /// When the player's next vitality recovers, unix s (game::stamina).
    pub vitality_due: Option<i64>,
    /// The field flags the client was told are open (game::quests).
    pub flags: std::collections::BTreeSet<crate::gamedata::quests::Flag>,
    /// Main data was sent: the client has its state (later pushes, such as game::wishing's
    /// conversion, wait for it).
    pub main_data_sent: bool,
    /// Disconnect after this request, and why (a frame could not be queued; the player logged
    /// out).
    pub closing: Option<&'static str>,
    /// When the connection opened (it must log in soon after: Game::close_unlogged).
    pub opened: std::time::Instant,
    /// A login token is being checked: a connection checks one at a time (game::player).
    pub logging_in: bool,
    /// Logins refused on this connection; at game::player::LOGIN_TRIES it is closed.
    pub logins_refused: u8,
}

impl Session {
    /// The player leaves for another scene, channel or dungeon: what they ran in the field ends.
    pub fn moved_on(&mut self) {
        self.moves += 1;
        (self.challenge, self.puzzle) = (None, None);
    }

    pub fn new(id: SessionId, peer: String, outbox: Outbox) -> Self {
        Self {
            id,
            peer,
            outbox,
            player_id: None,
            logged_in: false,
            chat_sent: Default::default(),
            photos: Default::default(),
            account_uid: 0,
            pos: None,
            rot: None,
            dungeon_id: 0,
            moves: 0,
            run_started_ms: None,
            run_ms: None,
            abyss_tier: 0,
            drops: Default::default(),
            kill_drops: Default::default(),
            encounter_chests: Default::default(),
            dungeon_run: Default::default(),
            dungeon_times: None,
            snowmen: None,
            fishing: None,
            challenge: None,
            puzzle: None,
            moon_day: None,
            fallen: Default::default(),
            study_due: None,
            buff_due: None,
            vitality_due: None,
            flags: Default::default(),
            main_data_sent: false,
            closing: None,
            opened: std::time::Instant::now(),
            logging_in: false,
            logins_refused: 0,
        }
    }

    fn push<T: MsgId>(&mut self, msg: &T, packet_id: Option<u32>, numbered: bool) {
        if !self.outbox.send_msg(msg, packet_id, numbered) {
            self.closing = Some("outbox full");
        }
    }

    /// The reply to a request: its packet id and the next seq.
    pub fn reply<T: MsgId>(&mut self, msg: &T, packet_id: Option<u32>) {
        self.push(msg, packet_id, true);
    }

    /// A notice: the next seq, no packet id.
    pub fn notify<T: MsgId>(&mut self, msg: &T) {
        self.push(msg, None, true);
    }

    /// A frame without seq (the login replies and pings).
    pub fn raw<T: MsgId>(&mut self, msg: &T, packet_id: Option<u32>) {
        self.push(msg, packet_id, false);
    }

    /// An already encoded frame (recorded replies).
    pub fn send_bytes(
        &mut self,
        msg_id: u32,
        body: Vec<u8>,
        packet_id: Option<u32>,
        numbered: bool,
    ) {
        if !self.outbox.send(Outgoing {
            msg_id,
            packet_id,
            numbered,
            body,
        }) {
            self.closing = Some("outbox full");
        }
    }
}
