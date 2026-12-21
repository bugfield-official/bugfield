//! Plaza likes: a visitor likes the plaza they stand in, a limited number of times a day for each
//! plaza.
//!
//!   DoLikesReq{} (in another player's plaza) -> {leftLikeNums: likes left for this plaza today,
//!     likeNums: the plaza's likes now}; none left TIPS_LIKES_NUM_LIMIT; anywhere else BAD_REQ.
//!   GardenLikeRecordReq -> the players who liked the player's own plaza most, SHOWN at most, each
//!     with all their likes for it, most first (of equal ones the lower player id), and their name,
//!     picture and badge as they are now.
//! The day's likes: GlobalConfig HomeLikesNum (10) and the Making skill that gives more (effect
//! 20, "You can give N more Likes each day": 34300, +2 to +17), for each plaza (the client's text
//! says a day; they run out per plaza); the days start at 04:00 server time.
//!
//! While anyone is in a plaza, its count is kept by its channel (every visitor adds to the same
//! one), starting from the owner's stored count (their plaza's SceneGardenData.likesNum, their
//! main data's gardenLikesNum) when the first visitor comes; each like stores the new count back
//! on the owner (game::others). A visitor's scene data carries leftLikeNum for that plaza (none
//! in their own). Records: the likes a player gave, Gardens kind LIKES_DAY + the game day, id =
//! the plaza's owner (GardenLikeRecordInfo{owner, likeNum}).
//!
//! The owner gets something for each like, once (game::others::once). Online: 5 Wish Fragments
//! per like, with no limit (game::play_rewards), shown alone; the new total goes with the
//! owner's next own PackNotice. Offline: the like goes in their plaza inbox, with every visit
//! (game::visits). At their next login the inbox becomes the "visits and Likes" mail (Mail 11,
//! content "<visits>_<likes>", e.g. 43_183, kept 30 days, sent first thing after logging in), if
//! anything happened.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use prost::Message;

use super::{
    Ctx, Game, HandlerResult, friend, inventory, life, mail, others, periods, play_rewards, quests,
    refuse, scene,
};
use crate::gamedata::PLAZA;
use crate::log::unix_now;
use crate::proto::pb::LifeType;
use crate::proto::{Status, pb};
use crate::store::System;
use crate::{ensure, log};

const LIKES_DAY: i64 = 100_000;
/// How many players the like records show.
const SHOWN: usize = 100;
/// The "visits and Likes" mail, and how long it is kept.
const REPORT_MAIL: u32 = 11;
const REPORT_KEEP_DAYS: u32 = 30;
/// The shipped GlobalConfig HomeLikesNum, used if the config lacks it.
const BASE_LIKES: i64 = 10;
/// The Making skill effect that gives more likes a day (its SpellParam1: how many).
const MORE_LIKES: u32 = 20;

fn today_kind(ctx: &Ctx) -> i64 {
    LIKES_DAY + periods::today(ctx)
}

/// How many likes the player may give each plaza a day.
fn daily_likes(ctx: &Ctx) -> i64 {
    let base = ctx
        .data()
        .items
        .global_number("HomeLikesNum")
        .unwrap_or(BASE_LIKES);
    let more: f64 = life::skill_effects(ctx.player, ctx.data(), LifeType::Making)
        .iter()
        .filter(|e| e.0 == MORE_LIKES)
        .map(|e| e.1)
        .sum();
    base + more as i64
}

fn given_today(ctx: &Ctx, owner: u32) -> i64 {
    ctx.player
        .record::<pb::GardenLikeRecordInfo>(System::Gardens, today_kind(ctx), owner.into())
        .map_or(0, |r| r.like_num.into())
}

/// Likes the player has left for `owner`'s plaza today.
fn left(ctx: &Ctx, owner: u32) -> i64 {
    (daily_likes(ctx) - given_today(ctx, owner)).max(0)
}

/// The plaza's likes in a scene data the player is shown: the channel's count (the owner's
/// stored one for the first visitor) and, in someone else's plaza, the likes left there.
pub fn show(ctx: &mut Ctx, owner: u32, garden: &mut pb::SceneGardenData) {
    let key = (PLAZA, owner);
    match ctx.world.plaza_likes(key) {
        Some(likes) => garden.likes_num = likes,
        None => ctx.world.set_plaza_likes(key, garden.likes_num),
    }
    garden.left_like_num = if owner == ctx.player.id() {
        0
    } else {
        left(ctx, owner) as u32
    };
}

