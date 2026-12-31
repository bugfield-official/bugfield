use std::collections::HashSet;

use bugfield::config::WorldSettings;
use bugfield::game::session::{Outbox, Outgoing};
use bugfield::game::world::{Join, Known, Member, World, sync, view, within};
use bugfield::gamedata::{ChannelRules, Limits};
use bugfield::proto::{Message, MsgId, pb};
use tokio::sync::mpsc::Receiver;

/// Channel rules scaled down: matchmaking fills to 4, by number up to 5, following up to 6;
/// the stage (scene 1000) 2/3/4, open Mondays 19-24.
fn small_rules() -> ChannelRules {
    ChannelRules {
        normal: Limits {
            fill: 4,
            buffer: 5,
            max: 6,
        },
        stage: Limits {
            fill: 2,
            buffer: 3,
            max: 4,
        },
        stage_days: vec![1],
        max_public: 3,
        ..Default::default()
    }
}

fn world(view: usize) -> World {
    World::new(
        WorldSettings {
            view,
            view_slack: 1,
            view_every: 1,
            ..Default::default()
        },
        small_rules(),
        [Known {
            player_id: 7,
            label: 70,
            name: "a".into(),
        }],
    )
}

fn card(id: u32) -> pb::ScenePlayer {
    pb::ScenePlayer {
        player_id: id,
        team: Some(pb::SceneTeam {
            char1: Some(pb::SceneCharacter {
                char_id: 101001,
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn member(id: u32, x: i32) -> (Member, Receiver<Outgoing>) {
    let (outbox, rx) = Outbox::new();
    (Member::new(outbox, card(id), Some((x, 0, 0)), None), rx)
}

fn drain(rx: &mut Receiver<Outgoing>) -> Vec<Outgoing> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

fn actions(o: &Outgoing) -> Vec<(u32, i32)> {
    assert_eq!(o.msg_id, <pb::ServerSceneSyncDataNotice as MsgId>::ID);
    pb::ServerSceneSyncDataNotice::decode(o.body.as_slice())
        .unwrap()
        .data
        .iter()
        .flat_map(|d| {
            d.server_data
                .iter()
                .map(move |s| (d.player_id, s.action_type))
        })
        .collect()
}

const ENTER: i32 = pb::SceneActionType::Enter as i32;
const LEAVE: i32 = pb::SceneActionType::Leave as i32;

#[test]
fn the_directory_finds_players_by_uid() {
    let w = world(35);
    assert_eq!(w.by_label(70).unwrap().player_id, 7);
    assert!(w.by_label(71).is_none());
}

#[test]
fn view_keeps_the_nearest_with_slack() {
    let others: Vec<(u32, Option<bugfield::store::Vec3>)> =
        (1..=5).map(|i| (i, Some((i as i32 * 10, 0, 0)))).collect();
    let me = Some((0, 0, 0));
    let none = HashSet::new();
    assert_eq!(
        view::choose(me, &none, &others, 2, 1),
        HashSet::from([1, 2])
    );
    // Player 3 is shown and still within the nearest 2 + 1: kept, not swapped for 2.
    let shown = HashSet::from([1, 3]);
    assert_eq!(
        view::choose(me, &shown, &others, 2, 1),
        HashSet::from([1, 3])
    );
    // Player 4 is beyond the slack: replaced by the nearest.
    let shown = HashSet::from([1, 4]);
    assert_eq!(
        view::choose(me, &shown, &others, 2, 1),
        HashSet::from([1, 2])
    );
    // Few enough: everyone, unknown positions included.
    let few = [(8, None), (9, Some((5, 0, 5)))];
    assert_eq!(view::choose(None, &none, &few, 2, 1), HashSet::from([8, 9]));
}

/// The view ranks by ground distance (height left out), unknown positions last, and stays
/// right at the far ends of the map, where a difference overflows an i32 and its square an
/// i64: the whole width away must not wrap round to "next door".
#[test]
fn view_ranks_the_far_ends_of_the_map() {
    let me = Some((i32::MAX, 0, 0));
    let others = [
        (1, Some((i32::MIN, 0, 0))),        // The whole width away
        (2, Some((i32::MAX - 10, 0, 0))),   // 10 away
        (3, Some((i32::MAX, 0, i32::MIN))), // Half the width away, on the other axis
        (4, None),
        (5, Some((i32::MAX, i32::MIN, 0))), // Straight below: no ground distance
    ];
    let none = HashSet::new();
    let nearest = |max| view::choose(me, &none, &others, max, 0);
    assert_eq!(nearest(1), HashSet::from([5]));
    assert_eq!(nearest(2), HashSet::from([5, 2]));
    assert_eq!(nearest(3), HashSet::from([5, 2, 3]));
    assert_eq!(nearest(4), HashSet::from([5, 2, 3, 1]));
}

#[test]
fn within_is_a_straight_line_reach_at_any_coordinates() {
    let o = (0, 0, 0);
    assert!(within(o, (300, 400, 0), 500), "exactly at reach");
    assert!(within((300, 400, 0), o, 500), "either way round");
    assert!(!within(o, (300, 400, 1), 500), "just past it");
    assert!(!within(o, (300, 400, 0), 499));
    assert!(!within(o, (0, 501, 0), 500), "height counts");
    assert!(within(o, o, 0), "the same spot, no reach");

    // The far ends: an i32 difference wraps MAX - MIN round to -1, one step away.
    assert!(!within((i32::MAX, 0, 0), (i32::MIN, 0, 0), 1000));
    let (low, high) = (
        (i32::MIN, i32::MIN, i32::MIN),
        (i32::MAX, i32::MAX, i32::MAX),
    );
    // Corner to corner is about 7.4e9, past 2^32 - 1; its square is past what an i64 holds.
    assert!(!within(low, high, i64::from(u32::MAX)));
    assert!(within(low, high, 7_500_000_000));
    assert!(
        within(low, high, i64::MAX),
        "the largest reach squared fits"
    );
}

#[test]
fn records_are_relayed_unchanged() {
    let rec = pb::PlayerRecorderData {
        ping: 101,
        char_recorder_data_lst: vec![pb::CharacterRecorderData {
            char_id: 301003,
            pos: Some(pb::Vector3 {
                x: 2382,
                y: 52,
                z: 946,
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    let body = pb::PlayerSceneRecordReq {
        data: Some(rec.clone()),
    }
    .encode_to_vec();
    let records = sync::records(&body).unwrap();
    let mut notice = sync::notice_head();
    notice.extend(sync::entry(42, &records));
    let n = pb::PlayerSceneSyncDataNotice::decode(notice.as_slice()).unwrap();
    assert_eq!(n.status, bugfield::proto::Status::Ok as i32);
    assert_eq!(n.data.len(), 1);
    assert_eq!(
        (n.data[0].player_id, n.data[0].data.clone()),
        (42, vec![rec.clone()])
    );
    let (p, _) = sync::position(&rec).unwrap();
    assert_eq!((p.x, p.z), (2382, 946));
    assert!(
        sync::records(&[0x0a, 0x05, 1]).is_none(),
        "a cut-off body is refused"
    );
}

#[test]
fn entering_leaving_and_moving() {
    let mut w = world(35);
    let (a, mut ra) = member(1, 0);
    let (b, mut rb) = member(2, 10);
    assert!(w.join(1, (1, 1), a).is_empty());
    let shown = w.join(2, (1, 1), b);
    assert_eq!(shown.iter().map(|p| p.player_id).collect::<Vec<_>>(), [1]);
    let pos = shown[0]
        .team
        .as_ref()
        .unwrap()
        .char1
        .as_ref()
        .unwrap()
        .pos
        .unwrap();
    assert_eq!(pos.x, 0, "the card says where the player stands");
    // 1 already there sees 2 arrive.
    assert_eq!(actions(&drain(&mut ra)[0]), [(2, ENTER)]);
    assert!(drain(&mut rb).is_empty());

    // 2 moves: the next round gives it to both, its own included; nothing moved: no notice.
    let body = pb::PlayerSceneRecordReq {
        data: Some(pb::PlayerRecorderData {
            ping: 5,
            ..Default::default()
        }),
    }
    .encode_to_vec();
    w.record(
        2,
        &sync::records(&body).unwrap(),
        Some(((11, 0, 0), (0, 0, 0))),
    );
    w.round();
    for rx in [&mut ra, &mut rb] {
        let got = drain(rx);
        assert_eq!(got.len(), 1);
        let n = pb::PlayerSceneSyncDataNotice::decode(got[0].body.as_slice()).unwrap();
        assert_eq!(n.data.iter().map(|d| d.player_id).collect::<Vec<_>>(), [2]);
    }
    w.round();
    assert!(drain(&mut ra).is_empty());
    assert_eq!(w.member(2).unwrap().pos, Some((11, 0, 0)));

    // A visible change goes to the player and to those who see them.
    w.update(
        2,
        card(2),
        vec![pb::SceneServerData {
            action_type: pb::SceneActionType::UpdateTeam as i32,
            ..Default::default()
        }],
    );
    assert_eq!(drain(&mut ra).len(), 1);
    assert_eq!(drain(&mut rb).len(), 1);

    // 2 goes to another channel: 1 sees it leave.
    let (b2, _rb2) = member(2, 0);
    w.join(2, (2, 1), b2);
    assert_eq!(actions(&drain(&mut ra)[0]), [(2, LEAVE)]);
    assert_eq!(w.population((1, 1)), 1);
    assert_eq!(w.leave(2), Some((2, 1)));
    assert_eq!(w.population((2, 1)), 0);
}

#[test]
fn channels_fill_in_order() {
    let mut w = world(35);
    let mut rx = Vec::new();
    for id in 1..=5 {
        let (m, r) = member(id, 0);
        let key = (1, w.open_channel(id, 1).unwrap());
        w.join(id, key, m);
        rx.push(r);
    }
    assert_eq!(
        w.population((1, 1)),
        4,
        "matchmaking fills channel 1 to four (fill)"
    );
    assert_eq!(w.location(5), Some((1, 2)), "the fifth goes to channel 2");
    assert!(!w.has_room(9, (1, 1), Join::Match));
    assert!(w.has_room(9, (1, 1), Join::Number), "by number: up to 5");
    assert!(w.has_room(1, (1, 1), Join::Match), "being there is room");
    let (m, _r6) = member(6, 0);
    w.join(6, (1, 1), m);
    assert!(!w.has_room(9, (1, 1), Join::Number), "5 is the buffer");
    assert!(w.has_room(9, (1, 1), Join::Follow), "following: up to 6");
    w.leave(2);
    assert_eq!(
        w.open_channel(9, 1),
        Some(2),
        "channel 1 (4 left) is at its fill; channel 2 has room"
    );
    assert_eq!(
        w.open_channel(1, 1),
        Some(1),
        "a player in a channel at its fill keeps it"
    );
    w.leave(3);
    assert_eq!(
        w.open_channel(9, 1),
        Some(1),
        "a free place in channel 1 is taken first"
    );
    // Public channels run out at max_public (3): 3 channels of 4.
    for id in 10..22 {
        if let Some(c) = w.open_channel(id, 7) {
            let (m, _r) = member(id, 0);
            w.join(id, (7, c), m);
        }
    }
    assert_eq!(w.open_channel(99, 7), None);
    assert!(w.is_public(3) && !w.is_public(4) && !w.is_public(0));
}

#[test]
fn the_stage_has_its_own_limits_and_hours() {
    let r = small_rules();
    assert_eq!(r.limits(1000).fill, 2);
    assert_eq!(r.limits(1).fill, 4);
    // 2026-11-23 was a Monday; server time UTC+8.
    let monday =
        |h: i64| bugfield::gamedata::shop::days_from_civil(2026, 11, 23) * 86400 + h * 3600 - 28800;
    assert!(!r.stage_open(monday(18), 28800));
    assert!(r.stage_open(monday(19), 28800));
    assert!(r.stage_open(monday(23), 28800));
    assert!(!r.stage_open(monday(24), 28800), "Tuesday 0:00");
    // The shipped rules: every day 19-24.
    let d = ChannelRules::default();
    assert!(d.stage_open(monday(24 + 20), 28800));
    assert_eq!((d.normal.fill, d.normal.buffer, d.normal.max), (30, 50, 70));
}

#[test]
fn a_crowd_shows_the_nearest_without_flicker() {
    let mut w = World::new(
        WorldSettings {
            view: 2,
            view_slack: 1,
            view_every: 1,
            ..Default::default()
        },
        ChannelRules::default(),
        [],
    );
    let (m, mut r1) = member(1, 0);
    w.join(1, (1, 1), m);
    let mut keep = Vec::new();
    for (id, x) in [(2, 100), (4, 5), (3, 120), (5, 150)] {
        let (m, r) = member(id, x);
        w.join(id, (1, 1), m);
        keep.push(r);
    }
    assert_eq!(
        w.view_of(1),
        HashSet::from([2, 4]),
        "1 had room for the first two"
    );
    assert_eq!(
        w.view_of(3),
        HashSet::from([2, 4]),
        "3 arrives seeing its two nearest"
    );
    drain(&mut r1);
    w.round(); // view_every 1: views are worked out again
    assert_eq!(
        w.view_of(1),
        HashSet::from([2, 4]),
        "already the nearest: no change"
    );
    assert!(drain(&mut r1).is_empty());
    // 2 walks far away, beyond the nearest 2 + 1 (4, 3, 5): replaced by 3.
    w.record(2, &[], Some(((1000, 0, 0), (0, 0, 0))));
    w.round();
    assert_eq!(w.view_of(1), HashSet::from([4, 3]));
    let got: Vec<(u32, i32)> = drain(&mut r1).iter().flat_map(actions).collect();
    assert_eq!(got, [(2, LEAVE), (3, ENTER)]);
    // 3 steps back behind 5, still within the nearest 2 + 1: it stays shown (no flicker).
    w.record(3, &[], Some(((160, 0, 0), (0, 0, 0))));
    w.round();
    assert_eq!(w.view_of(1), HashSet::from([4, 3]));
    assert!(drain(&mut r1).is_empty());
}

#[test]
fn a_client_that_stops_reading_is_reported() {
    let mut w = world(35);
    let (a, ra) = member(1, 0);
    w.join(1, (1, 1), a);
    drop(ra); // The connection is gone
    let (b, _rb) = member(2, 0);
    w.join(2, (1, 1), b);
    assert_eq!(w.take_broken(), [1]);
    assert!(w.take_broken().is_empty());
}

fn fires_out(o: &[Outgoing]) -> Vec<u32> {
    (o.iter())
        .filter(|m| m.msg_id == <pb::RemoveCampFireNotice as MsgId>::ID)
        .flat_map(|m| {
            pb::RemoveCampFireNotice::decode(m.body.as_slice())
                .unwrap()
                .camp_fire_id
        })
        .collect()
}

/// Campfires (game::campfires): each out when its time is up, all of a player's when they leave;
/// everyone in the channel is told.
#[test]
fn campfires_go_out_in_time_and_with_their_player() {
    let mut w = world(35);
    let (a, _ra) = member(1, 0);
    let (b, mut rb) = member(2, 0);
    w.join(1, (1, 40), a);
    w.join(2, (1, 40), b);
    drain(&mut rb);
    let at = |x| pb::CampFire {
        pos: Some(pb::Vector3 {
            x,
            ..Default::default()
        }),
        action_id: 1050,
        ..Default::default()
    };
    let first = w.light(1, at(0), 1_000).unwrap();
    assert_eq!((first.id, first.player_id), (1, 1));
    for player in [1, 2] {
        assert!(w.fire_near(player, (600, 0, 0), 600), "6 m away");
        assert!(!w.fire_near(player, (601, 0, 0), 600));
    }
    let second = w.light(1, at(1_000), 1_010).unwrap();
    let third = w.light(1, at(2_000), 1_020).unwrap();
    let other = w.light(2, at(5_000), 1_030).unwrap();
    assert_eq!(w.fires((1, 40)), [first, second, third, other]);

    w.burn_out(999);
    assert!(drain(&mut rb).is_empty(), "nothing out yet");
    w.burn_out(1_000);
    assert_eq!(fires_out(&drain(&mut rb)), [first.id]);
    assert_eq!(w.fires((1, 40)), [second, third, other]);
    w.leave(1);
    assert_eq!(fires_out(&drain(&mut rb)), [second.id, third.id]);
    assert_eq!(w.fires((1, 40)), [other]);
}

/// The kept status is on the card of those a newcomer is shown, until one of its kind is
/// removed or the player comes anew; the newest is the one kept.
#[test]
fn a_kept_status_is_on_the_card() {
    let status = |id, value1| pb::ScenePlayerActionStatus {
        id,
        value1,
        ..Default::default()
    };
    let mut w = world(10);
    let (m, _rx) = member(1, 0);
    w.join(1, (1, 1), m);
    let mut next = 2;
    let mut shown = |w: &mut World| {
        let (m, _rx) = member(next, 0);
        let first = w.join(next, (1, 1), m)[0].status;
        next += 1;
        first
    };
    assert_eq!(shown(&mut w), None);
    w.keep(1, status(7001, 40));
    w.keep(1, status(5002, 2031));
    assert_eq!(shown(&mut w), Some(status(5002, 2031)));
    w.end_kept(1, 7001);
    assert_eq!(shown(&mut w), Some(status(5002, 2031)), "of another kind");
    w.update(1, card(1), vec![]);
    assert_eq!(
        shown(&mut w),
        Some(status(5002, 2031)),
        "a new look keeps it"
    );
    w.end_kept(1, 5002);
    assert_eq!(shown(&mut w), None);
    w.keep(1, status(5002, 2039));
    let (m, _rx) = member(1, 0);
    w.join(1, (1, 1), m);
    assert_eq!(shown(&mut w), None, "come anew");
    w.keep(99, status(5002, 1)); // In no channel: nothing to keep it for
    w.end_kept(99, 5002);
}

/// A plaza channel keeps its owner's lock and an offline owner's stored plaza while anyone is
/// in it (game::scene, game::hot); both go with the channel, and the copy when the owner comes
/// online.
#[test]
fn a_plaza_keeps_its_lock_and_copy_while_anyone_is_there() {
    let plaza = (bugfield::gamedata::PLAZA, 7);
    let mut w = world(10);
    let open = pb::GardenBaseInfo {
        is_open: true,
        ..Default::default()
    };
    w.set_plaza_lock(plaza, open.clone());
    w.keep_plaza_copy(plaza, vec![1, 2, 3]);
    assert_eq!(
        (w.plaza_lock(plaza), w.plaza_copy(plaza)),
        (None, None),
        "nobody there: nothing kept"
    );
    let (a, _ra) = member(1, 0);
    let (b, _rb) = member(2, 0);
    w.join(1, plaza, a);
    w.join(2, plaza, b);
    w.set_plaza_lock(plaza, open.clone());
    w.keep_plaza_copy(plaza, vec![1, 2, 3]);
    assert_eq!(w.plaza_lock(plaza), Some(&open));
    assert_eq!(w.plaza_copy(plaza), Some(&[1u8, 2, 3][..]));
    assert_eq!(w.occupied(plaza.0).collect::<Vec<_>>(), [(7, 2)]);
    w.drop_plaza_copy(7);
    assert_eq!(w.plaza_copy(plaza), None, "the owner came online");
    assert_eq!(w.plaza_lock(plaza), Some(&open), "the lock stays");
    w.keep_plaza_copy(plaza, vec![4]);
    w.leave(1);
    assert_eq!(
        w.plaza_copy(plaza),
        Some(&[4u8][..]),
        "one visitor still there"
    );
    w.leave(2);
    assert_eq!(
        (w.plaza_lock(plaza), w.plaza_copy(plaza)),
        (None, None),
        "the last one left"
    );
    assert_eq!(w.occupied(plaza.0).count(), 0);
}
