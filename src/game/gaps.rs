//! Gaps (Interval*): what an investigation sometimes uncovers (game::investigations). The finder
//! opens it, friends join, and once its time is over everyone in it has a reward.
//!
//!   SelfIntervalInitReq{}   -> the player's own: {} none; {intervalId, endTime} found, to be opened
//!                              by then; {isStart, interval} opened, until its reward is had
//!   FriendIntervalInitReq{} -> friendInfos: friends' gaps still open, those the player is in too;
//!                              joinInfos: finished ones the player joined and has no reward of yet
//!   IntervalStartReq{}      -> {exploreId, finishTime}, for the opener's Stamina. None found FAIL,
//!                              found too long ago INTERVAL_OVERDUE.
//!   IntervalJoinReq{friendId, intervalParam: its createTime}
//!                           -> {exploreId, finishTime}, for a member's Stamina; it takes
//!                              `join_percent` off the time left. FRIEND_NOT_EXIST,
//!                              INTERVAL_NOT_EXISTS, INTERVAL_FINISH, in it already BAD_REQ.
//!   IntervalQuickReq{}      -> {exploreId, finishTime}: the player's own is done now, for
//!                              Starstones by the whole minutes left. None open FAIL.
//!   IntervalRewardReq{friendId (or the player), intervalParam}
//!                           -> {friendId, exploreId, rewards}. Not in it INTERVAL_NOT_EXISTS, still
//!                              open INTERVAL_NOT_FINISH, had already AlreadyGotReward.
//!   IntervalChangeNotice{playerId (its owner), intervalId, finishTime}: to the others in a gap when
//!                              its end moves.
//!
//! A finished gap whose reward is not claimed by the next game day (04:00) pays by mail (template
//! 6), at the first login of that day or online across it.
//!
//! A player has one gap of their own at a time: until its reward is had, or a found one is too old,
//! investigations uncover no other. The gaps are the world's, in memory and in tables of their own.

use std::collections::{BTreeMap, HashMap};

use super::investigations::{price, unlocked};
use super::{Ctx, HandlerResult, Refused, friend, friendship, inventory, mail, periods, refuse};
use crate::ensure;
use crate::gamedata::investigations::Gap;
use crate::log;
use crate::log::unix_ms;
use crate::proto::Status;
use crate::proto::pb;
use crate::store::{FoundGap, GapMember, OpenGap};

const REWARD_MAIL: u32 = 6;
const RECRUIT_TICKET: u32 = 104;
/// The keys of the resource fields of spring, autumn, summer and winter.
const SEASON_KEYS: std::ops::RangeInclusive<u32> = 711..=714;

/// Every gap, found or opened.
#[derive(Debug, Default)]
pub struct Gaps {
    found: HashMap<u32, FoundGap>,
    /// By owner and when they opened it.
    open: BTreeMap<(u32, i64), OpenGap>,
}

impl Gaps {
    pub fn new(found: Vec<FoundGap>, open: Vec<OpenGap>) -> Self {
        Self {
            found: found.into_iter().map(|g| (g.player_id, g)).collect(),
            open: (open.into_iter())
                .map(|g| ((g.owner, g.opened), g))
                .collect(),
        }
    }

    /// The gap a player opened and has not had the reward of.
    fn own(&self, player: u32) -> Option<&OpenGap> {
        (self.open.range((player, i64::MIN)..=(player, i64::MAX)))
            .map(|(_, g)| g)
            .find(|g| unrewarded(g, player))
    }

    /// The gaps finished by `now` that a player is in and has not had the reward of.
    fn owed(&self, player: u32, now: i64) -> impl Iterator<Item = &OpenGap> {
        (self.open.values()).filter(move |g| g.finish <= now && unrewarded(g, player))
    }
}

fn member(gap: &OpenGap, player: u32) -> Option<&GapMember> {
    gap.members.iter().find(|m| m.player_id == player)
}

fn unrewarded(gap: &OpenGap, player: u32) -> bool {
    member(gap, player).is_some_and(|m| !m.rewarded)
}

