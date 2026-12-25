//! Changing friendships: applying, answering, removing and blocking. Each change touches two
//! players, so the other player's side is changed where they are.
//!
//!   FriendAddReq{id}      -> they get the application (FriendHandleNotice{APPLY, me}); if they
//!                            had applied to me already, we are friends at once ({ADD, me}), and
//!                            I get {ADD, them} and {APPLY, them}: the client keeps the friends
//!                            and the applications it has until one of these has it ask again.
//!                            Adding a player I blocked unblocks them.
//!   FriendHandleReq{id, isAgree}
//!                         -> their application goes; agreed: friends on both sides, they get
//!                            {ADD, me}. No application from them: FRIEND_NOT_APPLY.
//!   FriendDelReq{id}      -> no longer friends on both sides, they get {DEL, me}. Not a friend:
//!                            FRIEND_NOT_EXIST.
//!   FriendBlackReq{id, isRemove}
//!                         -> blocked (or unblocked). Blocking ends a friendship (they get
//!                            {DEL, me}) and drops the applications either way.
//! Each answered OK. The refusals are the client's FRIEND_* codes as their texts describe
//! them: FRIEND_EXIST, FRIEND_APPLY_EXIST, FRIEND_BLACK (I am on their block list),
//! FRIEND_LIMIT / FRIEND_OTHER_LIMIT (GlobalConfig Player_Friend_Count; the block list holds as
//! many, a block past it FRIEND_LIMIT: no source, a safety cap), FRIEND_APPLY_LIMIT (their
//! applications, Player_Friend_Apply_Count); no such player: PLAYER_NOT_FOUND, myself: BAD_REQ.
//!
//! The other player's lists are read from memory when they are online, else from the database
//! (then read again from memory if they came online meanwhile). Their side is changed where they
//! are (game::others), with the notice; adding keeps an entry already there, so their side comes
//! out the same applied twice. Every change is logged ("friend").

use std::collections::HashSet;

use super::{Ctx, Game, HandlerResult, PlayerState, Refused, moderation, others, quests};
use crate::proto::pb::{self, FriendHandleType, FriendListType};
use crate::proto::{Message, MsgId, Status};
use crate::store::{PenaltyKind, RecordRow, System, UnitOfWork};
use crate::{ensure, log};

/// GlobalConfig's limits, if it lacks them: the shipped ones.
const FRIEND_MAX: usize = 200;
const APPLY_MAX: usize = 100;

/// The friend list's record kind.
const FRIEND: i64 = FriendListType::Friend as i64;

/// A player's friend lists: who applied to them, their friends, whom they blocked.
#[derive(Debug, Default, Clone)]
struct Lists {
    applied: HashSet<u32>,
    friends: HashSet<u32>,
    blocked: HashSet<u32>,
}

impl Lists {
    fn of(p: &PlayerState) -> Self {
        let ids = |t: FriendListType| {
            p.record_ids(System::Friends, t as i64)
                .into_iter()
                .map(|i| i as u32)
                .collect()
        };
        Self {
            applied: ids(FriendListType::Apply),
            friends: ids(FriendListType::Friend),
            blocked: ids(FriendListType::Black),
        }
    }

    fn from_rows(rows: &[RecordRow]) -> Self {
        let mut l = Self::default();
        for &(kind, id, _) in rows {
            let list = match FriendListType::try_from(kind as i32) {
                Ok(FriendListType::Apply) => &mut l.applied,
                Ok(FriendListType::Friend) => &mut l.friends,
                Ok(FriendListType::Black) => &mut l.blocked,
                _ => continue,
            };
            list.insert(id as u32);
        }
        l
    }
}

/// One player's side of a change: entries to add and remove, and the notices they get.
#[derive(Debug, Default, Clone)]
struct Side {
    add: Vec<FriendListType>,
    remove: Vec<FriendListType>,
    notices: Vec<FriendHandleType>,
}

impl Side {
    fn add(mut self, t: FriendListType) -> Self {
        self.add.push(t);
        self
    }

    fn remove(mut self, t: FriendListType) -> Self {
        self.remove.push(t);
        self
    }

    fn notice(mut self, t: FriendHandleType) -> Self {
        self.notices.push(t);
        self
    }

