//! Playing: starting a game, the room, its events, the results, leaving early.

use std::time::Duration;

use bugfield::game::game_hall::room::COUNTDOWN_MS;
use bugfield::gamedata::game_hall::Map;
use bugfield::log::{unix_ms, unix_now};
use bugfield::proto::pb::MpPlayRoomEventType as Ev;
use bugfield::proto::{MsgId, Status, pb};

use super::*;
use crate::common::{CHAR, SECOND, game_data};

const COIN: u32 = 117;
const POINTS: u32 = 121;

/// Puts players 0..size of the hall in a party of `mode` led by player 0, called in and confirmed.
async fn call_in(h: &mut Hall, size: usize, mode: (u32, u32)) {
    h.create(0, mode).await;
    for i in 1..size {
        h.join(i, 0).await;
    }
    h.placed(0, 100).await;
    assert_eq!(
        h.beacon(0, pb::MpBeaconAction::CallIn, None).await.status,
        Status::Ok as i32
    );
    for i in 1..size {
        h.ready(i, 0).await;
    }
    h.quiet().await;
    let got = h.confirm(0, true).await;
    assert!(team_beacon(&got)[0].as_ref().unwrap().can_start);
    h.quiet().await;
}

/// Everyone of `names` in player 0's plaza, in a party ready to start.
async fn ready_to_start(names: &[&str], mode: (u32, u32)) -> Hall {
    let mut h = hall(names, true).await;
    call_in(&mut h, names.len(), mode).await;
    h
}

/// The leader starts the game; returns each player's MPRoomEnterNotice.
async fn started(h: &mut Hall) -> Vec<pb::MpRoomEnterNotice> {
    let got = h.act(0, &pb::MpGameStartReq::default()).await;
    assert_eq!(reply::<pb::MpGameStartRsp>(&got).status, Status::Ok as i32);
    let mut heard = h.heard().await;
    heard[0].splice(0..0, got);
    (heard.iter())
        .filter_map(|f| notices(f).into_iter().next())
        .collect()
}

/// Every player in the room loads, through the countdown and into the game; returns its start
/// time.
async fn playing(h: &mut Hall, room: &[usize]) -> i64 {
    for &i in room {
        h.act(i, &pb::MpPlayRoomReadyReq { ready: true }).await;
    }
    let mut start = 0;
    for &i in room {
        start = (until_event(&mut h.cs[i], Ev::MpPlayRoomEventGameStart).await).game_start_time;
    }
    h.quiet().await;
    start
}

/// The next room event of a kind, waiting through the countdown.
async fn until_event(c: &mut Client, kind: Ev) -> pb::MpPlayRoomEvent {
    let wait = Duration::from_millis(COUNTDOWN_MS as u64 + 2000);
    loop {
        let f = (c.try_recv(wait).await).unwrap_or_else(|| panic!("no {kind:?}"));
        if f.name == "MPPlayRoomEventNotice" {
            let n: pb::MpPlayRoomEventNotice = f.msg();
            if let Some(e) = n.events.into_iter().find(|e| e.event_type == kind as i32) {
                return e;
            }
        }
    }
}

fn ev(kind: Ev, id: i32) -> pb::MpPlayRoomEvent {
    pb::MpPlayRoomEvent {
        event_type: kind as i32,
        id,
        ..Default::default()
    }
}

/// Player `i` sends room events; returns what everyone was sent (them included).
async fn moves(h: &mut Hall, i: usize, events: Vec<pb::MpPlayRoomEvent>) -> Vec<Vec<Frame>> {
    h.cs[i].send(&pb::MpPlayRoomEventReq { events }).await;
    h.heard().await
}

/// The room events among frames, as (type, id, player_id).
fn events(got: &[Frame]) -> Vec<(i32, i32, u32)> {
    (all_events(got).into_iter())
        .map(|e| (e.event_type, e.id, e.player_id))
        .collect()
}

fn all_events(got: &[Frame]) -> Vec<pb::MpPlayRoomEvent> {
    (notices::<pb::MpPlayRoomEventNotice>(got).into_iter())
        .flat_map(|n| n.events)
        .collect()
}