/// The tables of a gap that is in the world.
fn table(ctx: &Ctx, id: u32) -> Result<Gap, Refused> {
    match ctx.data().investigations.gaps.get(&id) {
        Some(gap) => Ok(gap.clone()),
        None => refuse(Status::CfgNotFound, format!("no gap {id} in the tables")),
    }
}

/// Keeps a gap as it is now, in the world and the database.
fn keep(ctx: &mut Ctx, gap: OpenGap) {
    ctx.world
        .gaps
        .open
        .insert((gap.owner, gap.opened), gap.clone());
    ctx.uow.push(move |db| db.put_open_gap(&gap));
}

/// Tells the others in a gap its new end.
fn tell(ctx: &mut Ctx, gap: &OpenGap) {
    let notice = pb::IntervalChangeNotice {
        status: Status::Ok as i32,
        player_id: gap.owner,
        interval_id: gap.gap,
        finish_time: gap.finish,
    };
    let me = ctx.player.id();
    for m in gap.members.iter().filter(|m| m.player_id != me) {
        ctx.world.tell(m.player_id, &notice);
    }
}

/// An investigation is over: whether it uncovered this gap.
pub(super) fn look(ctx: &mut Ctx, id: u32, now: i64) -> Option<u32> {
    let me = ctx.player.id();
    let gaps = &ctx.world.gaps;
    if gaps.own(me).is_some() || gaps.found.get(&me).is_some_and(|g| g.until > now) {
        return None;
    }
    if !happens(ctx.shared.settings.gaps.found_percent) {
        return None;
    }
    let stays = ctx.data().investigations.gaps.get(&id)?.stays;
    let found = FoundGap {
        player_id: me,
        gap: id,
        until: now + stays * 1000,
    };
    ctx.world.gaps.found.insert(me, found);
    ctx.uow.push(move |db| db.put_found_gap(found));
    Some(id)
}

fn happens(percent: f64) -> bool {
    rand::random_range(0.0..100.0) < percent
}

/// A gap as the client has it, the players in it by `cards`.
fn shown(gap: &OpenGap, cards: &HashMap<u32, pb::PlayerBriefInfo>) -> pb::IntervalInfo {
    let member = |m: &GapMember| {
        let card = cards.get(&m.player_id);
        pb::FriendIntervalInfo {
            player_id: m.player_id,
            nick_name: card.map(|c| c.nick_name.clone()).unwrap_or_default(),
            head: card.map_or(0, |c| c.head),
            join_time: m.joined,
            is_reward: m.rewarded,
        }
    };
    pb::IntervalInfo {
        interval_id: gap.gap,
        finish_time: gap.finish,
        player_id: gap.owner,
        create_time: gap.opened,
        member: gap.members.iter().map(member).collect(),
    }
}

/// `then` with the cards of everyone in these gaps.
fn with_cards<'g>(
    ctx: &mut Ctx,
    gaps: impl IntoIterator<Item = &'g OpenGap>,
    then: impl FnOnce(&mut Ctx, HashMap<u32, pb::PlayerBriefInfo>) + Send + 'static,
) {
    let members = gaps.into_iter().flat_map(|g| &g.members);
    let mut ids: Vec<u32> = members.map(|m| m.player_id).collect();
    ids.sort_unstable();
    ids.dedup();
    friend::cards(ctx, ids, move |ctx, cards| {
        let cards = cards.into_iter().flatten().map(|c| (c.player_id, c));
        then(ctx, cards.collect());
    });
}

pub fn own(ctx: &mut Ctx, _req: pb::SelfIntervalInitReq) -> HandlerResult {
    let me = ctx.player.id();
    if let Some(gap) = ctx.world.gaps.own(me).cloned() {
        with_cards(ctx, [&gap.clone()], move |ctx, cards| {
            ctx.reply(&pb::SelfIntervalInitRsp {
                status: Status::Ok as i32,
                is_start: true,
                interval: Some(shown(&gap, &cards)),
                ..Default::default()
            });
        });
        return Ok(());
    }
    let now = unix_ms();
    let found = ctx.world.gaps.found.get(&me).filter(|g| g.until > now);
    ctx.reply(&pb::SelfIntervalInitRsp {
        status: Status::Ok as i32,
        interval_id: found.map_or(0, |g| g.gap),
        end_time: found.map_or(0, |g| g.until),
        ..Default::default()
    });
    Ok(())
}

