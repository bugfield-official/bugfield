//! Emote actions: using one, who may, and learning one from another player.
//!
//!   SendActionReq{actionId}       -> refused ACTION_NOT_UNLOCK unless the player may use it
//!                                    (gamedata::actions). SendActionNotice to the player and
//!                                    everyone shown them; for a learnable action with
//!                                    isStudy and endTime (now + the learning window), and each
//!                                    watcher who lacks it also gets SendActionStudyNotice.
//!                                    Then OK.
//!   ActionStudyReq{playerId, actionId} -> OK, and the action is the learner's for good; the
//!                                    teacher gets ActionStudyNotice{learner, name, action}.
//!                                    ACTION_STUDY_TIME_OUT once the window closed;
//!                                    ACTION_NOT_UNLOCK if nothing was offered to this player.
//!
//! Paired actions (two players, gamedata::actions::Paired):
//!   SendActionReq{actionId} -> the SendActionNotice carries endTime (now +
//!     MultiplayerExpressionTimeout) and multipleNeedCount; watchers also get
//!     SendMultipleActionNotice{action, starter, endTime}. The offer waits in the world.
//!   MultipleActionAcceptReq{actionId, fromPlayerId} -> OK, then
//!     SendMultipleActionCompleteNotice{action, starter, actionPlayerIds [starter, partner]} to
//!     the starter and everyone shown them; the offer is taken. MULTIPLE_ACTION_INVALID when
//!     there is none (taken, ended, the starter out of view); intimacy with the starter below
//!     the action's IntimacyLimit: FRIEND_INTIMACY_NOT_ENOUGH ("Intimacy too low!"); not
//!     friends: FRIEND_NOT_EXIST.
//!
//! At login: ChatUnLockExpressionNotice (chat stickers) and AchieveActionUnLockNotice (actions
//! unlocked, actions learned), after ShopInitNotice. Getting an action's item (a chest,
//! a reward: gamedata::actions `by_item`) unlocks it, and the same notice follows the bag's
//! PackNotice. A chat sticker's item (`stickers`) does so with ChatUnLockExpressionNotice.
//!
//! Only a player who unlocked an action themselves can teach it (its item text: "You can only
//! teach others this move by obtaining it directly. Moves learned from others cannot be
//! taught."); learned ones are used without a lesson.
//!
//! Unlocks are records of `System::Unlocks`, by kind (the id is the action or sticker).

use std::collections::HashMap;

use super::{Ctx, HandlerResult, PlayerState, friendship, quests, refuse};
use crate::ensure;
use crate::gamedata::GameData;
use crate::log::unix_ms;
use crate::proto::{Status, pb};
use crate::store::System;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    /// An action unlocked by an achievement (actionIdLst).
    Action = 0,
    /// An action learned from another player (studyAction).
    Learned = 1,
    /// A chat sticker (ChatUnLockExpressionNotice.expressionId).
    Sticker = 2,
}

/// A paired action waiting for a partner, kept in the world by the player who started it: any
/// watcher may take it, once, until `end` (unix seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairedOffer {
    pub action: u32,
    pub end: i64,
}

pub type PairedOffers = HashMap<u32, PairedOffer>;

pub fn unlocked(p: &PlayerState, kind: Unlock, id: u32) -> bool {
    p.record::<()>(System::Unlocks, kind as i64, id.into())
        .is_some()
}

fn ids(p: &PlayerState, kind: Unlock) -> Vec<u32> {
    p.record_ids(System::Unlocks, kind as i64)
        .into_iter()
        .filter_map(|id| u32::try_from(id).ok())
        .collect()
}

/// Whether the player may use an action now.
pub fn may_use(p: &PlayerState, data: &GameData, action_id: u32) -> bool {
    let Some(rule) = data.actions.rule(action_id) else {
        return true; // Not an emote: the phone, carrying, a result pose
    };
    rule.free()
        || rule.need_item.is_some_and(|(item, n)| p.count(item) >= n)
        || unlocked(p, Unlock::Action, action_id)
        || unlocked(p, Unlock::Learned, action_id)
}