/// The GameFinish events among frames.
fn finishes(got: &[Frame]) -> Vec<pb::MpPlayRoomEvent> {
    (all_events(got).into_iter())
        .filter(|e| e.event_type == Ev::MpPlayRoomEventGameFinish as i32)
        .collect()
}

fn t(kind: Ev, id: i32, who: u32) -> (i32, i32, u32) {
    (kind as i32, id, who)
}

/// The map the room plays, from its enter notice.
fn map_of(enter: &pb::MpRoomEnterNotice) -> Map {
    let id = enter.game_mode_info.unwrap().gameplay_id;
    game_data()
        .game_hall
        .map(id)
        .cloned()
        .expect("a map of the tables")
}

/// (item, amount) of reward details.
fn amounts(d: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    (d.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(x)) => (m.item_id, x.num),
            _ => (m.item_id, 0),
        })
        .collect()
}

/// A whole platform game, from the start to the results.
///
/// The leader pays a coin (its PackNotice comes before the reply), and everyone enters the room
/// on one of the mode's maps with the goal and the first platform shown. GameReady comes once
/// all have loaded, and GameStart after the countdown. Reaching the goal finishes a player once;
/// the last finish carries play_mode 1. The results give 3 stars, the finishers ranked by time,
/// 50 Game Points a star and the day's bonus, then the bag. The party stays, without its beacon.
#[tokio::test]
async fn a_platform_game_from_start_to_results() {
    let mut h = ready_to_start(&["leader", "b", "c"], PARKOUR).await;
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);
    let got = h.act(0, &pb::MpGameStartReq::default()).await;
    let pack = got.iter().position(|f| f.name == "PackNotice").unwrap();
    let rsp = got.iter().position(|f| f.name == "MPGameStartRsp").unwrap();
    assert!(pack < rsp, "the coin's PackNotice first");
    assert_eq!(bag(&got, COIN), Some(5));
    assert_eq!(reply::<pb::MpGameStartRsp>(&got).team_id, a);
    assert_eq!(
        names(&got),
        [
            "MPGameStartRsp",
            "MPRoomEnterNotice",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice"
        ]
    );
    assert_eq!(team_beacon(&got), [None]);
    assert_eq!(scene_beacons(&got)[0].beacons[&a], pb::MpBeacon::default());
    let enter: pb::MpRoomEnterNotice = notices(&got).remove(0);
    let mode = enter.game_mode_info.unwrap();
    let sub = game_data()
        .game_hall
        .sub_mode(PARKOUR.0, PARKOUR.1)
        .unwrap();
    assert!(sub.maps.contains(&mode.gameplay_id));
    assert_eq!(
        (mode.mode_id, mode.sub_mode_id, mode.game_mode),
        (PARKOUR.0, PARKOUR.1, 2)
    );
    let map = map_of(&enter);
    let n = map.pieces as i32;
    let shown = enter
        .room_info
        .clone()
        .unwrap()
        .magic_platform
        .unwrap()
        .show_platform_list;
    assert_eq!(shown, [n, 1], "the goal, then the first");
    let heard = h.heard().await;
    for got in &heard[1..] {
        let theirs: pb::MpRoomEnterNotice = notices(got).remove(0);
        assert_eq!(theirs, enter);
        assert_eq!(team_beacon(got), [None]);
        assert_eq!(bag(got, COIN), None, "only the leader pays");
    }

    let got = h.act(0, &pb::MpPlayRoomReadyReq { ready: true }).await;
    assert_eq!(
        names(&got),
        ["MPPlayRoomReadyRsp"],
        "the others are loading"
    );
    h.act(1, &pb::MpPlayRoomReadyReq { ready: true }).await;
    let loaded = unix_ms();
    let got = h.act(2, &pb::MpPlayRoomReadyReq { ready: true }).await;
    assert_eq!(events(&got), [t(Ev::MpPlayRoomEventGameReady, 0, 0)]);
    let start = until_event(&mut h.cs[0], Ev::MpPlayRoomEventGameStart).await;
    let window = loaded + COUNTDOWN_MS..loaded + COUNTDOWN_MS + 1000;
    assert!(
        window.contains(&start.game_start_time),
        "after the countdown"
    );
    h.quiet().await;

    let goal = || vec![ev(Ev::MpPlayRoomEventEnterMagicArea, n)];
    let heard = moves(&mut h, 1, goal()).await;
    for got in &heard {
        assert_eq!(
            events(got)[0],
            t(Ev::MpPlayRoomEventEnterMagicArea, n, 0),
            "b's move"
        );
        let f = finishes(got);
        assert_eq!((f.len(), f[0].player_id, f[0].play_mode), (1, b, 0));
    }
    let b_time = finishes(&heard[0])[0].time;
    assert_eq!(b_time % 100, 0, "tenths of a second");
    let heard = moves(&mut h, 1, goal()).await;
    assert!(finishes(&heard[0]).is_empty(), "finished already");
    tokio::time::sleep(Duration::from_millis(300)).await;
    moves(&mut h, 0, goal()).await;
    let heard = moves(&mut h, 2, goal()).await;
    let last = finishes(&heard[0]);
    assert_eq!(
        (last[0].player_id, last[0].play_mode),
        (c, 1),
        "the last finisher"
    );

    tokio::time::sleep(Duration::from_millis(800)).await;
    for (i, got) in h.heard().await.iter().enumerate() {
        let s: Vec<pb::MpPlayRoomSettlementNotice> = notices(got);
        assert_eq!(s.len(), 1, "player {i}");
        let rank = s[0].rank.clone().unwrap();
        assert_eq!(rank.star, 3, "everyone finished");
        let order: Vec<u32> = rank.magic_platform.iter().map(|r| r.player_id).collect();
        assert_eq!(order, [b, a, c], "by time");
        assert_eq!(rank.magic_platform[0].time, b_time);
        assert_eq!(s[0].gameplay_id, map.gameplay_id);
        assert_eq!(amounts(&s[0].rewards), [(POINTS, 150)], "50 a star");
        assert_eq!(
            amounts(&s[0].extra_rewards),
            [(POINTS, 3000)],
            "the day's first game"
        );
        let last = rank.magic_platform[2].time;
        assert_eq!(
            s[0].total_consume_time,
            last + 600,
            "the last finish and the delay"
        );
        let settled = got
            .iter()
            .position(|f| f.name == "MPPlayRoomSettlementNotice");
        let pack = got.iter().rposition(|f| f.name == "PackNotice");
        assert!(settled < pack, "the results, then the bag");
        assert_eq!(bag(got, POINTS), Some(3150));
    }

    // The party goes on without its beacon; another call-in takes the coin left.
    let info: pb::MpTeamInfoRsp = reply(&h.act(1, &pb::MpTeamInfoReq { team_id: a }).await);
    assert_eq!(
        member_ids(&info.team_detail.unwrap().members),
        sorted(vec![a, b, c])
    );
    h.placed(0, 100).await;
    let r = h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    assert_eq!(r.status, Status::Ok as i32);
    let info: pb::MpPlayRoomRewardInfoRsp =
        reply(&h.act(0, &pb::MpPlayRoomRewardInfoReq::default()).await);
    assert_eq!(info.status, Status::Ok as i32);
    assert_eq!(
        (
            info.score_week_remain,
            info.score_day_remain,
            info.extra_bonus_day_remain
        ),
        (300_000 - 150, 300_000 - 150, 0)
    );
}

