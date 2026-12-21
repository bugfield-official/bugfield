//! Friends: the player's friend list, applications and block list, and other players' cards.
//! Changing them is game::friendship, what a player notes about a friend game::friend_info; the
//! wish list is not built yet.
//!
//! A friend is a Bugfield player (friends.id references players, migration 16). The stored
//! row keeps only the relationship (alias, tag, intimacy, background); the friend's own card
//! (PlayerBriefInfo) is built from their player, main data and team leader (whose badge it
//! shows): from memory while they are online, else from the database, so it is always current.
//!
//!   FriendReq{type}           -> the list of that type, each with the friend's current card
//!   OtherPlayerInfoReq{id}    -> any Bugfield player's card (and the relationship, if a friend);
//!                                someone who is no Bugfield player: PLAYER_NOT_FOUND
//!   FriendSearchReq{name}     -> the player of that exact name (the search box asks for a name)
//!                                and how they stand to the searcher; an empty search or a name
//!                                no player has: PLAYER_NOT_FOUND
//!   WishListByFriendIdReq     -> no wishes
//!   SelfIntervalInitReq,
//!   FriendIntervalInitReq     -> no "interval" (timed friend event) running

use super::{Ctx, Game, HandlerResult, Refused, friendship, refuse};
use crate::proto::{Message, Status, pb};
use crate::store::{PlayerRow, System};

/// An online player's card, from their state.
pub fn brief(p: &super::state::PlayerState) -> pb::PlayerBriefInfo {
    card(&p.row, &p.profile, p.leader(), true)
}

/// The badge a player shows (on their card, by their chat lines): their team leader's.
pub fn badge(leader: Option<&pb::Character>) -> u32 {
    leader
        .and_then(|c| c.character_appearance.as_ref())
        .map_or(0, |a| a.badge)
}

/// A player's card, as others are shown it: from their row, their main data and their team
/// leader.
fn card(
    p: &PlayerRow,
    main: &pb::PlayerMainDataRsp,
    leader: Option<&pb::Character>,
    online: bool,
) -> pb::PlayerBriefInfo {
    pb::PlayerBriefInfo {
        player_id: p.player_id,
        nick_name: p.name.clone(),
        level: p.level,
        head: p.head,
        team_leader_badge: badge(leader),
        // When an offline player left, in ms (the client shows how long ago); none for
        // someone online.
        last_login_time: if online { 0 } else { p.last_login.unwrap_or(0) },
        is_online: online,
        sign: p.sign.clone(),
        create_time: p.created as u32,
        player_label: p.label,
        character_id: p.team[0],
        sex: main.sex,
        phone_background: main.phone_background,
        phone_case: main.phone_case,
        avatar_frame: main.appearance.as_ref().map_or(0, |a| a.avatar_frame),
        garden_like_num: main.garden_likes_num.into(),
        birthday: if main.is_hide_birthday {
            String::new()
        } else {
            main.birthday.clone()
        },
        hide_value: main.hide_value,
        ..Default::default()
    }
}

/// How another player stands to this one, then `then` with it: a friend, blocked, applied to
/// (APPLY: they hold the player's application; the client shows it as "Request Sent",
/// UI_Root_PlayerMenu_5, and keeps Add Friend shown, which then gets FRIEND_APPLY_EXIST), or
/// none. An application they sent the player is not a status (it is on the player's own
/// Apply list).
fn with_status(
    ctx: &mut Ctx,
    id: u32,
    then: impl FnOnce(&mut Ctx, pb::FriendStatus) + Send + 'static,
) {
    use pb::{FriendListType as List, FriendStatus as S};
    let has = |list: List| {
        ctx.player
            .record::<()>(System::Friends, list as i64, id.into())
            .is_some()
    };
    if has(List::Friend) {
        then(ctx, S::Friend)
    } else if has(List::Black) {
        then(ctx, S::Black)
    } else if id == ctx.player.id() {
        then(ctx, S::None)
    } else {
        friendship::applied_to(ctx, id, move |ctx, applied| {
            then(ctx, if applied { S::Apply } else { S::None })
        })
    }
}