/// Whether the player may send a chat sticker.
pub fn may_send(p: &PlayerState, data: &GameData, sticker: u32) -> bool {
    data.actions.free_stickers.contains(&sticker) || unlocked(p, Unlock::Sticker, sticker)
}

pub fn send_action(ctx: &mut Ctx, req: pb::SendActionReq) -> HandlerResult {
    let action = req.action_id;
    ensure!(
        may_use(ctx.player, ctx.data(), action),
        Status::ActionNotUnlock,
        "action {action} is not unlocked"
    );
    let learnable = ctx.data().actions.rule(action).is_some_and(|r| r.learnable)
        && unlocked(ctx.player, Unlock::Action, action);
    let me = ctx.player.id();
    let name = ctx.player.row.name.clone();
    let mut notice = pb::SendActionNotice {
        status: Status::Ok as i32,
        action_id: action,
        from_player_id: me,
        from_player_name: name.clone(),
        ..Default::default()
    };
    if learnable {
        let end = unix_ms() / 1000 + ctx.data().actions.learn_window_s;
        ctx.player.study_offers.insert(action, end);
        (notice.is_study, notice.end_time) = (true, end);
    }
    let paired = ctx.data().actions.paired.get(&action).copied();
    if let Some(p) = paired {
        let end = unix_ms() / 1000 + ctx.data().actions.paired_window_s;
        (notice.end_time, notice.multiple_need_count) = (end, p.players);
        ctx.world.paired.insert(me, PairedOffer { action, end });
    }
    if !ctx.world.tell_watchers(me, &notice) {
        ctx.notify(&notice); // In no channel (a dungeon): the player alone
    }
    if paired.is_some() {
        // The others are asked to join (the player only sees their own notice).
        let ask = pb::SendMultipleActionNotice {
            status: Status::Ok as i32,
            action_id: action,
            from_player_id: me,
            end_time: notice.end_time,
        };
        for w in ctx.world.watchers(me) {
            ctx.world.tell(w, &ask);
        }
    }
    if learnable {
        let offer = pb::SendActionStudyNotice {
            status: Status::Ok as i32,
            action_id: action,
            from_player_id: me,
            from_player_name: name,
            end_time: notice.end_time,
        };
        for w in ctx.world.watchers(me) {
            let lacks = ctx
                .others
                .get(&w)
                .is_some_and(|o| !may_use(o, ctx.data(), action));
            if lacks {
                ctx.world.tell(w, &offer);
            }
        }
    }
    ctx.reply(&pb::SendActionRsp {
        status: Status::Ok as i32,
    });
    quests::on(ctx, quests::Event::Action(action));
    super::watch_step::acted(ctx, action);
    if ctx
        .data()
        .actions
        .rule(action)
        .is_some_and(|r| r.interaction)
    {
        quests::on(ctx, quests::Event::InteractionItem);
    }
    Ok(())
}

pub fn study(ctx: &mut Ctx, req: pb::ActionStudyReq) -> HandlerResult {
    let (teacher, action) = (req.player_id, req.action_id);
    let me = ctx.player.id();
    ensure!(
        !may_use(ctx.player, ctx.data(), action),
        Status::ActionNotUnlock,
        "action {action} is already usable"
    );
    let Some(end) = ctx
        .others
        .get(&teacher)
        .and_then(|t| t.study_offers.get(&action).copied())
    else {
        return refuse(
            Status::ActionNotUnlock,
            format!("player {teacher} offered no action {action}"),
        );
    };
    ensure!(
        unix_ms() / 1000 <= end,
        Status::ActionStudyTimeOut,
        "the offer of action {action} ended at {end}"
    );
    ensure!(
        ctx.world.sees(me, teacher),
        Status::ActionNotUnlock,
        "player {teacher} is not in view"
    );
    ctx.player.put_record(
        System::Unlocks,
        Unlock::Learned as i64,
        action.into(),
        &(),
        &mut ctx.uow,
    );
    ctx.reply(&pb::ActionStudyRsp {
        status: Status::Ok as i32,
    });
    let told = pb::ActionStudyNotice {
        status: Status::Ok as i32,
        player_id: me,
        name: ctx.player.row.name.clone(),
        action_id: action,
    };
    ctx.world.tell(teacher, &told);
    Ok(())
}