/// Before any game: the whole week's Game Points and today's bonus are still to be won.
#[tokio::test]
async fn reward_info_before_any_game() {
    let mut h = hall(&["new"], false).await;
    let info: pb::MpPlayRoomRewardInfoRsp =
        reply(&h.act(0, &pb::MpPlayRoomRewardInfoReq::default()).await);
    assert_eq!(
        (
            info.status,
            info.score_week_remain,
            info.extra_bonus_day_remain
        ),
        (Status::Ok as i32, 300_000, 3000)
    );
}

/// Platforms show and hide as players move.
///
/// Entering a magic area shows the next platform, and leaving the area starts hiding it.
/// Standing on the platform shows it again, stepping off starts the hiding again, and it goes
/// after the wait unless someone holds it. LeavePlatform says who left. Moves naming no
/// platform are dropped, and the goal never hides.
#[tokio::test]
async fn platforms_show_and_hide_as_players_move() {
    let mut h = ready_to_start(&["leader", "b", "c"], PARKOUR).await;
    let enter = started(&mut h).await;
    let n = map_of(&enter[0]).pieces as i32;
    playing(&mut h, &[0, 1, 2]).await;
    let b = h.ids[1];
    use Ev::*;
    let seen = |heard: &Vec<Vec<Frame>>| events(&heard[0]);
    let heard = moves(&mut h, 1, vec![ev(MpPlayRoomEventEnterMagicArea, 1)]).await;
    assert_eq!(
        seen(&heard),
        [
            t(MpPlayRoomEventEnterMagicArea, 1, 0),
            t(MpPlayRoomEventShowPlatform, 2, 0)
        ]
    );
    let heard = moves(&mut h, 1, vec![ev(MpPlayRoomEventLeaveMagicArea, 1)]).await;
    assert_eq!(
        seen(&heard),
        [
            t(MpPlayRoomEventLeaveMagicArea, 1, 0),
            t(MpPlayRoomEventStartHidePlatform, 2, 0)
        ]
    );
    let heard = moves(&mut h, 1, vec![ev(MpPlayRoomEventEnterPlatform, 2)]).await;
    assert_eq!(
        seen(&heard),
        [
            t(MpPlayRoomEventEnterPlatform, 2, 0),
            t(MpPlayRoomEventShowPlatform, 2, 0)
        ]
    );
    // Player c enters area 2: platform 3 is shown, and platform 1 (shown from the start) is held
    // by it too.
    let heard = moves(&mut h, 2, vec![ev(MpPlayRoomEventEnterMagicArea, 2)]).await;
    assert_eq!(
        seen(&heard),
        [
            t(MpPlayRoomEventEnterMagicArea, 2, 0),
            t(MpPlayRoomEventShowPlatform, 3, 0)
        ]
    );
    let heard = moves(&mut h, 1, vec![ev(MpPlayRoomEventLeavePlatform, 2)]).await;
    assert_eq!(
        seen(&heard),
        [
            t(MpPlayRoomEventLeavePlatform, 2, b),
            t(MpPlayRoomEventStartHidePlatform, 2, 0)
        ]
    );
    let nowhere = vec![
        ev(MpPlayRoomEventEnterPlatform, 0),
        ev(MpPlayRoomEventEnterPlatform, n + 1),
    ];
    let heard = moves(&mut h, 1, nowhere).await;
    assert!(
        heard.iter().all(|f| events(f).is_empty()),
        "no such platform"
    );
    let hidden_at = unix_ms();
    for kind in [MpPlayRoomEventEnterMagicArea, MpPlayRoomEventLeaveMagicArea] {
        let heard = moves(&mut h, 0, vec![ev(kind, n - 1)]).await;
        assert!(!seen(&heard).iter().any(|e| e.1 == n), "the goal stays");
    }
    let wait = 5000 - (unix_ms() - hidden_at) + 400;
    tokio::time::sleep(Duration::from_millis(wait.max(0) as u64)).await;
    for got in &h.heard().await {
        let e = events(got);
        assert!(
            e.contains(&t(MpPlayRoomEventHidePlatform, 2, 0)),
            "after the wait"
        );
        assert!(
            !e.contains(&t(MpPlayRoomEventHidePlatform, 3, 0)),
            "3 is held"
        );
        assert!(!e.iter().any(|e| e.1 == n), "the goal stays");
    }
}