pub fn of_friends(ctx: &mut Ctx, _req: pb::FriendIntervalInitReq) -> HandlerResult {
    let (me, now) = (ctx.player.id(), unix_ms());
    let open = ctx.world.gaps.open.values();
    let running: Vec<OpenGap> = open
        .filter(|g| g.finish > now && friendship::is_friend(ctx.player, g.owner))
        .cloned()
        .collect();
    let owed = ctx.world.gaps.owed(me, now);
    let finished: Vec<OpenGap> = owed.filter(|g| g.owner != me).cloned().collect();
    let both = [running.as_slice(), &finished].concat();
    with_cards(ctx, both.iter(), move |ctx, cards| {
        let all = |gaps: &[OpenGap]| gaps.iter().map(|g| shown(g, &cards)).collect();
        ctx.reply(&pb::FriendIntervalInitRsp {
            status: Status::Ok as i32,
            friend_infos: all(&running),
            join_infos: all(&finished),
        });
    });
    Ok(())
}

pub fn start(ctx: &mut Ctx, _req: pb::IntervalStartReq) -> HandlerResult {
    unlocked(ctx)?;
    let (me, now) = (ctx.player.id(), unix_ms());
    let Some(found) = ctx.world.gaps.found.get(&me).copied() else {
        return refuse(Status::Fail, "no gap found to open");
    };
    ensure!(
        found.until > now,
        Status::IntervalOverdue,
        "the gap found is gone"
    );
    let table = table(ctx, found.gap)?;
    let (item, opener, _) = table.cost;
    inventory::spend(ctx, &[(item, opener)])?;
    ctx.world.gaps.found.remove(&me);
    ctx.uow.push(move |db| db.remove_found_gap(me));
    let gap = OpenGap {
        owner: me,
        opened: now,
        gap: found.gap,
        finish: now + table.seconds * 1000,
        members: vec![GapMember {
            player_id: me,
            joined: now,
            rewarded: false,
        }],
    };
    ctx.reply(&pb::IntervalStartRsp {
        status: Status::Ok as i32,
        explore_id: gap.gap,
        finish_time: gap.finish,
    });
    keep(ctx, gap);
    Ok(())
}

/// The gap a request names: its owner, and when they opened it.
fn named(ctx: &Ctx, owner: u32, opened: &str) -> Result<OpenGap, Refused> {
    let gap = (opened.parse().ok()).and_then(|at| ctx.world.gaps.open.get(&(owner, at)));
    match gap {
        Some(gap) => Ok(gap.clone()),
        None => refuse(
            Status::IntervalNotExists,
            format!("player {owner} has no gap opened at {opened:?}"),
        ),
    }
}

pub fn join(ctx: &mut Ctx, req: pb::IntervalJoinReq) -> HandlerResult {
    unlocked(ctx)?;
    let (me, now, owner) = (ctx.player.id(), unix_ms(), req.friend_id);
    ensure!(
        friendship::is_friend(ctx.player, owner),
        Status::FriendNotExist,
        "player {owner} is no friend"
    );
    let mut gap = named(ctx, owner, &req.interval_param)?;
    ensure!(
        gap.finish > now,
        Status::IntervalFinish,
        "the gap is finished"
    );
    ensure!(
        member(&gap, me).is_none(),
        Status::BadReq,
        "the player is in the gap"
    );
    let (item, _, joiner) = table(ctx, gap.gap)?.cost;
    inventory::spend(ctx, &[(item, joiner)])?;
    gap.finish -= (gap.finish - now) * ctx.data().investigations.join_percent / 100;
    gap.members.push(GapMember {
        player_id: me,
        joined: now,
        rewarded: false,
    });
    ctx.reply(&pb::IntervalJoinRsp {
        status: Status::Ok as i32,
        explore_id: gap.gap,
        finish_time: gap.finish,
        ..Default::default()
    });
    tell(ctx, &gap);
    keep(ctx, gap);
    Ok(())
}