/// Joining a paired action another player started (see the module notes).
pub fn accept_paired(ctx: &mut Ctx, req: pb::MultipleActionAcceptReq) -> HandlerResult {
    let (starter, action, me) = (req.from_player_id, req.action_id, ctx.player.id());
    let now = unix_ms() / 1000;
    let open = ctx
        .world
        .paired
        .get(&starter)
        .is_some_and(|o| o.action == action && now <= o.end);
    ensure!(
        open && starter != me && ctx.world.sees(me, starter),
        Status::MultipleActionInvalid,
        "no paired action {action} of player {starter} to join"
    );
    if let Some(need) = ctx
        .data()
        .actions
        .paired
        .get(&action)
        .and_then(|p| p.intimacy)
    {
        let Some(intimacy) = friendship::intimacy(ctx.player, starter) else {
            return refuse(
                Status::FriendNotExist,
                format!("player {starter} is no friend"),
            );
        };
        ensure!(
            intimacy >= need,
            Status::FriendIntimacyNotEnough,
            "intimacy {intimacy} with player {starter}, action {action} needs {need}"
        );
    }
    ctx.world.paired.remove(&starter);
    ctx.reply(&pb::MultipleActionAcceptRsp {
        status: Status::Ok as i32,
    });
    let done = pb::SendMultipleActionCompleteNotice {
        status: Status::Ok as i32,
        action_id: action,
        from_player_id: starter,
        action_player_ids: vec![starter, me],
    };
    ctx.world.tell_watchers(starter, &done);
    super::watch_step::joined(ctx, starter, action);
    Ok(())
}

/// Actions and stickers unlocked by items just gained (each once, for good).
pub fn unlock_by_items(ctx: &mut Ctx, gains: &[(u32, i64)]) {
    for &(item, _) in gains {
        let actions = &ctx.data().actions;
        let (action, sticker) = (actions.by_item.get(&item), actions.stickers.get(&item));
        let (action, sticker) = (action.copied(), sticker.copied());
        if action.is_some_and(|a| unlock(ctx, Unlock::Action, a)) {
            ctx.bag.action_unlocked();
        }
        if sticker.is_some_and(|s| unlock(ctx, Unlock::Sticker, s)) {
            ctx.bag.sticker_unlocked();
        }
    }
}

/// Unlocks an action or sticker for good; false when it was before.
fn unlock(ctx: &mut Ctx, kind: Unlock, id: u32) -> bool {
    let new = !unlocked(ctx.player, kind, id);
    if new {
        (ctx.player).put_record(System::Unlocks, kind as i64, id.into(), &(), &mut ctx.uow);
    }
    new
}

/// At login, before the unlock notices: the stickers whose items the player holds and that did
/// not unlock when they came.
pub fn owed(ctx: &mut Ctx) {
    let data = ctx.shared.data.clone();
    for (&item, &sticker) in &data.actions.stickers {
        if ctx.player.count(item) > 0 {
            unlock(ctx, Unlock::Sticker, sticker);
        }
    }
}

/// The unlock notices sent at login.
pub fn login_notices(
    p: &PlayerState,
) -> (
    pb::ChatUnLockExpressionNotice,
    pb::AchieveActionUnLockNotice,
) {
    (
        pb::ChatUnLockExpressionNotice {
            status: Status::Ok as i32,
            expression_id: ids(p, Unlock::Sticker),
        },
        pb::AchieveActionUnLockNotice {
            status: Status::Ok as i32,
            action_id_lst: ids(p, Unlock::Action),
            // A learned action's value is 0.
            study_action: ids(p, Unlock::Learned)
                .into_iter()
                .map(|a| (a, 0))
                .collect(),
        },
    )
}