/// A balloon game.
///
/// Every balloon of the map is in the room at the start. Each bursts once, for whoever burst it
/// (unknown and already burst ones are dropped). The last one ends the game: everyone is ranked
/// by balloons, and bursting them all gives 3 stars.
#[tokio::test]
async fn a_balloon_game_ends_with_the_last_balloon() {
    let mut h = ready_to_start(&["leader", "b", "c"], BALLOONS).await;
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);
    let enter = started(&mut h).await;
    let map = map_of(&enter[0]);
    let n = map.pieces as i32;
    let room = enter[0].room_info.clone().unwrap();
    assert_eq!(
        room.destroy_object.unwrap().remain_object_list,
        (0..n).collect::<Vec<_>>()
    );
    assert_eq!(enter[0].game_mode_info.unwrap().game_mode, 1);
    playing(&mut h, &[0, 1, 2]).await;
    let burst = |id| ev(Ev::MpPlayRoomEventDestroyObject, id);
    let heard = moves(&mut h, 0, vec![burst(0), burst(1), burst(1)]).await;
    for got in &heard {
        assert_eq!(
            events(got),
            [
                t(Ev::MpPlayRoomEventDestroyObject, 0, a),
                t(Ev::MpPlayRoomEventDestroyObject, 1, a)
            ]
        );
    }
    let heard = moves(&mut h, 1, vec![burst(n), burst(-1), burst(0)]).await;
    assert!(
        heard.iter().all(|f| events(f).is_empty()),
        "no such balloon, or burst"
    );
    moves(&mut h, 1, (2..n).map(burst).collect()).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    for got in &h.heard().await {
        let s: pb::MpPlayRoomSettlementNotice = notices(got).remove(0);
        let rank = s.rank.unwrap();
        assert_eq!(rank.star, 3, "all burst");
        let rows: Vec<(u32, u32)> = (rank.destroy_object.iter())
            .map(|r| (r.player_id, r.count))
            .collect();
        assert_eq!(rows, [(b, n as u32 - 2), (a, 2), (c, 0)]);
        assert_eq!(s.gameplay_id, map.gameplay_id);
        assert_eq!(amounts(&s.rewards), [(POINTS, 150)]);
        assert!(s.total_consume_time > 0);
    }
}