/// The cards of these players: online ones (the player too) from memory now, the others from
/// the database, then `then` with all of them (None for an id that is no player).
pub(super) fn cards(
    ctx: &mut Ctx,
    ids: Vec<u32>,
    then: impl FnOnce(&mut Ctx, Vec<Option<pb::PlayerBriefInfo>>) + Send + 'static,
) {
    let known: Vec<Option<pb::PlayerBriefInfo>> = ids
        .iter()
        .map(|id| {
            if *id == ctx.player.id() {
                Some(brief(ctx.player))
            } else {
                ctx.others.get(id).map(brief)
            }
        })
        .collect();
    let offline: Vec<u32> = ids
        .iter()
        .zip(&known)
        .filter(|(_, k)| k.is_none())
        .map(|(id, _)| *id)
        .collect();
    if offline.is_empty() {
        return then(ctx, known);
    }
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move {
            store
                .call(move |db| {
                    offline
                        .into_iter()
                        .map(|id| {
                            let Some(r) = db.player(id)? else {
                                return Ok((id, None));
                            };
                            let leader = db.character(id, r.team[0])?;
                            Ok((id, Some((r, leader))))
                        })
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .await
        },
        move |game: &mut Game, rows| {
            let rows = rows.unwrap_or_default();
            let mut known = known;
            for (slot, id) in known.iter_mut().zip(&ids) {
                if slot.is_none() {
                    *slot = rows
                        .iter()
                        .find(|(i, _)| i == id)
                        .and_then(|(_, r)| r.as_ref())
                        .map(|(r, leader)| {
                            let main = pb::PlayerMainDataRsp::decode(r.profile.as_slice());
                            let leader = leader
                                .as_deref()
                                .and_then(|b| pb::Character::decode(b).ok());
                            card(r, &main.unwrap_or_default(), leader.as_ref(), false)
                        });
                }
            }
            game.with_ctx(sid, pkt, |ctx| then(ctx, known));
        },
    );
}

pub fn list(ctx: &mut Ctx, req: pb::FriendReq) -> HandlerResult {
    let kind = i64::from(req.r#type);
    let ids: Vec<u32> = ctx
        .player
        .record_ids(System::Friends, kind)
        .into_iter()
        .map(|i| i as u32)
        .collect();
    let rels: Vec<pb::FriendBriefInfo> = ids
        .iter()
        .map(|&id| {
            ctx.player
                .record::<pb::FriendBriefInfo>(System::Friends, kind, id.into())
                .unwrap_or_default()
        })
        .collect();
    cards(ctx, ids, move |ctx, cards| {
        let info = rels
            .into_iter()
            .zip(cards)
            .filter_map(|(rel, card)| {
                Some(pb::FriendBriefInfo {
                    info: Some(card?),
                    ..rel
                })
            })
            .collect();
        ctx.reply(&pb::FriendRsp {
            status: Status::Ok as i32,
            info,
        });
    });
    Ok(())
}

pub fn other_player(ctx: &mut Ctx, req: pb::OtherPlayerInfoReq) -> HandlerResult {
    let id = req.player_id;
    let rel = ctx.player.record::<pb::FriendBriefInfo>(
        System::Friends,
        pb::FriendListType::Friend as i64,
        id.into(),
    );
    with_status(ctx, id, move |ctx, status| {
        cards(ctx, vec![id], move |ctx, mut cards| {
            let Some(card) = cards.pop().flatten() else {
                let r = Refused::new(
                    Status::PlayerNotFound,
                    format!("player {id} is no Bugfield player"),
                );
                return ctx.refused("OtherPlayerInfoReq", r, |status| pb::OtherPlayerInfoRsp {
                    status,
                    ..Default::default()
                });
            };
            let rel = rel.unwrap_or_default();
            ctx.reply(&pb::OtherPlayerInfoRsp {
                status: Status::Ok as i32,
                other_info: Some(card),
                friend_status: status as i32,
                alias: rel.alias,
                friend_tag: rel.friend_tag,
                friend_background: rel.friend_background,
                ..Default::default() // friend_intimacy stays out of the card
            });
        });
    });
    Ok(())
}

pub fn search(ctx: &mut Ctx, req: pb::FriendSearchReq) -> HandlerResult {
    let name = req.search_args.trim();
    let Some(id) = (ctx.world.by_name(name))
        .filter(|_| !name.is_empty())
        .map(|k| k.player_id)
    else {
        return refuse(Status::PlayerNotFound, format!("no player called {name:?}"));
    };
    with_status(ctx, id, move |ctx, status| {
        cards(ctx, vec![id], move |ctx, mut cards| {
            ctx.reply(&pb::FriendSearchRsp {
                status: Status::Ok as i32,
                data: cards.pop().flatten(),
                friend_status: status as i32,
            });
        });
    });
    Ok(())
}

pub fn wish_list(ctx: &mut Ctx, _req: pb::WishListByFriendIdReq) -> HandlerResult {
    ctx.reply(&pb::WishListByFriendIdRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}

pub fn self_interval(ctx: &mut Ctx, _req: pb::SelfIntervalInitReq) -> HandlerResult {
    ctx.reply(&pb::SelfIntervalInitRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}

pub fn friend_interval(ctx: &mut Ctx, _req: pb::FriendIntervalInitReq) -> HandlerResult {
    ctx.reply(&pb::FriendIntervalInitRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}
