//! Field challenges (gamedata::challenges): timed runs at spots of the fields, each player's
//! best time kept, and the friends ranking.
//!
//!   ChallengeStateUpdateReq{challenge_id} (Start) -> {challengeData: the challenge, with its
//!     best time (useTime, ms) and stars if it was run before}: the run starts, or starts
//!     over. It ends as the client says, or when the player leaves the field.
//!   ChallengeStateUpdateReq{challenge_id, Finish, use_time} -> {challengeData: the best time
//!     (a slower run keeps the old one) and its stars, state Finish, dynamicTreasureBoxBaseInfo:
//!     the chest (gamedata::challenges: a first finish's reward; a repeat's the field's gold,
//!     none past the day's chests)}.
//!   ChallengeStateUpdateReq{challenge_id, Fail | Reset | Close} -> {challengeData: state
//!     Finish, the best time and stars if any}: the run ends, nothing is kept.
//!   Refused: a challenge the tables lack, or one no field has, CFG_NOT_FOUND; one of another
//!   field BAD_REQ; a start while another challenge runs ChallengeNotEnd; an end of a run not
//!   started (or another challenge's) ChallengeNotStart; a finish without a time BAD_REQ.
//!
//!   ChallengeFriendRankReq -> {rankInfo: each friend with a best time: their card and every
//!     best time (PlayerChallengeCache), selfChallenge: the player's own}.
//!
//! Every best time the player has is in every scene's data (SceneData.challenges: challengeId
//! and useTime; the client works out the stars). A challenge with a time counts for its field's
//! exploration (game::explore) and its area's missions (game::areas): a first finish moves
//! them. Every finish, repeats too, counts for the Atlas's challenge goals (game::atlas).
//!
//! Records: Challenges, kind BEST, id = the challenge, data = PlayerChallengeInfo. An imported
//! account's times came in its scenes' data: `owed` moves them here at login.

use std::collections::BTreeMap;

use super::periods::{Period, PeriodCount};
use super::{
    Ctx, Game, HandlerResult, PlayerState, Refused, chests, friend, quests, refuse, scene,
};
use crate::ensure;
use crate::gamedata::GameData;
use crate::log;
use crate::proto::pb::{self, BattleState};
use crate::proto::{Message, Status};
use crate::store::System;

/// Challenges record kind of a best time.
const BEST: i64 = 0;

/// The chests repeated challenges and puzzles dropped today.
const CHESTS: PeriodCount = PeriodCount {
    count: "riddle_chests",
    since: "riddle_chests_day",
    every: Period::Day,
};

/// The player's best times, by challenge.
pub fn best_times(p: &PlayerState) -> Vec<pb::PlayerChallengeInfo> {
    p.records(System::Challenges, BEST)
}

/// The player's best time in a challenge, if they finished it.
fn best(p: &PlayerState, id: u32) -> Option<u32> {
    p.record::<pb::PlayerChallengeInfo>(System::Challenges, BEST, id.into())
        .map(|b| b.use_time)
}

/// How many of these best times are in challenges of the field.
pub fn in_field(data: &GameData, times: &[pb::PlayerChallengeInfo], scene: u32) -> usize {
    (times.iter())
        .filter(|b| data.challenges.scene_of(b.challenge_id) == Some(scene))
        .count()
}

/// How many challenges of a field the player has a time in.
pub fn done_in(data: &GameData, p: &PlayerState, scene: u32) -> usize {
    in_field(data, &best_times(p), scene)
}

/// Whether the player has a time in the challenge.
pub fn has(p: &PlayerState, id: u32) -> bool {
    best(p, id).is_some()
}

/// Every best time, as a scene's data lists them.
pub fn scene_list(p: &PlayerState) -> Vec<pb::ChallengeData> {
    (best_times(p).into_iter())
        .map(|b| pb::ChallengeData {
            challenge_id: b.challenge_id,
            use_time: b.use_time,
            ..Default::default()
        })
        .collect()
}

