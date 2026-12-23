//! The Game Hall (game::game_hall) and Game Coins (game::game_coins): a hall of logged-in players
//! and the requests as the client shapes them.

mod coins;
mod collapse;
mod parties;
mod play;
mod watch_step;

use std::sync::Arc;
use std::time::Duration;

use bugfield::gamedata::GameData;
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow};

use crate::common::{
    CHAR, Client, Frame, TestServer, game_data, give, login, moving, server_on_data, settings,
    shared_data,
};

const BALLOONS: (u32, u32) = (1001, 100_101);
const PARKOUR: (u32, u32) = (1002, 100_201);
/// Spear fight: a sub mode of the tables that belongs to no Global mode.
const SPEAR: (u32, u32) = (1001, 100_301);
/// A character no stock player has.
const NOT_OWNED: u32 = 403_001;
/// The beacon's reach (BeaconRange 7 m).
const REACH: i32 = 700;
const PLAZA: u32 = 9_999;

/// The item that opens the Game Hall (PlayerUnlock TeamGamePlayer).
fn hall_unlock() -> u32 {
    (game_data().items)
        .unlock_item(pb::EUnlockFunctionType::TeamGamePlayer)
        .expect("the Game Hall's unlock")
}

/// Take a player's Game Hall unlock away (in `hall_with`'s prepare).
fn take_unlock(db: &Db, player_id: u32) {
    let rows: Vec<i64> = (db.load_player_data(player_id).unwrap().items.iter())
        .filter(|i| i.item_id == hall_unlock())
        .map(|i| i.id)
        .collect();
    db.delete_items(player_id, &rows).unwrap();
}

// --- a hall of players ----------------------------------------------------------------------

/// Logged-in players, each in their own plaza (where login puts them), or all in player 0's
/// plaza standing at x 0 (`together`).
struct Hall {
    srv: TestServer,
    cs: Vec<Client>,
    ids: Vec<u32>,
    labels: Vec<u32>,
    /// Each player and their login token, to log in again.
    logins: Vec<(PlayerRow, String)>,
}

async fn hall(names: &[&str], together: bool) -> Hall {
    hall_with(names, together, |_, _| {}).await
}