pub fn hurry(ctx: &mut Ctx, _req: pb::IntervalQuickReq) -> HandlerResult {
    let now = unix_ms();
    let Some(mut gap) = ctx.world.gaps.own(ctx.player.id()).cloned() else {
        return refuse(Status::Fail, "no gap of the player's is open");
    };
    ensure!(
        gap.finish > now,
        Status::IntervalFinish,
        "the gap is finished"
    );
    let (item, count) = price(table(ctx, gap.gap)?.hurry, gap.finish, now);
    if count > 0 {
        inventory::spend(ctx, &[(item, count)])?;
    }
    gap.finish = now;
    ctx.reply(&pb::IntervalQuickRsp {
        status: Status::Ok as i32,
        explore_id: gap.gap,
        finish_time: gap.finish,
    });
    tell(ctx, &gap);
    keep(ctx, gap);
    Ok(())
}

/// What a gap pays the player: an item of each group of its pool, the season's keys and the
/// Recruit Ticket by their chances.
fn pay(ctx: &Ctx, gap: &OpenGap) -> Result<Vec<(u32, i64)>, Refused> {
    let (items, settings) = (&ctx.data().items, &ctx.shared.settings.gaps);
    let pool = table(ctx, gap.gap)?.reward(gap.owner == ctx.player.id());
    let row = &ctx.player.row;
    let groups = items
        .pool_groups(pool, ctx.player.profile.world_level)
        .iter();
    Ok(groups
        .filter_map(|&group| items.roll_group(group, row.level, &|_| true))
        .filter(|(item, _)| match *item {
            RECRUIT_TICKET => happens(settings.ticket_percent),
            item if SEASON_KEYS.contains(&item) => happens(settings.key_percent),
            _ => true,
        })
        .collect())
}

/// The player has had a gap's reward: it goes with the last one's.
fn rewarded(ctx: &mut Ctx, mut gap: OpenGap) {
    let me = ctx.player.id();
    for m in gap.members.iter_mut().filter(|m| m.player_id == me) {
        m.rewarded = true;
    }
    if gap.members.iter().any(|m| !m.rewarded) {
        return keep(ctx, gap);
    }
    let (owner, opened) = (gap.owner, gap.opened);
    ctx.world.gaps.open.remove(&(owner, opened));
    ctx.uow.push(move |db| db.remove_open_gap(owner, opened));
}

pub fn reward(ctx: &mut Ctx, req: pb::IntervalRewardReq) -> HandlerResult {
    let (me, owner) = (ctx.player.id(), req.friend_id);
    let gap = named(ctx, owner, &req.interval_param)?;
    let Some(mine) = member(&gap, me) else {
        return refuse(Status::IntervalNotExists, "the player is not in the gap");
    };
    ensure!(
        !mine.rewarded,
        Status::AlreadyGotReward,
        "the gap's reward is had"
    );
    ensure!(
        gap.finish <= unix_ms(),
        Status::IntervalNotFinish,
        "the gap is still open"
    );
    let gains = pay(ctx, &gap)?;
    let rewards = inventory::grant(ctx, &gains)?;
    log!(
        ctx.shared.log,
        "gap-reward",
        player = me,
        owner = owner,
        gap = gap.gap,
        items = gains
    );
    ctx.reply(&pb::IntervalRewardRsp {
        status: Status::Ok as i32,
        friend_id: owner,
        explore_id: gap.gap,
        rewards,
    });
    rewarded(ctx, gap);
    Ok(())
}

/// A new game day: the gaps finished before it and not claimed pay by mail.
pub(super) fn new_day(ctx: &mut Ctx) {
    let (me, now) = (ctx.player.id(), unix_ms());
    let (tz, today) = (
        i64::from(ctx.shared.settings.time_zone),
        periods::today(ctx),
    );
    let before = |g: &&OpenGap| periods::day_number(g.finish.div_euclid(1000), tz) < today;
    let owed: Vec<OpenGap> = (ctx.world.gaps.owed(me, now).filter(before).cloned()).collect();
    for gap in owed {
        let Ok(items) = pay(ctx, &gap) else {
            continue; // Of a gap the tables have no more
        };
        mail::send_template(ctx, REWARD_MAIL, &items, now / 1000);
        rewarded(ctx, gap);
    }
}