/// A challenge as a reply shows it: its best time and stars, if any.
fn shown(ctx: &Ctx, id: u32, state: BattleState) -> pb::ChallengeData {
    let use_time = best(ctx.player, id).unwrap_or(0);
    let star = (ctx.data().challenges.get(id))
        .filter(|_| use_time > 0)
        .map_or(0, |c| c.stars(use_time));
    pb::ChallengeData {
        challenge_id: id,
        use_time,
        state: state as i32,
        star,
    }
}

pub fn state_update(ctx: &mut Ctx, req: pb::ChallengeStateUpdateReq) -> HandlerResult {
    let id = req.challenge_id;
    let Some(scene) = ctx.data().challenges.get(id).map(|c| c.scene) else {
        return refuse(Status::CfgNotFound, format!("no challenge {id}"));
    };
    let Some(scene) = scene else {
        return refuse(
            Status::CfgNotFound,
            format!("challenge {id} is in no field"),
        );
    };
    let here = ctx.player.row.scene_id;
    ensure!(
        scene == here,
        Status::BadReq,
        "challenge {id} is in field {scene}, the player in {here}"
    );
    let state = BattleState::try_from(req.battle_state).unwrap_or(BattleState::Close);
    if state == BattleState::Start {
        let running = ctx.session.challenge;
        ensure!(
            running.is_none_or(|r| r == id),
            Status::ChallengeNotEnd,
            "challenge {id} started, {running:?} running"
        );
        ctx.session.challenge = Some(id);
        ctx.reply(&pb::ChallengeStateUpdateRsp {
            status: Status::Ok as i32,
            challenge_data: Some(shown(ctx, id, BattleState::Start)),
            ..Default::default()
        });
        return Ok(());
    }
    ensure!(
        ctx.session.challenge == Some(id),
        Status::ChallengeNotStart,
        "challenge {id} ended, {:?} running",
        ctx.session.challenge
    );
    if state != BattleState::Finish {
        ctx.session.challenge = None;
        ctx.reply(&pb::ChallengeStateUpdateRsp {
            status: Status::Ok as i32,
            challenge_data: Some(shown(ctx, id, BattleState::Finish)),
            ..Default::default()
        });
        return Ok(());
    }
    ensure!(
        req.use_time > 0,
        Status::BadReq,
        "challenge {id} finished in no time"
    );
    ctx.session.challenge = None;
    finish(ctx, id, scene, req.use_time)
}

/// The chest a finished challenge or won puzzle drops: the first time its reward, on a repeat the
/// field's gold, or none once the day's chests, which both share, are dropped.
pub(super) fn chest(
    ctx: &mut Ctx,
    first: bool,
) -> Result<Option<pb::DynamicTreasureBoxBaseData>, Refused> {
    if first {
        return chests::drop_chest(ctx, chests::Holds::FirstFinish).map(Some);
    }
    if CHESTS.get(ctx) >= ctx.data().challenges.chests_a_day {
        return Ok(None);
    }
    CHESTS.add(ctx, 1);
    chests::drop_chest(ctx, chests::Holds::FieldGold).map(Some)
}

/// A finished run: the best time kept, the chest dropped, and on a first finish what counts it
/// moved.
fn finish(ctx: &mut Ctx, id: u32, scene: u32, use_time: u32) -> HandlerResult {
    let before = best(ctx.player, id);
    if before.is_none_or(|b| use_time < b) {
        let info = pb::PlayerChallengeInfo {
            challenge_id: id,
            use_time,
        };
        ctx.player
            .put_record(System::Challenges, BEST, id.into(), &info, &mut ctx.uow);
    }
    let chest = chest(ctx, before.is_none())?;
    ctx.reply(&pb::ChallengeStateUpdateRsp {
        status: Status::Ok as i32,
        challenge_data: Some(shown(ctx, id, BattleState::Finish)),
        dynamic_treasure_box_base_info: chest,
    });
    log!(
        ctx.shared.log,
        "challenge-finished",
        player = ctx.player.id(),
        challenge = id,
        ms = use_time,
        best = before.map_or(use_time, |b| b.min(use_time)),
        chest = chest.is_some()
    );
    if before.is_none() {
        // The field's exploration count.
        scene::update_data(ctx, scene, |_| {});
    }
    quests::on(ctx, quests::Event::Challenge(scene));
    Ok(())
}

