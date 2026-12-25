//! Moderation: what operators do about players, and players' reports of each other.
//!
//! Operator tools write the database (migration 37); the server looks every
//! mail::OUTBOX_EVERY_S, so all of it counts within seconds and without a restart. Nothing here
//! punishes by itself.
//!
//!   ban             the login is refused ACCOUNT_BANNED with banEndTime and banReason; who is
//!                   online is sent away (PlayerOfflineRsp KICK)
//!   mute            chat is refused MUTED_PLAYER_CHAT_FAIL, in every channel
//!   friend_search   FriendSearchReq is refused FRIEND_SEARCH_FAIL
//!   friend_add      FriendAddReq is refused FRIEND_ADD_FAIL
//!   kick            sent away once, and may log in again
//!
//! The client is told of all but a ban with ForbiddenInfoNotice{type, endTime, reason}, at the
//! login and when it changes, and then stops the player itself, with the end and the reason. A
//! lifted one is told as ended now. Times are unix seconds. The reason is the key of one of the
//! game's texts (Text_Forbidden_Reason_*), so the player reads it in their language.
//!
//! ReportReq{reportedPlayerId, reportStatus, reason, chatChannel, chatContent} -> OK, noted for
//! the operator. Refused: a reason the list lacks or oneself BAD_REQ; no player
//! PLAYER_NOT_FOUND; the same again before the operator settled it REPORT_TIME_LIMIT. With a
//! `code` it is a photo's (game::photos).

use std::collections::HashMap;

use super::{Ctx, Game, HandlerResult, photos, refuse};
use crate::ensure;
use crate::log;
use crate::log::unix_now;
use crate::proto::pb::{ForbiddenType, PlayerOfflineReason};
use crate::proto::{Status, pb};
use crate::store::{Penalty, PenaltyKind, PlayerReport};

/// The end the client is shown for a penalty that has none (September 2099).
pub const NEVER: i64 = 4_092_599_349;
/// The most characters kept of what a report says, and of the message it is about.
const REASON: usize = 200;
const SAID: usize = 200;

/// The penalties that run, as last read.
#[derive(Debug, Default)]
pub struct Penalties(HashMap<(u32, PenaltyKind), Penalty>);

impl Penalties {
    fn new(running: Vec<Penalty>) -> Self {
        let by_player = |p: Penalty| ((p.player_id, p.kind), p);
        Self(running.into_iter().map(by_player).collect())
    }

    /// The player's penalty of this kind, if it runs at `now`.
    pub fn running(&self, player_id: u32, kind: PenaltyKind, now: i64) -> Option<&Penalty> {
        (self.0.get(&(player_id, kind))).filter(|p| p.until.is_none_or(|until| until > now))
    }
}

/// When a penalty ends and why it is there, as the client reads them.
pub fn shown(p: &Penalty) -> (i64, String) {
    let reason = format!("Text_Forbidden_Reason_{}", p.reason);
    (p.until.unwrap_or(NEVER), reason)
}

/// What the client is told of a penalty; None for a ban, which ends the session.
fn notice(p: &Penalty) -> Option<pb::ForbiddenInfoNotice> {
    let kind = match p.kind {
        PenaltyKind::Ban => return None,
        PenaltyKind::Mute => ForbiddenType::Muted,
        PenaltyKind::FriendSearch => ForbiddenType::SearchFriend,
        PenaltyKind::FriendAdd => ForbiddenType::AddFriend,
    };
    let (end_time, reason) = shown(p);
    Some(pb::ForbiddenInfoNotice {
        status: Status::Ok as i32,
        forbidden_info: Some(pb::ForbiddenInfo {
            forbidden_type: kind as i32,
            end_time,
            reason,
        }),
    })
}

/// Reads what operators changed, tells the players it is about, and sends away who is to go.
pub fn refresh(game: &mut Game) {
    let store = game.shared.store.clone();
    game.defer(
        async move {
            store
                .call(|db| Ok((db.penalties(unix_now())?, db.take_kicks()?)))
                .await
        },
        |game, read| match read {
            Ok((running, kicks)) => apply(game, Penalties::new(running), &kicks),
            Err(e) => log!(game.shared.log, "moderation-error", why = e.to_string()),
        },
    );
}

fn apply(game: &mut Game, new: Penalties, kicks: &[u32]) {
    let old = std::mem::replace(&mut game.world.penalties, new);
    let new = &game.world.penalties;
    let set: Vec<Penalty> = (new.0.iter())
        .filter(|(who, p)| old.0.get(who) != Some(p))
        .map(|(_, p)| p.clone())
        .collect();
    let now = unix_now();
    let ended = |p: &Penalty| Penalty {
        until: Some(now),
        ..p.clone()
    };
    let over: Vec<Penalty> = (old.0.iter())
        .filter(|(who, _)| !new.0.contains_key(who))
        .map(|(_, p)| ended(p))
        .collect();
    for p in &set {
        if p.kind == PenaltyKind::Ban {
            game.send_away(p.player_id, PlayerOfflineReason::Kick, "banned");
        }
    }
    for p in set.iter().chain(&over) {
        if let Some(notice) = notice(p) {
            game.tell(p.player_id, &notice);
        }
    }
    for &player_id in kicks {
        game.send_away(player_id, PlayerOfflineReason::Kick, "kicked");
    }
}

/// Tells a player who logs in what they may not do.
pub fn login_notices(ctx: &mut Ctx) {
    let (me, now) = (ctx.player.id(), unix_now());
    for kind in PenaltyKind::ALL {
        let running = ctx.world.penalties.running(me, kind, now);
        if let Some(notice) = running.and_then(notice) {
            ctx.notify(&notice);
        }
    }
}

/// Refuses with `status` what a penalty of this kind keeps the player from.
pub fn allowed(ctx: &Ctx, kind: PenaltyKind, status: Status) -> HandlerResult {
    let running = (ctx.world.penalties).running(ctx.player.id(), kind, unix_now());
    match running {
        Some(p) => refuse(status, format!("{} until {:?}", kind.name(), p.until)),
        None => Ok(()),
    }
}

pub fn report(ctx: &mut Ctx, req: pb::ReportReq) -> HandlerResult {
    if req.code != 0 {
        return photos::report(ctx, req);
    }
    let (me, them) = (ctx.player.id(), req.reported_player_id);
    ensure!(
        pb::ReportStatus::try_from(req.report_status).is_ok(),
        Status::BadReq,
        "no reason of the list: {}",
        req.report_status
    );
    ensure!(them != me, Status::BadReq, "oneself");
    ensure!(
        ctx.world.known(them).is_some(),
        Status::PlayerNotFound,
        "no player {them} to report"
    );
    let cut = |text: &str, most: usize| text.chars().take(most).collect();
    let report = PlayerReport {
        player_id: them,
        reporter_id: me,
        kind: req.report_status,
        reported: unix_now(),
        reason: cut(&req.reason, REASON),
        channel: req.chat_channel,
        said: cut(&req.chat_content, SAID),
    };
    photos::stored(
        ctx,
        "ReportReq",
        |status| pb::ReportRsp { status },
        move |db| db.report_player(&report),
        move |ctx, noted| {
            ensure!(noted, Status::ReportTimeLimit, "reported before");
            log!(
                ctx.shared.log,
                "player-reported",
                player = me,
                reported = them
            );
            ctx.reply(&pb::ReportRsp {
                status: Status::Ok as i32,
            });
            Ok(())
        },
    );
    Ok(())
}
