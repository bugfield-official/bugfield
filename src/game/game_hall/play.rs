//! Playing: the game a party starts at its beacon, from the leader's start to the results.
//! The rules and where they come from are in game_hall/mod.rs.

use super::room::{self, Course, Phase, Room};
use super::{
    Ctx, HandlerResult, away_from_beacon, beacon_notice, gone_from_channel, members_changed,
    not_in_party, party_of, party_of_mut, refuse, sub_mode, tell, tell_party,
};
use crate::game::periods::{Period, PeriodCount};
use crate::game::watch_step::{self, Round};
use crate::game::{Game, game_coins, inventory};
use crate::log::{unix_ms, unix_now};
use crate::proto::Status;
use crate::proto::pb::{self, MpPlayRoomEventType as Ev};
use crate::store::Vec3;
use crate::{ensure, log};

/// Game Points per star the team earned.
const POINTS_PER_STAR: i64 = 50;
/// The Game Points games paid this week (GameCredits_WeekMax caps them).
const WEEK_POINTS: PeriodCount = PeriodCount {
    count: "game_points_week",
    since: "game_points_week_at",
    every: Period::Week,
};
/// Whether today's first-game bonus (GameCredits_DayBonus) was paid.
const DAY_BONUS: PeriodCount = PeriodCount {
    count: "game_points_bonus",
    since: "game_points_bonus_day",
    every: Period::Day,
};

/// MPGameStartReq: the leader starts the game once everyone is ready and at the beacon.
pub fn start(ctx: &mut Ctx, _req: pb::MpGameStartReq) -> HandlerResult {
    let me = ctx.player.id();
    let Some(party) = (ctx.world.halls.of(me)).filter(|p| p.beacon.is_some() || p.playing()) else {
        return refuse(Status::MpBeaconNotExist, "no beacon"); // Outside a party too
    };
    ensure!(
        party.leader == me,
        Status::MpTeamNotLeader,
        "not the leader"
    );
    ensure!(
        !party.playing(),
        Status::MpTeamGameStarted,
        "playing already"
    );
    ensure!(
        party.calling_in(),
        Status::MpBeaconCannotStart,
        "the beacon is not calling in"
    );
    ensure!(
        party.has_enough(),
        Status::MpTeamMemberNotEnough,
        "{} members, the mode needs {}",
        party.members.len(),
        party.min_members
    );
    ensure!(
        party.can_start(),
        Status::MpTeamNotReady,
        "not everyone is ready"
    );
    let away = away_from_beacon(ctx, party);
    ensure!(
        away.is_empty(),
        Status::MpMembersNotAround,
        "away from the beacon: {away:?}"
    );
    let team_id = party.id;
    let sub = sub_mode(
        ctx,
        party.mode_id,
        party.sub_mode_id,
        Status::MpCannotChangeMode,
    )?;
    let players = party.ids();
    game_coins::refill(ctx);
    if let Some(cost) = sub.cost {
        inventory::spend(ctx, &[cost])?;
        inventory::flush(ctx); // The coin's PackNotice goes before the reply
    }
    let free = room::maps_left(&sub.maps, &maps_beside(ctx, team_id));
    let free = room::clearest(free, |map| furniture_near(ctx, map));
    let gameplay_id = free[rand::random_range(0..free.len())];
    let map = (ctx.data().game_hall.map(gameplay_id).cloned()).expect("checked at load");
    let mut room = Room::new(map, sub.play_mode, players, unix_ms());
    room.started_by = me;
    let enter = pb::MpRoomEnterNotice {
        status: Status::Ok as i32,
        room_info: Some(room.info()),
        game_mode_info: Some(pb::MpGameModeInfo {
            gameplay_id,
            ..party_of(ctx, team_id).mode_info()
        }),
    };
    let party = party_of_mut(ctx, team_id);
    party.room = Some(room);
    let beacon = party.beacon.take();
    ctx.reply(&pb::MpGameStartRsp {
        status: Status::Ok as i32,
        team_id,
    });
    tell_party(ctx, team_id, &enter, None);
    tell_party(ctx, team_id, &beacon_notice(team_id, None), None);
    if let Some(b) = beacon {
        gone_from_channel(ctx, me, &b);
    }
    log!(
        ctx.shared.log,
        "game-hall-start",
        party = team_id,
        map = gameplay_id
    );
    Ok(())
}