/// Times from before challenges were recorded on their own: an imported account's, in its
/// scenes' data. Moved into the records (each challenge's best) and taken out of the scenes.
pub fn owed(ctx: &mut Ctx) {
    let mut found: BTreeMap<u32, u32> = BTreeMap::new();
    let mut rows = Vec::new();
    for row in ctx.player.scenes.values() {
        let Ok(mut d) = pb::SceneData::decode(row.data.as_slice()) else {
            continue;
        };
        if d.challenges.is_empty() {
            continue;
        }
        for c in d.challenges.drain(..).filter(|c| c.use_time > 0) {
            let t = found.entry(c.challenge_id).or_insert(c.use_time);
            *t = (*t).min(c.use_time);
        }
        let mut row = row.clone();
        row.data = d.encode_to_vec();
        rows.push(row);
    }
    for row in rows {
        ctx.player.put_scene(row, &mut ctx.uow);
    }
    for (id, use_time) in found {
        if best(ctx.player, id).is_some_and(|b| b <= use_time) {
            continue;
        }
        let info = pb::PlayerChallengeInfo {
            challenge_id: id,
            use_time,
        };
        ctx.player
            .put_record(System::Challenges, BEST, id.into(), &info, &mut ctx.uow);
    }
}

/// A player's best times as the ranking shows them, by challenge.
fn cache(player_id: u32, mut infos: Vec<pb::PlayerChallengeInfo>) -> pb::PlayerChallengeCache {
    infos.sort_by_key(|i| i.challenge_id);
    pb::PlayerChallengeCache {
        player_id,
        challenge_infos: infos,
    }
}

pub fn friend_rank(ctx: &mut Ctx, _req: pb::ChallengeFriendRankReq) -> HandlerResult {
    let own = cache(ctx.player.id(), best_times(ctx.player));
    let friends: Vec<u32> = (ctx.player)
        .record_ids(System::Friends, pb::FriendListType::Friend as i64)
        .into_iter()
        .map(|i| i as u32)
        .collect();
    // Online friends' times from memory, the others' from the database.
    let online: BTreeMap<u32, Vec<pb::PlayerChallengeInfo>> = (friends.iter())
        .filter_map(|id| Some((*id, best_times(ctx.others.get(id)?))))
        .collect();
    let offline: Vec<u32> = (friends.iter())
        .filter(|id| !online.contains_key(id))
        .copied()
        .collect();
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move {
            store
                .call(move |db| {
                    (offline.into_iter())
                        .map(|id| db.records(id, System::Challenges).map(|r| (id, r)))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .await
        },
        move |game: &mut Game, stored| {
            let mut times = online;
            for (id, rows) in stored.unwrap_or_default() {
                let infos = (rows.into_iter())
                    .filter(|(kind, _, _)| *kind == BEST)
                    .filter_map(|(_, _, b)| pb::PlayerChallengeInfo::decode(b.as_slice()).ok())
                    .collect();
                times.insert(id, infos);
            }
            times.retain(|_, infos| !infos.is_empty());
            game.with_ctx(sid, pkt, move |ctx| {
                let ids: Vec<u32> = times.keys().copied().collect();
                friend::cards(ctx, ids, move |ctx, cards| {
                    let rank_info = (times.into_iter().zip(cards))
                        .filter_map(|((id, infos), card)| {
                            Some(pb::ChallengeFriendRankInfo {
                                player_info: Some(card?),
                                challenge: Some(cache(id, infos)),
                            })
                        })
                        .collect();
                    ctx.reply(&pb::ChallengeFriendRankRsp {
                        status: Status::Ok as i32,
                        rank_info,
                        self_challenge: Some(own),
                    });
                });
            });
        },
    );
    Ok(())
}