/// Two parties in one plaza at the same time: each on a map of its own, and neither hears of the
/// other's start, balloons or results.
#[tokio::test]
async fn two_parties_play_beside_each_other() {
    let names = ["leader", "b", "c", "second", "e", "f"];
    let mut h = hall(&names, true).await;
    let mut maps = vec![];
    for leader in [0, 3] {
        h.create(leader, BALLOONS).await;
        for i in [leader + 1, leader + 2] {
            h.join(i, leader).await;
        }
        h.placed(leader, 100).await;
        let r = h.beacon(leader, pb::MpBeaconAction::CallIn, None).await;
        assert_eq!(r.status, Status::Ok as i32);
        for i in [leader + 1, leader + 2] {
            h.ready(i, leader).await;
        }
        h.quiet().await;
        h.confirm(leader, true).await;
        h.quiet().await;
        let got = h.act(leader, &pb::MpGameStartReq::default()).await;
        assert_eq!(reply::<pb::MpGameStartRsp>(&got).status, Status::Ok as i32);
        let mut heard = h.heard().await;
        heard[leader].splice(0..0, got);
        for (i, got) in heard.iter().enumerate() {
            let enter: Vec<pb::MpRoomEnterNotice> = notices(got);
            let own = (leader..leader + 3).contains(&i);
            assert_eq!(enter.len(), usize::from(own), "player {i}");
            if i == leader {
                maps.push(map_of(&enter[0]));
            }
        }
    }
    assert_ne!(maps[0].gameplay_id, maps[1].gameplay_id, "a map for each");
    playing(&mut h, &[0, 1, 2]).await;
    playing(&mut h, &[3, 4, 5]).await;
    let burst = |id| ev(Ev::MpPlayRoomEventDestroyObject, id);
    let results = |got: &[Frame]| notices::<pb::MpPlayRoomSettlementNotice>(got).len();
    for (party, map) in [0, 3].into_iter().zip(&maps) {
        let own = |i: usize| (party..party + 3).contains(&i);
        let heard = moves(&mut h, party, vec![burst(0)]).await;
        for (i, got) in heard.iter().enumerate() {
            assert_eq!(events(got).len(), usize::from(own(i)), "player {i}");
        }
        let rest = (1..map.pieces as i32).map(burst).collect();
        let mut heard = moves(&mut h, party, rest).await;
        tokio::time::sleep(Duration::from_millis(800)).await;
        for (got, more) in heard.iter_mut().zip(h.heard().await) {
            got.extend(more);
        }
        for (i, got) in heard.iter().enumerate() {
            assert_eq!(results(got), usize::from(own(i)), "player {i}");
        }
    }
}