/// The maps other parties play in this party's channel. Everyone there sees each other, but only
/// the course of their own party: on the same map two parties would run through one another.
fn maps_beside(ctx: &Ctx, team_id: u32) -> Vec<u32> {
    let halls = &ctx.world.halls;
    let here = ctx.world.location(ctx.player.id());
    (halls.playing().into_iter())
        .filter(|&id| id != team_id)
        .filter_map(|id| halls.get(id))
        .filter(|p| p.ids().iter().any(|&m| ctx.world.location(m) == here))
        .filter_map(|p| p.room.as_ref().map(|r| r.map.gameplay_id))
        .collect()
}

/// How many pieces of furniture in this plaza may be in the way of a map's floor.
fn furniture_near(ctx: &Ctx, map: u32) -> usize {
    let floor = ctx.data().game_hall.map(map).and_then(|m| m.floor);
    let pieces = ctx.world.pieces_beside(ctx.player.id());
    floor.map_or(0, |f| pieces.filter(|p| f.is_near(p.at)).count())
}

/// Whether the leader holds what starting costs (the call-in checks it: "Not enough {0} ({1}
/// required) to summon").
pub(super) fn can_pay(ctx: &mut Ctx, mode_id: u32, sub_mode_id: u32) -> HandlerResult {
    let sub = sub_mode(ctx, mode_id, sub_mode_id, Status::MpCannotChangeMode)?;
    let Some((item, n)) = sub.cost else {
        return Ok(());
    };
    game_coins::refill(ctx);
    let have = ctx.player.count(item);
    ensure!(
        have >= n,
        Status::ItemNotEnough,
        "item {item}: has {have}, needs {n}"
    );
    Ok(())
}

/// MPPlayRoomReadyReq{ready}: the player has the map loaded; once all have (or after
/// TeamPlayReadyTimeout), the countdown starts.
pub fn room_ready(ctx: &mut Ctx, req: pb::MpPlayRoomReadyReq) -> HandlerResult {
    let me = ctx.player.id();
    if ctx.world.halls.of(me).is_none() {
        return not_in_party::<pb::MpPlayRoomReadyReq>(ctx);
    }
    let Some(team_id) = in_room(ctx) else {
        return refuse(Status::MpPlayerNotInRoom, "in a party, not in its room");
    };
    let room = room_mut(ctx, team_id);
    if room.phase == Phase::Loading {
        if req.ready {
            room.ready.insert(me);
        } else {
            room.ready.remove(&me);
        }
    }
    ctx.reply(&pb::MpPlayRoomReadyRsp {
        status: Status::Ok as i32,
    });
    let hall = &ctx.shared.data.game_hall;
    let (events, _) = ctx.world.halls.room_mut(team_id).tick(hall, unix_ms());
    tell_room(ctx, team_id, events);
    Ok(())
}