    /// Change `p`'s entries for player `who`; adding keeps an entry already there (and what it
    /// holds: alias, intimacy), so applying a side twice changes nothing more.
    fn apply_to(&self, p: &mut PlayerState, who: u32, uow: &mut UnitOfWork) {
        for &t in &self.remove {
            if p.record::<()>(System::Friends, t as i64, who.into())
                .is_some()
            {
                p.delete_record(System::Friends, t as i64, who.into(), uow);
            }
        }
        for &t in &self.add {
            if p.record::<()>(System::Friends, t as i64, who.into())
                .is_none()
            {
                let entry = pb::FriendBriefInfo::default();
                p.put_record(System::Friends, t as i64, who.into(), &entry, uow);
            }
        }
    }
}

/// A decision: my side and theirs, or the refusal.
type Decision = Result<(Side, Side), Refused>;

struct Limits {
    friends: usize,
    applications: usize,
}

fn limits(ctx: &Ctx) -> Limits {
    let global = |key: &str, shipped: usize| {
        ctx.data()
            .items
            .global_number(key)
            .map_or(shipped, |n| n.max(0) as usize)
    };
    Limits {
        friends: global("Player_Friend_Count", FRIEND_MAX),
        applications: global("Player_Friend_Apply_Count", APPLY_MAX),
    }
}

fn both_have_room(mine: &Lists, theirs: &Lists, limits: &Limits) -> Result<(), Refused> {
    ensure!(
        mine.friends.len() < limits.friends,
        Status::FriendLimit,
        "my friend list is full"
    );
    ensure!(
        theirs.friends.len() < limits.friends,
        Status::FriendOtherLimit,
        "their friend list is full"
    );
    Ok(())
}

/// Then `then` with whether `other` holds the player's application (their Apply list has
/// them).
pub fn applied_to(ctx: &mut Ctx, other: u32, then: impl FnOnce(&mut Ctx, bool) + Send + 'static) {
    on_their_list(ctx, other, FriendListType::Apply, then);
}

/// Then `then` with whether `other` blocked the player (their Black list has them).
pub fn blocked_by(ctx: &mut Ctx, other: u32, then: impl FnOnce(&mut Ctx, bool) + Send + 'static) {
    on_their_list(ctx, other, FriendListType::Black, then);
}

/// Then `then` with whether `other`'s list `list` has the player: from memory when they are
/// online, else from the database (from memory again if they came online meanwhile). An
/// unreadable record counts as none.
fn on_their_list(
    ctx: &mut Ctx,
    other: u32,
    list: FriendListType,
    then: impl FnOnce(&mut Ctx, bool) + Send + 'static,
) {
    let (me, kind) = (ctx.player.id(), list as i64);
    let holds = move |p: &PlayerState| p.record::<()>(System::Friends, kind, me.into()).is_some();
    if let Some(p) = ctx.others.get(&other) {
        let on = holds(p);
        return then(ctx, on);
    }
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move {
            store
                .call(move |db| db.record(other, System::Friends, kind, me.into()))
                .await
        },
        move |game: &mut Game, stored| {
            let on = match game.players.get(&other) {
                Some(p) => holds(p),
                None => matches!(stored, Ok(Some(_))),
            };
            game.with_ctx(sid, pkt, |ctx| then(ctx, on));
        },
    );
}

/// Whether the player blocked `other`.
pub fn has_blocked(p: &PlayerState, other: u32) -> bool {
    p.record::<()>(System::Friends, FriendListType::Black as i64, other.into())
        .is_some()
}

/// Whether `other` is one of the player's friends.
pub fn is_friend(p: &PlayerState, other: u32) -> bool {
    p.record::<()>(System::Friends, FRIEND, other.into())
        .is_some()
}

/// The intimacy between the player and friend `other`, if they are friends.
pub fn intimacy(p: &PlayerState, other: u32) -> Option<u32> {
    p.record::<pb::FriendBriefInfo>(System::Friends, FRIEND, other.into())
        .map(|f| f.friend_intimacy)
}

/// Set the intimacy between the player and friend `other`: one number both see, so it goes on
/// both their entries, the friend's where they are (game::others). It sets, never adds, so
/// the friend's side comes out the same applied twice; an entry gone meanwhile (the
/// friendship ended) stays gone. Two gifts from both sides at the same moment: the later
/// write wins.
pub fn set_intimacy(ctx: &mut Ctx, other: u32, intimacy: u32) {
    let me = ctx.player.id();
    set_on(ctx.player, other, intimacy, &mut ctx.uow);
    others::change(
        ctx,
        other,
        "intimacy",
        move |ctx| set_on(ctx.player, me, intimacy, &mut ctx.uow),
        move |db| {
            let stored = db.record(other, System::Friends, FRIEND, me.into())?;
            let Some(mut f) = stored.and_then(|b| pb::FriendBriefInfo::decode(b.as_slice()).ok())
            else {
                return Ok(());
            };
            f.friend_intimacy = intimacy;
            db.put_record(
                other,
                System::Friends,
                FRIEND,
                me.into(),
                &f.encode_to_vec(),
            )
        },
    );
}