/// Starting takes the leader, a beacon calling in, and everyone ready, the leader included. A
/// call-in needs the leader to hold the coin.
#[tokio::test]
async fn starting_needs_the_leader_a_call_in_and_everyone_ready() {
    let mut h = hall(&["leader", "b", "c"], true).await;
    use Status as S;
    let start = pb::MpGameStartReq::default();
    h.create(0, PARKOUR).await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        S::MpBeaconNotExist as i32
    );
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(1, &start).await,
        S::MpTeamNotLeader as i32
    );
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        S::MpBeaconCannotStart as i32
    );
    h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        S::MpTeamNotReady as i32
    );
    h.ready(1, 0).await;
    h.ready(2, 0).await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        S::MpTeamNotReady as i32,
        "the leader has not confirmed"
    );
    h.confirm(0, true).await;
    h.quiet().await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        S::Ok as i32
    );
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        S::MpTeamGameStarted as i32
    );

    // A leader whose coins are spent cannot call in.
    let mut h = hall_with(&["poor", "b", "c"], true, |db, p| {
        db.put_counter(p[0].player_id, "game_coin_at", unix_now())
            .unwrap();
    })
    .await;
    h.create(0, PARKOUR).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    let r = h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    assert_eq!(r.status, S::ItemNotEnough as i32);
}

/// Starting needs everyone by the beacon, where they last moved to.
///
/// A member 7.01 m away, the leader 7.01 m away, or a member in another channel makes the start
/// fail with MP_MEMBERS_NOT_AROUND, with only the reply (no coin spent, no one told). Exactly
/// 7 m is near enough. Being ready is checked first.
#[tokio::test]
async fn starting_needs_everyone_by_the_beacon() {
    let mut h = ready_to_start(&["leader", "b", "c"], PARKOUR).await;
    stand(&mut h.cs[2], 100 + REACH + 1).await;
    h.quiet().await;
    start_refused_not_around(&mut h, "a member at 7.01 m").await;
    stand(&mut h.cs[2], 100 + REACH).await;
    stand(&mut h.cs[0], 100 - REACH - 1).await;
    h.quiet().await;
    start_refused_not_around(&mut h, "the leader at 7.01 m").await;
    stand(&mut h.cs[0], 100 - REACH).await;
    h.go_home(1).await;
    h.quiet().await;
    start_refused_not_around(&mut h, "a member in another channel").await;
    h.answer(2, 0, false).await;
    h.quiet().await;
    let start = pb::MpGameStartReq::default();
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        Status::MpTeamNotReady as i32,
        "not ready comes first"
    );
    h.ready(2, 0).await;
    h.visit(1, 0).await;
    stand(&mut h.cs[1], 100).await;
    h.quiet().await;

    let got = h.act(0, &start).await;
    assert_eq!(reply::<pb::MpGameStartRsp>(&got).status, Status::Ok as i32);
    assert_eq!(bag(&got, COIN), Some(5), "one coin, once");
}

/// The leader's start is refused with MP_MEMBERS_NOT_AROUND and nothing but the reply: no coin
/// spent, no one told.
async fn start_refused_not_around(h: &mut Hall, why: &str) {
    let got = h.act(0, &pb::MpGameStartReq::default()).await;
    assert_eq!(names(&got), ["MPGameStartRsp"], "{why}");
    assert_eq!(
        reply::<pb::MpGameStartRsp>(&got).status,
        Status::MpMembersNotAround as i32,
        "{why}"
    );
    let heard = h.heard().await;
    assert!(heard[1..].iter().all(|f| f.is_empty()), "{why}");
}