/// MPPlayRoomEventReq{events}: what the player did in the game; it is never answered. Every
/// course event is shown to the room (LeavePlatform and DestroyObject name the player), with
/// what it caused: platforms shown or hiding, or a finish.
pub fn room_event(ctx: &mut Ctx, req: pb::MpPlayRoomEventReq) -> HandlerResult {
    let me = ctx.player.id();
    let Some(team_id) = in_room(ctx) else {
        return not_in_party::<pb::MpPlayRoomEventReq>(ctx);
    };
    let (now, delay) = (unix_ms(), ctx.data().game_hall.finish_delay_ms);
    let room = ctx.world.halls.room_mut(team_id);
    let Some(started) = room.started_ms().filter(|_| room.playing()) else {
        return Ok(()); // Before the start or after the end: nothing happens
    };
    let mut out = vec![];
    for e in &req.events {
        let kind = Ev::try_from(e.event_type).unwrap_or(Ev::MpPlayRoomEventNone);
        match (&mut room.course, kind) {
            (
                Course::Platforms(p),
                Ev::MpPlayRoomEventEnterPlatform
                | Ev::MpPlayRoomEventLeavePlatform
                | Ev::MpPlayRoomEventEnterMagicArea
                | Ev::MpPlayRoomEventLeaveMagicArea,
            ) => {
                let Ok(id) = u32::try_from(e.id) else {
                    continue;
                };
                let Some(caused) = p.moved(me, kind, id, now) else {
                    continue;
                };
                let mut shown = room::event(kind, e.id);
                if kind == Ev::MpPlayRoomEventLeavePlatform {
                    shown.player_id = me;
                }
                out.push(shown);
                out.extend(caused);
                if let Some(time) = p.finish(me, kind, id, now - started) {
                    out.push(pb::MpPlayRoomEvent {
                        event_type: Ev::MpPlayRoomEventGameFinish as i32,
                        time,
                        player_id: me,
                        ..Default::default()
                    });
                }
            }
            (Course::Balloons(b), Ev::MpPlayRoomEventDestroyObject) => {
                if b.burst(me, e.id) {
                    out.push(pb::MpPlayRoomEvent {
                        player_id: me,
                        ..room::event(kind, e.id)
                    });
                }
            }
            _ => {}
        }
    }
    if room.all_done() {
        // The last finisher's GameFinish says the game is over (play_mode 1).
        if let Some(last) =
            (out.iter_mut()).rfind(|e| e.event_type == Ev::MpPlayRoomEventGameFinish as i32)
        {
            last.play_mode = 1;
        }
        room.phase = Phase::Ending {
            started_ms: started,
            settle_ms: now + delay,
        };
    }
    tell_room(ctx, team_id, out);
    Ok(())
}

/// CollapseFailReq: the player fell off the collapsing floor.
pub fn collapse_fail(ctx: &mut Ctx, _req: pb::CollapseFailReq) -> HandlerResult {
    let me = ctx.player.id();
    if ctx.world.halls.of(me).is_none() {
        return not_in_party::<pb::CollapseFailReq>(ctx);
    }
    let on_floor = |id: &u32| (party_of(ctx, *id).room.as_ref()).is_some_and(Room::collapsing);
    let Some(team_id) = in_room(ctx).filter(on_floor) else {
        return refuse(Status::MpPlayerNotInRoom, "on no collapsing floor");
    };
    ctx.reply(&pb::CollapseFailRsp {
        status: Status::Ok as i32,
    });
    if room_mut(ctx, team_id).fell(me, unix_ms()) {
        tell_out(ctx, team_id, me);
    }
    Ok(())
}

/// The player is at `at`: off a collapsing floor they are out.
pub fn moved(ctx: &mut Ctx, at: Vec3) {
    let me = ctx.player.id();
    if let Some(team_id) = in_room(ctx)
        && room_mut(ctx, team_id).seen(me, at, unix_ms())
    {
        tell_out(ctx, team_id, me);
    }
}

/// CollapseFailNotice to the room: the player is out.
fn tell_out(ctx: &mut Ctx, team_id: u32, player: u32) {
    let players = room_mut(ctx, team_id).players.clone();
    tell(ctx, players, &out_notice(player));
}

fn out_notice(player: u32) -> pb::CollapseFailNotice {
    pb::CollapseFailNotice {
        status: Status::Ok as i32,
        player_id: player.into(),
    }
}

/// MPPlayRoomExitReq: leaving the game (and its party) before the end forfeits the rewards and
/// keeps the player out of parties until the game ends. After the results it is only answered.
pub fn room_exit(ctx: &mut Ctx, _req: pb::MpPlayRoomExitReq) -> HandlerResult {
    let me = ctx.player.id();
    let Some(party) = ctx.world.halls.of(me) else {
        return not_in_party::<pb::MpPlayRoomExitReq>(ctx);
    };
    let (team_id, playing) = (party.id, party.playing());
    ctx.reply(&pb::MpPlayRoomExitRsp {
        status: Status::Ok as i32,
        team_id,
    });
    if playing {
        leave_game(ctx, team_id, false);
    }
    Ok(())
}