pub fn like(ctx: &mut Ctx, _req: pb::DoLikesReq) -> HandlerResult {
    let me = ctx.player.id();
    let owner = match ctx.world.location(me) {
        Some((PLAZA, owner)) if owner != me && !ctx.world.is_public(owner) => owner,
        place => {
            return refuse(
                Status::BadReq,
                format!("not in another player's plaza: {place:?}"),
            );
        }
    };
    let (daily, given) = (daily_likes(ctx), given_today(ctx, owner));
    ensure!(
        given < daily,
        Status::TipsLikesNumLimit,
        "{given} of {daily} likes given to {owner}'s plaza today"
    );
    let key = (PLAZA, owner);
    let likes = ctx.world.plaza_likes(key).unwrap_or(0) + 1;
    ctx.world.set_plaza_likes(key, likes);
    let record = pb::GardenLikeRecordInfo {
        player_id: owner,
        like_num: (given + 1) as u32,
        ..Default::default()
    };
    let day = today_kind(ctx);
    ctx.player
        .put_record(System::Gardens, day, owner.into(), &record, &mut ctx.uow);
    ctx.reply(&pb::DoLikesRsp {
        status: Status::Ok as i32,
        left_like_nums: (daily - given - 1) as u32,
        like_nums: likes,
    });
    quests::on(ctx, quests::Event::PlazaLiked);
    log!(
        ctx.shared.log,
        "plaza-liked",
        player = me,
        owner = owner,
        likes = likes
    );
    others::once(ctx, owner, "plaza-like-reward", pay, move |db| {
        db.add_to_plaza_inbox(owner, 0, 1)
    });
    others::change(
        ctx,
        owner,
        "plaza-like",
        move |ctx| store(ctx, likes),
        move |db| {
            db.transaction(|db| {
                if let Some(mut row) = db.scene_row(owner, PLAZA)? {
                    let mut data = pb::SceneData::decode(row.data.as_slice()).unwrap_or_default();
                    data.scene_garden_data.get_or_insert_default().likes_num = likes;
                    row.data = data.encode_to_vec();
                    db.put_scene(owner, &row)?;
                }
                if let Some(p) = db.player(owner)? {
                    let mut main =
                        pb::PlayerMainDataRsp::decode(p.profile.as_slice()).unwrap_or_default();
                    main.garden_likes_num = likes as u32;
                    db.set_profile(owner, &main.encode_to_vec())?;
                }
                Ok(())
            })
        },
    );
    Ok(())
}

/// The owner's stored count: their plaza's garden data and their main data.
fn store(ctx: &mut Ctx, likes: i64) {
    scene::update_data(ctx, PLAZA, |d| {
        d.scene_garden_data.get_or_insert_default().likes_num = likes;
    });
    ctx.player.profile.garden_likes_num = likes as u32;
    ctx.player.save_profile(&mut ctx.uow);
}

pub fn records(ctx: &mut Ctx, _req: pb::GardenLikeRecordReq) -> HandlerResult {
    let owner = ctx.player.id();
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move {
            store
                .call(move |db| db.records_under(System::Gardens, LIKES_DAY, owner.into()))
                .await
        },
        move |game: &mut Game, given| {
            let top = most_likes(given.unwrap_or_default());
            game.with_ctx(sid, pkt, move |ctx| show_records(ctx, top));
        },
    );
    Ok(())
}

/// The players who gave most, from what each gave a day: (player, all their likes).
fn most_likes(given: Vec<(u32, Vec<u8>)>) -> Vec<(u32, u32)> {
    let mut by_player: BTreeMap<u32, u32> = BTreeMap::new();
    for (player, day) in given {
        let day = pb::GardenLikeRecordInfo::decode(day.as_slice()).unwrap_or_default();
        *by_player.entry(player).or_default() += day.like_num;
    }
    let mut all: Vec<(u32, u32)> = by_player.into_iter().collect();
    all.sort_by_key(|(_, likes)| Reverse(*likes));
    all.truncate(SHOWN);
    all
}

fn show_records(ctx: &mut Ctx, top: Vec<(u32, u32)>) {
    let ids = top.iter().map(|(player, _)| *player).collect();
    friend::cards(ctx, ids, move |ctx, cards| {
        let record = (top.into_iter().zip(cards))
            .filter_map(|((player_id, like_num), card)| {
                let card = card?;
                Some(pb::GardenLikeRecordInfo {
                    player_id,
                    name: card.nick_name,
                    head: card.head,
                    like_num,
                    team_leader_badge: card.team_leader_badge,
                    ..Default::default()
                })
            })
            .collect();
        ctx.reply(&pb::GardenLikeRecordRsp {
            status: Status::Ok as i32,
            record,
        });
    });
}

/// An online owner's reward for a like (game::play_rewards), shown alone.
fn pay(ctx: &mut Ctx) {
    if play_rewards::liked(ctx) {
        inventory::show_later(ctx);
    }
}

/// At login, after PlayerLoginRsp: what happened in the player's plaza while they
/// were offline, as the "visits and Likes" mail, if anything did. Only what is reported leaves
/// the inbox; a like that came in meanwhile waits for the next login.
pub fn report(ctx: &mut Ctx) {
    let Some((visits, likes)) = ctx.player.plaza_inbox.take() else {
        return;
    };
    let owner = ctx.player.id();
    ctx.uow
        .push(move |db| db.take_from_plaza_inbox(owner, visits, likes));
    let mail = pb::MailBriefData {
        mail_id: mail::next_id(ctx),
        model_id: REPORT_MAIL,
        send_time: unix_now(),
        content_type: pb::MailContentType::TextId as i32,
        content: format!("{visits}_{likes}"),
        overdue_day: REPORT_KEEP_DAYS,
        ..Default::default()
    };
    mail::put_and_notify(ctx, mail);
}