/// A game starts only with the mode's minimum number of players (3).
///
/// A member gone after the confirm leaves too few: MP_TEAM_MEMBER_NOT_ENOUGH. Before the game,
/// a member's room request is MP_PLAYER_NOT_IN_ROOM (in a party, not in its game).
#[tokio::test]
async fn a_game_needs_the_modes_least_players_and_a_room() {
    let mut h = ready_to_start(&["leader", "b", "c"], PARKOUR).await;
    use Status as S;
    let ready = pb::MpPlayRoomReadyReq { ready: true };
    assert_eq!(
        h.status::<_, pb::MpPlayRoomReadyRsp>(1, &ready).await,
        S::MpPlayerNotInRoom as i32
    );
    h.offline(2).await;
    h.quiet().await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &pb::MpGameStartReq::default())
            .await,
        S::MpTeamMemberNotEnough as i32
    );
}

/// While the game runs, the party's own requests are refused with MP_TEAM_GAME_STARTED, no one
/// can join it, and the room's requests from outside get PlayerNotInMPTeamNotice.
#[tokio::test]
async fn a_game_in_progress_holds_the_party() {
    let mut h = hall(&["leader", "b", "c", "outsider"], true).await;
    call_in(&mut h, 3, PARKOUR).await;
    started(&mut h).await;
    use Status as S;
    let (a, b) = (h.ids[0], h.ids[1]);
    let started = S::MpTeamGameStarted as i32;
    let join = pb::MpTeamJoinReq {
        team_id: a,
        character_id: CHAR,
    };
    assert_eq!(h.status::<_, pb::MpTeamJoinRsp>(3, &join).await, started);
    let quit = pb::MpTeamQuitReq::default();
    assert_eq!(h.status::<_, pb::MpTeamQuitRsp>(1, &quit).await, started);
    let kick = pb::MpTeamKickMemberReq { target_id: b };
    assert_eq!(
        h.status::<_, pb::MpTeamKickMemberRsp>(0, &kick).await,
        started
    );
    let invite = pb::MpTeamInviteReq {
        target_id: h.ids[3],
    };
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite).await,
        started
    );
    let rename = pb::MpTeamRenameReq {
        new_name: "new".into(),
    };
    assert_eq!(
        h.status::<_, pb::MpTeamRenameRsp>(0, &rename).await,
        started
    );
    let mode = pb::MpTeamGameModeChangeReq {
        mode_id: BALLOONS.0,
        sub_mode_id: BALLOONS.1,
    };
    assert_eq!(
        h.status::<_, pb::MpTeamGameModeChangeRsp>(0, &mode).await,
        started
    );
    let swap = pb::MpSwapCharacterReq {
        character_id: SECOND,
    };
    assert_eq!(
        h.status::<_, pb::MpSwapCharacterRsp>(1, &swap).await,
        started
    );
    let dismiss = pb::MpTeamDismissReq::default();
    assert_eq!(
        h.status::<_, pb::MpTeamDismissRsp>(0, &dismiss).await,
        started
    );
    assert_eq!(
        h.beacon(0, pb::MpBeaconAction::Move, None).await.status,
        started
    );
    let ready = h.act(3, &pb::MpPlayRoomReadyReq { ready: true }).await;
    not_in_party(&ready, pb::MpPlayRoomReadyReq::ID, h.cs[3].pkt);
    let exit = h.act(3, &pb::MpPlayRoomExitReq::default()).await;
    not_in_party(&exit, pb::MpPlayRoomExitReq::ID, h.cs[3].pkt);
    let event = h.act(3, &pb::MpPlayRoomEventReq::default()).await;
    not_in_party(&event, pb::MpPlayRoomEventReq::ID, h.cs[3].pkt);
}