/// MPPlayRoomRewardInfoReq: the Game Points still to be won this week, and today's bonus.
pub fn reward_info(ctx: &mut Ctx, _req: pb::MpPlayRoomRewardInfoReq) -> HandlerResult {
    let Some(c) = ctx.data().game_hall.credits.clone() else {
        return refuse(Status::ModuleClose, "no GameCredits in the tables");
    };
    let week = (c.week_max - WEEK_POINTS.get(ctx)).max(0) as u32;
    let bonus = if DAY_BONUS.get(ctx) == 0 {
        c.day_bonus
    } else {
        0
    };
    ctx.reply(&pb::MpPlayRoomRewardInfoRsp {
        status: Status::Ok as i32,
        // GameCredits_DayMax is 0 (no daily cap of its own): the day allows what the week has left.
        score_day_remain: week,
        score_week_remain: week,
        extra_bonus_day_remain: bonus as u32,
        ..Default::default()
    });
    Ok(())
}

/// The player leaves the game of `team_id` early, and its party with it. When they went offline
/// (rather than exiting) they are also kept out of parties for TeamGameRestrictJoin. A leaving
/// leader hands the room to the next player (MPRoomAssignHostNotice: the party is now theirs,
/// under their id).
pub(super) fn leave_game(ctx: &mut Ctx, team_id: u32, offline: bool) {
    let me = ctx.player.id();
    let now = unix_ms();
    let restrict = ctx.data().game_hall.restrict_join_s;
    let room = ctx.world.halls.room_mut(team_id);
    let over = matches!(room.phase, Phase::Ending { .. });
    room.players.retain(|p| *p != me);
    room.ready.remove(&me);
    let events = match &mut room.course {
        Course::Platforms(p) => p.left(me, now),
        Course::Balloons(_) | Course::Collapse(_) => vec![],
    };
    if let Some(started) = room
        .started_ms()
        .filter(|_| room.playing() && room.all_done())
    {
        room.phase = Phase::Ending {
            started_ms: started,
            settle_ms: now,
        };
    }
    let was_leader = party_of(ctx, team_id).leader == me;
    ctx.world.halls.remove(team_id, me);
    if !over {
        let until = offline.then(|| unix_now() + restrict);
        ctx.world.halls.left_game(me, team_id, until);
    }
    let Some(next) = party_of(ctx, team_id).members.first().map(|m| m.player_id) else {
        ctx.world.halls.dismiss(team_id); // No one is left to tell
        log!(ctx.shared.log, "game-hall-empty", party = team_id);
        return;
    };
    let team_id = if was_leader {
        ctx.world.halls.rekey(team_id, next);
        party_of_mut(ctx, next).leader = next;
        let host = pb::MpRoomAssignHostNotice {
            status: Status::Ok as i32,
            room_id: next,
        };
        tell_party(ctx, next, &host, None);
        next
    } else {
        team_id
    };
    let exit = pb::MpPlayRoomExitNotice {
        status: Status::Ok as i32,
        team_id,
        player_id: me,
    };
    tell_party(ctx, team_id, &exit, None);
    members_changed(ctx, team_id, None);
    tell_room(ctx, team_id, events);
}

/// Handles the rooms whose clock brought something due: GameReady after the wait for players,
/// GameStart after the countdown, platforms going, players standing beside a collapsing floor as
/// the play begins, the time limit, the results.
pub fn due(game: &mut Game) {
    let now = unix_ms();
    let data = game.shared.data.clone();
    for team_id in game.world.halls.playing() {
        beside_the_floor(game, team_id, now);
        let room = game.world.halls.room_mut(team_id);
        let (events, settle) = room.tick(&data.game_hall, now);
        if !events.is_empty() {
            let notice = room_notice(events);
            for id in room.players.clone() {
                game.world.tell(id, &notice);
            }
        }
        if settle {
            results(game, team_id, now);
        }
    }
}

/// Puts out who is off a collapsing floor without having moved (`moved` sees the others).
fn beside_the_floor(game: &mut Game, team_id: u32, now: i64) {
    let room = game.world.halls.room_mut(team_id);
    if !room.collapsing() {
        return;
    }
    let players = room.players.clone();
    for &player in &players {
        let Some(at) = game.world.member(player).and_then(|m| m.pos) else {
            continue;
        };
        if game.world.halls.room_mut(team_id).seen(player, at, now) {
            for &id in &players {
                game.world.tell(id, &out_notice(player));
            }
        }
    }
}