/// A hall whose database `prepare` fills further before the server starts.
async fn hall_with(
    names: &[&str],
    together: bool,
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> Hall {
    hall_on(shared_data(), names, together, prepare).await
}

/// The same on this game data. Everyone holds the Game Hall's unlock.
async fn hall_on(
    data: Arc<GameData>,
    names: &[&str],
    together: bool,
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> Hall {
    let db = Db::open_in_memory().unwrap();
    let (srv, players) = server_on_data(db, names, settings(), data, |db, rows| {
        for r in rows {
            give(db, r.player_id, hall_unlock(), 1);
        }
        prepare(db, rows);
    })
    .await;
    let mut cs = Vec::new();
    for (p, token) in &players {
        cs.push(login(srv.gate, p, token).await.0);
    }
    let mut h = Hall {
        srv,
        cs,
        ids: players.iter().map(|(p, _)| p.player_id).collect(),
        labels: players.iter().map(|(p, _)| p.label).collect(),
        logins: players,
    };
    if together {
        for i in 0..h.cs.len() {
            if i > 0 {
                h.visit(i, 0).await;
            }
            stand(&mut h.cs[i], 0).await;
        }
    }
    h.quiet().await;
    h
}

impl Hall {
    /// Everything each client was sent since, until all are quiet.
    ///
    /// Every client is read in turn until none has had anything for a while, so a large hall
    /// waits once, not once per player.
    async fn heard(&mut self) -> Vec<Vec<Frame>> {
        let mut out: Vec<Vec<Frame>> = self.cs.iter().map(|_| vec![]).collect();
        let mut last = std::time::Instant::now();
        while last.elapsed() < QUIET {
            for (c, got) in self.cs.iter_mut().zip(&mut out) {
                while let Some(f) = c.try_recv(Duration::from_millis(5)).await {
                    got.push(f);
                    last = std::time::Instant::now();
                }
            }
        }
        out
    }

    async fn quiet(&mut self) {
        self.heard().await;
    }

    /// Player `i` sends `req`; what they got back (the reply among it).
    async fn act<T: MsgId>(&mut self, i: usize, req: &T) -> Vec<Frame> {
        self.cs[i].send(req).await;
        drain(&mut self.cs[i]).await
    }

    /// Player `i` sends `req`; the reply's status (the others' frames left unread).
    async fn status<T: MsgId, R: MsgId + StatusOf>(&mut self, i: usize, req: &T) -> i32 {
        reply::<R>(&self.act(i, req).await).status_of()
    }

    /// Player `i` goes offline.
    async fn offline(&mut self, i: usize) {
        drop(std::mem::replace(
            &mut self.cs[i],
            Client::connect(self.srv.gate).await,
        ));
    }

    /// Player `i` logs in again; the login's notices.
    async fn relogin(&mut self, i: usize) -> Vec<Frame> {
        let (p, token) = &self.logins[i];
        let (c, frames) = login(self.srv.gate, p, token).await;
        self.cs[i] = c;
        frames
    }

    /// Player `i` goes back to their own plaza.
    async fn go_home(&mut self, i: usize) {
        self.visit(i, i).await;
    }

    /// Player `i` goes to player `owner`'s plaza; what they were sent.
    async fn visit(&mut self, i: usize, owner: usize) -> Vec<Frame> {
        let req = pb::ChangeSceneChannelReq {
            scene_id: PLAZA,
            channel_label: self.labels[owner],
            ..Default::default()
        };
        let got = self.act(i, &req).await;
        let r: pb::ChangeSceneChannelRsp = reply(&got);
        assert_eq!(r.status, Status::Ok as i32);
        got
    }

    /// Player `i` makes a party of `mode`, named as the client names it ("<name>'s ").
    async fn create(&mut self, i: usize, mode: (u32, u32)) -> pb::MpTeamCreateRsp {
        let req = create_req("leader's ", mode, CHAR);
        let r: pb::MpTeamCreateRsp = reply(&self.act(i, &req).await);
        assert_eq!(r.status, Status::Ok as i32);
        self.quiet().await;
        r
    }

    /// Player `i` joins the party of player `leader`.
    async fn join(&mut self, i: usize, leader: usize) {
        let req = pb::MpTeamJoinReq {
            team_id: self.ids[leader],
            character_id: CHAR,
        };
        let r: pb::MpTeamJoinRsp = reply(&self.act(i, &req).await);
        assert_eq!(r.status, Status::Ok as i32);
        self.quiet().await;
    }

    /// Player `i` (a leader) does a beacon action; the reply.
    async fn beacon(
        &mut self,
        i: usize,
        action: pb::MpBeaconAction,
        at: Option<i32>,
    ) -> pb::MpBeaconActionRsp {
        reply(&self.act(i, &beacon_req(action, at)).await)
    }

    /// Player `i` (a leader) puts their beacon down at x `at`.
    async fn placed(&mut self, i: usize, at: i32) {
        let r = self.beacon(i, pb::MpBeaconAction::Move, None).await;
        assert_eq!(r.status, Status::Ok as i32);
        let r = self.beacon(i, pb::MpBeaconAction::Place, Some(at)).await;
        assert_eq!(r.status, Status::Ok as i32);
        self.quiet().await;
    }

    /// Player `i` answers the call-in of `leader`'s party: ready.
    async fn ready(&mut self, i: usize, leader: usize) -> Vec<Frame> {
        self.answer(i, leader, true).await
    }

    /// Player `i` answers the call-in of `leader`'s party.
    async fn answer(&mut self, i: usize, leader: usize, is_ready: bool) -> Vec<Frame> {
        let req = pb::MpBeaconPlayerReadyReq {
            team_id: self.ids[leader],
            is_ready,
        };
        self.act(i, &req).await
    }

    /// The leader `i` confirms, as their client does (GenericSceneAReq 3).
    async fn confirm(&mut self, i: usize, ready: bool) -> Vec<Frame> {
        let req = confirm_req(self.ids[i], ready);
        self.act(i, &req).await
    }
}

fn create_req(
    name: &str,
    (mode_id, sub_mode_id): (u32, u32),
    character_id: u32,
) -> pb::MpTeamCreateReq {
    pb::MpTeamCreateReq {
        team_name: name.into(),
        mode_id,
        sub_mode_id,
        character_id,
    }
}

fn beacon_req(action: pb::MpBeaconAction, at: Option<i32>) -> pb::MpBeaconActionReq {
    pb::MpBeaconActionReq {
        action: action as i32,
        position: at.map(pos),
        rotation: at.map(|_| pb::Vector3 {
            y: 26_280,
            ..Default::default()
        }),
    }
}

fn confirm_req(team: u32, ready: bool) -> pb::GenericSceneAReq {
    pb::GenericSceneAReq {
        generic_msg_id: 3,
        params: vec![
            pb::CommonParam {
                int_value: team.into(),
                ..Default::default()
            },
            pb::CommonParam {
                bool_value: ready,
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

/// Where common::moving stands a player at x.
fn pos(x: i32) -> pb::Vector3 {
    pb::Vector3 {
        x,
        y: 50,
        z: 900,
        ..Default::default()
    }
}

/// Stand at x, once the world has it.
async fn stand(c: &mut Client, x: i32) {
    c.send(&pb::PlayerSceneRecordReq {
        data: Some(moving(x)),
    })
    .await;
    loop {
        if c.recv_one().await.name == "PlayerSceneSyncDataNotice" {
            return;
        }
    }
}

/// How long a client must have been sent nothing to count as quiet.
const QUIET: Duration = Duration::from_millis(300);

async fn drain(c: &mut Client) -> Vec<Frame> {
    let mut got = vec![];
    while let Some(f) = c.try_recv(QUIET).await {
        got.push(f);
    }
    got
}

/// The reply of this type among the frames.
fn reply<T: MsgId>(got: &[Frame]) -> T {
    let f = (got.iter())
        .find(|f| f.name == T::NAME && f.head.packet_id.is_some())
        .unwrap_or_else(|| panic!("no {} in {:?}", T::NAME, names(got)));
    f.msg()
}

/// No reply, only PlayerNotInMPTeamNotice naming the request and its packet.
fn not_in_party(got: &[Frame], msg_id: u32, packet_id: u32) {
    assert_eq!(names(got), ["PlayerNotInMPTeamNotice"], "no reply");
    let n: Vec<pb::PlayerNotInMpTeamNotice> = notices(got);
    assert_eq!((n[0].msg_id, n[0].packet_id), (msg_id, packet_id));
}

/// An item's total in the last PackNotice among the frames that lists it.
fn bag(got: &[Frame], item: u32) -> Option<i64> {
    (got.iter().rev())
        .filter(|f| f.name == "PackNotice")
        .filter_map(|f| {
            let pack: pb::PackNotice = f.msg();
            let d = pack
                .items
                .into_iter()
                .find_map(|d| d.main_item.filter(|m| m.item_id == item))?;
            Some(match d.item {
                Some(pb::item_info::Item::BaseItem(b)) => b.num,
                _ => 0,
            })
        })
        .next()
}

/// The notices of this type among the frames.
fn notices<T: MsgId>(got: &[Frame]) -> Vec<T> {
    (got.iter())
        .filter(|f| f.name == T::NAME && f.head.packet_id.is_none())
        .map(|f| f.msg())
        .collect()
}

/// The Game Hall's frames, in order (scene syncs and the like left out).
fn names(got: &[Frame]) -> Vec<&'static str> {
    (got.iter())
        .map(|f| f.name)
        .filter(|n| n.contains("MP") || n.starts_with("GenericSceneA"))
        .collect()
}

trait StatusOf {
    fn status_of(&self) -> i32;
}

macro_rules! status_of {
    ($($t:ident),*) => {$(impl StatusOf for pb::$t {
        fn status_of(&self) -> i32 {
            self.status
        }
    })*};
}

status_of!(
    MpTeamCreateRsp,
    MpTeamInfoRsp,
    MpTeamJoinRsp,
    MpTeamQuitRsp,
    MpTeamKickMemberRsp,
    MpTeamInviteRsp,
    MpTeamRenameRsp,
    MpTeamGameModeChangeRsp,
    MpSwapCharacterRsp,
    MpTeamDismissRsp,
    MpBeaconActionRsp,
    MpBeaconPlayerReadyRsp,
    GenericSceneARsp,
    MpGameStartRsp,
    MpPlayRoomReadyRsp,
    MpPlayRoomExitRsp,
    MpPlayRoomRewardInfoRsp,
    BuyGameCoinRsp
);

/// The members a beacon shows and whether each answered, sorted.
fn answers(b: &pb::MpBeacon) -> Vec<(u32, bool)> {
    let mut v: Vec<(u32, bool)> = b.members.iter().map(|(k, v)| (*k, *v)).collect();
    v.sort();
    v
}

fn team_beacon(got: &[Frame]) -> Vec<Option<pb::MpBeacon>> {
    (notices::<pb::MpTeamBeaconNotice>(got).into_iter())
        .map(|n| n.beacon)
        .collect()
}

fn scene_beacons(got: &[Frame]) -> Vec<pb::SceneMpBeaconNotice> {
    notices(got)
}

/// The beacons in the (last) scene data sent.
fn data_beacons(got: &[Frame]) -> Vec<pb::MpBeacon> {
    let scenes: Vec<pb::SceneDataNotice> = notices(got);
    let last = scenes.into_iter().last().expect("a SceneDataNotice");
    last.data.unwrap().m_p_beacons
}

fn sorted(mut v: Vec<u32>) -> Vec<u32> {
    v.sort();
    v
}

fn member_ids(m: &Option<pb::MpTeamMembers>) -> Vec<u32> {
    sorted(m.as_ref().unwrap().members.keys().copied().collect())
}