/// Leaving a game early.
///
/// The leaver is answered with the party, and the rest are told who left and shown the members.
/// A leaving leader hands the party to the next player, under their id. Leavers get no results
/// and cannot make or join a party until the game ends; then they can. The stars count everyone
/// who began. Leaving after the results changes nothing.
#[tokio::test]
async fn leaving_a_game_early() {
    let mut h = ready_to_start(&["leader", "b", "c", "d"], PARKOUR).await;
    let (a, b, c, d) = (h.ids[0], h.ids[1], h.ids[2], h.ids[3]);
    let enter = started(&mut h).await;
    let n = map_of(&enter[0]).pieces as i32;
    let got = h.act(3, &pb::MpPlayRoomExitReq::default()).await;
    let r: pb::MpPlayRoomExitRsp = reply(&got);
    assert_eq!((r.status, r.team_id), (Status::Ok as i32, a));
    let heard = h.heard().await;
    for got in &heard[..3] {
        let left: pb::MpPlayRoomExitNotice = notices(got).remove(0);
        assert_eq!((left.team_id, left.player_id), (a, d));
        let m: pb::MpTeamMemberNotice = notices(got).remove(0);
        assert_eq!(member_ids(&m.members), sorted(vec![a, b, c]));
    }
    h.go_home(3).await;
    let again = create_req("again", BALLOONS, CHAR);
    assert_eq!(
        h.status::<_, pb::MpTeamCreateRsp>(3, &again).await,
        Status::MpTeamGameStarted as i32,
        "until the game ends"
    );

    let got = h.act(0, &pb::MpPlayRoomExitReq::default()).await;
    assert_eq!(reply::<pb::MpPlayRoomExitRsp>(&got).team_id, a);
    let heard = h.heard().await;
    for got in &heard[1..3] {
        let host: pb::MpRoomAssignHostNotice = notices(got).remove(0);
        assert_eq!(host.room_id, b, "the next player's");
        let left: pb::MpPlayRoomExitNotice = notices(got).remove(0);
        assert_eq!((left.team_id, left.player_id), (b, a));
    }
    let gone = pb::MpTeamInfoReq { team_id: a };
    assert_eq!(
        h.status::<_, pb::MpTeamInfoRsp>(1, &gone).await,
        Status::MpTeamNotExist as i32
    );
    let info: pb::MpTeamInfoRsp = reply(&h.act(1, &pb::MpTeamInfoReq { team_id: b }).await);
    let members = info.team_detail.unwrap().members;
    assert_eq!(members.as_ref().unwrap().leader, b);
    assert_eq!(member_ids(&members), sorted(vec![b, c]));

    playing(&mut h, &[1, 2]).await;
    for i in [1, 2] {
        moves(&mut h, i, vec![ev(Ev::MpPlayRoomEventEnterMagicArea, n)]).await;
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    let heard = h.heard().await;
    for (i, got) in heard.iter().enumerate() {
        let results = notices::<pb::MpPlayRoomSettlementNotice>(got).len();
        assert_eq!(results, usize::from(i == 1 || i == 2), "player {i}");
    }
    let s: pb::MpPlayRoomSettlementNotice = notices(&heard[1]).remove(0);
    assert_eq!(s.rank.unwrap().star, 2, "2 of the 4 who began: 50%");
    h.create(0, PARKOUR).await;
    h.create(3, PARKOUR).await;
    let exit = h.act(1, &pb::MpPlayRoomExitReq::default()).await;
    assert_eq!(reply::<pb::MpPlayRoomExitRsp>(&exit).team_id, b);
    assert!(
        h.heard().await.iter().all(|f| names(f).is_empty()),
        "nothing else"
    );
}

/// Going offline mid-game leaves it as an exit does, and keeps the player out of parties for
/// TeamGameRestrictJoin (MP_IN_CD).
#[tokio::test]
async fn going_offline_mid_game_keeps_the_player_out() {
    let mut h = ready_to_start(&["leader", "b", "c"], PARKOUR).await;
    let c = h.ids[2];
    started(&mut h).await;
    h.offline(2).await;
    let heard = h.heard().await;
    for got in &heard[..2] {
        let left: pb::MpPlayRoomExitNotice = notices(got).remove(0);
        assert_eq!(left.player_id, c);
    }
    h.relogin(2).await;
    h.go_home(2).await;
    let req = create_req("x", PARKOUR, CHAR);
    assert_eq!(
        h.status::<_, pb::MpTeamCreateRsp>(2, &req).await,
        Status::MpInCd as i32
    );
    assert_eq!(game_data().game_hall.restrict_join_s, 300);
}