/// `p`'s entry for friend `who` set to `intimacy`, if they have one.
fn set_on(p: &mut PlayerState, who: u32, intimacy: u32, uow: &mut UnitOfWork) {
    if let Some(mut f) = p.record::<pb::FriendBriefInfo>(System::Friends, FRIEND, who.into()) {
        f.friend_intimacy = intimacy;
        p.put_record(System::Friends, FRIEND, who.into(), &f, uow);
    }
}

/// Friends on both sides, the application answered; they hear of it.
fn befriend() -> (Side, Side) {
    use FriendListType::*;
    let mine = Side::default().add(Friend).remove(Apply).remove(Black);
    let theirs = Side::default()
        .add(Friend)
        .remove(Apply)
        .notice(FriendHandleType::Add);
    (mine, theirs)
}

pub fn add(ctx: &mut Ctx, req: pb::FriendAddReq) -> HandlerResult {
    moderation::allowed(ctx, PenaltyKind::FriendAdd, Status::FriendAddFail)?;
    let me = ctx.player.id();
    let limits = limits(ctx);
    change(
        ctx,
        "FriendAddReq",
        req.player_id,
        move |mine, theirs| {
            let other = req.player_id;
            ensure!(
                !mine.friends.contains(&other),
                Status::FriendExist,
                "already friends"
            );
            ensure!(
                !theirs.blocked.contains(&me),
                Status::FriendBlack,
                "they blocked me"
            );
            ensure!(
                !theirs.applied.contains(&me),
                Status::FriendApplyExist,
                "already applied to them"
            );
            both_have_room(mine, theirs, &limits)?;
            if mine.applied.contains(&other) {
                // They applied first: this answers it, though not from the list of applications.
                let (mine, theirs) = befriend();
                let mine = mine.notice(FriendHandleType::Add);
                return Ok((mine.notice(FriendHandleType::Apply), theirs));
            }
            ensure!(
                theirs.applied.len() < limits.applications,
                Status::FriendApplyLimit,
                "their applications are full"
            );
            let mine = Side::default().remove(FriendListType::Black);
            let theirs = Side::default()
                .add(FriendListType::Apply)
                .notice(FriendHandleType::Apply);
            Ok((mine, theirs))
        },
        |status| pb::FriendAddRsp { status },
    );
    Ok(())
}

pub fn handle(ctx: &mut Ctx, req: pb::FriendHandleReq) -> HandlerResult {
    let limits = limits(ctx);
    change(
        ctx,
        "FriendHandleReq",
        req.player_id,
        move |mine, theirs| {
            ensure!(
                mine.applied.contains(&req.player_id),
                Status::FriendNotApply,
                "no application from them"
            );
            if !req.is_agree {
                return Ok((
                    Side::default().remove(FriendListType::Apply),
                    Side::default(),
                ));
            }
            both_have_room(mine, theirs, &limits)?;
            Ok(befriend())
        },
        |status| pb::FriendHandleRsp { status },
    );
    Ok(())
}

pub fn delete(ctx: &mut Ctx, req: pb::FriendDelReq) -> HandlerResult {
    change(
        ctx,
        "FriendDelReq",
        req.player_id,
        move |mine, _| {
            ensure!(
                mine.friends.contains(&req.player_id),
                Status::FriendNotExist,
                "not a friend"
            );
            let mine = Side::default().remove(FriendListType::Friend);
            let theirs = Side::default()
                .remove(FriendListType::Friend)
                .notice(FriendHandleType::Del);
            Ok((mine, theirs))
        },
        |status| pb::FriendDelRsp { status },
    );
    Ok(())
}