/// The results: each player still in the room is shown the ranking and paid; the party goes on.
fn results(game: &mut Game, team_id: u32, now: i64) {
    let Some(room) = (game.world.halls.get_mut(team_id)).and_then(|p| p.room.take()) else {
        return;
    };
    game.world.halls.game_over(team_id);
    let delay = game.shared.data.game_hall.finish_delay_ms;
    let started = room.started_ms().unwrap_or(now);
    let total_consume_time = match &room.course {
        Course::Platforms(p) if room.all_done() && !p.finishes.is_empty() => {
            p.finishes.iter().map(|f| f.1).max().unwrap_or(0) + delay
        }
        _ => now - started,
    };
    let rank = room.rank();
    let stars = rank.star;
    let round = room.falls().map(|(fell, ended)| Round {
        map: room.map.gameplay_id,
        stars: stars as u32,
        leader: room.started_by,
        players: room.players.clone(),
        fell: fell.clone(),
        ended,
    });
    for &player in &room.players {
        let Some(sid) = game.session_of(player) else {
            continue;
        };
        game.with_ctx(sid, None, |ctx| {
            ctx.request = "MPPlayRoomSettlement";
            let (rewards, extra_rewards) = pay(ctx, stars);
            if let Some(r) = &round {
                watch_step::round(ctx, r);
            }
            ctx.notify(&pb::MpPlayRoomSettlementNotice {
                status: Status::Ok as i32,
                rank: Some(rank.clone()),
                gameplay_id: room.map.gameplay_id,
                play_mode: 0,
                rewards,
                extra_rewards,
                total_consume_time,
            });
        });
    }
    log!(
        game.shared.log,
        "game-hall-results",
        party = team_id,
        map = room.map.gameplay_id,
        stars = stars,
        players = room.players.len()
    );
}

/// A player's Game Points for a game of `stars`: POINTS_PER_STAR each, up to what the week
/// allows, and today's first-game bonus. Returns (rewards, extra rewards).
fn pay(ctx: &mut Ctx, stars: i32) -> (Vec<pb::ItemDetail>, Vec<pb::ItemDetail>) {
    let Some(c) = ctx.data().game_hall.credits.clone() else {
        return (vec![], vec![]);
    };
    let week_left = (c.week_max - WEEK_POINTS.get(ctx)).max(0);
    let points = (i64::from(stars.max(0)) * POINTS_PER_STAR).min(week_left);
    let rewards = give(ctx, c.item, points);
    if !rewards.is_empty() {
        WEEK_POINTS.add(ctx, points);
    }
    let bonus = if DAY_BONUS.get(ctx) == 0 {
        c.day_bonus
    } else {
        0
    };
    let extra = give(ctx, c.item, bonus);
    if !extra.is_empty() {
        DAY_BONUS.add(ctx, 1);
    }
    (rewards, extra)
}

/// `n` of `item` into the bag, for the results (nothing when n is 0; a failure is logged).
fn give(ctx: &mut Ctx, item: u32, n: i64) -> Vec<pb::ItemDetail> {
    if n <= 0 {
        return vec![];
    }
    inventory::grant(ctx, &[(item, n)]).unwrap_or_else(|r| {
        log!(
            ctx.shared.log,
            "game-hall-pay-error",
            player = ctx.player.id(),
            why = r.why
        );
        vec![]
    })
}

/// The party the player plays in, if it is playing and they are in its room.
fn in_room(ctx: &Ctx) -> Option<u32> {
    let me = ctx.player.id();
    let party = ctx.world.halls.of(me)?;
    let room = party.room.as_ref()?;
    room.players.contains(&me).then_some(party.id)
}

fn room_mut<'a>(ctx: &'a mut Ctx, team_id: u32) -> &'a mut Room {
    ctx.world.halls.room_mut(team_id)
}

fn room_notice(events: Vec<pb::MpPlayRoomEvent>) -> pb::MpPlayRoomEventNotice {
    pb::MpPlayRoomEventNotice {
        status: Status::Ok as i32,
        events,
    }
}

/// Events to everyone in the room (nothing when there are none).
fn tell_room(ctx: &mut Ctx, team_id: u32, events: Vec<pb::MpPlayRoomEvent>) {
    if events.is_empty() {
        return;
    }
    let players = (party_of(ctx, team_id).room.as_ref())
        .map(|r| r.players.clone())
        .unwrap_or_default();
    tell(ctx, players, &room_notice(events));
}