pub fn block(ctx: &mut Ctx, req: pb::FriendBlackReq) -> HandlerResult {
    use FriendListType::*;
    // No source for a block list limit (the client has none): a safety cap at the friend limit.
    let max = limits(ctx).friends;
    change(
        ctx,
        "FriendBlackReq",
        req.player_id,
        move |mine, _| {
            if req.is_remove {
                return Ok((Side::default().remove(Black), Side::default()));
            }
            ensure!(
                mine.blocked.len() < max || mine.blocked.contains(&req.player_id),
                Status::FriendLimit,
                "my block list is full ({max})"
            );
            let were_friends = mine.friends.contains(&req.player_id);
            let mine = Side::default().add(Black).remove(Friend).remove(Apply);
            let mut theirs = Side::default().remove(Friend).remove(Apply);
            if were_friends {
                theirs = theirs.notice(FriendHandleType::Del);
            }
            Ok((mine, theirs))
        },
        |status| pb::FriendBlackRsp { status },
    );
    Ok(())
}

/// Read the other player's lists, `decide`, then change both sides and answer with `rsp`.
fn change<R: MsgId + 'static>(
    ctx: &mut Ctx,
    req: &'static str,
    other: u32,
    decide: impl FnOnce(&Lists, &Lists) -> Decision + Send + 'static,
    rsp: fn(i32) -> R,
) {
    if other == ctx.player.id() {
        let r = Refused::new(Status::BadReq, "that is myself");
        return ctx.refused(req, r, rsp);
    }
    if let Some(p) = ctx.others.get(&other) {
        let theirs = Lists::of(p);
        return decided(ctx, req, other, &theirs, decide, rsp);
    }
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move {
            store
                .call(move |db| match db.player(other)? {
                    Some(_) => Ok(Some(db.records(other, System::Friends)?)),
                    None => Ok(None),
                })
                .await
        },
        move |game: &mut Game, rows| {
            // They may have logged in meanwhile: then their lists in memory are the current ones.
            let theirs = match (game.players.get(&other), rows) {
                (Some(p), _) => Ok(Some(Lists::of(p))),
                (None, Ok(rows)) => Ok(rows.map(|r| Lists::from_rows(&r))),
                (None, Err(e)) => Err(e.to_string()),
            };
            game.with_ctx(sid, pkt, |ctx| {
                let why = match theirs {
                    Ok(Some(theirs)) => return decided(ctx, req, other, &theirs, decide, rsp),
                    Ok(None) => Refused::new(
                        Status::PlayerNotFound,
                        format!("player {other} is no Bugfield player"),
                    ),
                    Err(e) => Refused::new(
                        Status::Fail,
                        format!("reading player {other}'s friends: {e}"),
                    ),
                };
                ctx.refused(req, why, rsp);
            });
        },
    );
}

fn handle_notice(t: FriendHandleType, who: u32) -> pb::FriendHandleNotice {
    pb::FriendHandleNotice {
        status: Status::Ok as i32,
        r#type: t as i32,
        target_player_id: who,
    }
}

fn decided<R: MsgId + 'static>(
    ctx: &mut Ctx,
    req: &'static str,
    other: u32,
    theirs: &Lists,
    decide: impl FnOnce(&Lists, &Lists) -> Decision,
    rsp: fn(i32) -> R,
) {
    let (mine, theirs) = match decide(&Lists::of(ctx.player), theirs) {
        Ok(sides) => sides,
        Err(r) => return ctx.refused(req, r, rsp),
    };
    mine.apply_to(ctx.player, other, &mut ctx.uow);
    ctx.reply(&rsp(Status::Ok as i32));
    for &t in &mine.notices {
        ctx.notify(&handle_notice(t, other));
    }
    if mine.add.contains(&FriendListType::Friend) {
        // The other side's quests are not counted: their side changes where they are.
        quests::on(ctx, quests::Event::FriendMade);
    }
    log!(
        ctx.shared.log,
        "friend",
        msg = req,
        player = ctx.player.id(),
        other = other,
        notices = (theirs.notices.iter().map(|n| n.as_str_name())).collect::<Vec<_>>()
    );
    let me = ctx.player.id();
    let side = theirs.clone();
    others::change(
        ctx,
        other,
        "friend",
        move |ctx| {
            theirs.apply_to(ctx.player, me, &mut ctx.uow);
            for &t in &theirs.notices {
                ctx.notify(&handle_notice(t, me));
            }
        },
        move |db| {
            db.transaction(|db| {
                for &t in &side.remove {
                    db.delete_record(other, System::Friends, t as i64, me.into())?;
                }
                let entry = pb::FriendBriefInfo::default().encode_to_vec();
                for &t in &side.add {
                    db.put_record(other, System::Friends, t as i64, me.into(), &entry)?;
                }
                Ok(())
            })
        },
    );
}
