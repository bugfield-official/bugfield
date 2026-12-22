//! Fishing (gamedata::fishing has the tables and the numbers no table has).
//!
//!   FishingReq{fishing_box_id (bait), fishing_rod_id (the rod's weapon id), fishing_pond_id}
//!     -> at once {fishingEventResult{costEndurance, fishingEventList [{ID, index}], costTime,
//!        fishInfos [{ID, length}]}}: the whole cast is decided now; nothing is paid yet.
//!        IS_FISHING while a cast waits; CFG_NOT_FOUND for no such pond (an empty request);
//!        ITEM_NOT_ENOUGH without the bait, the rod or the cast's cost (FishingLevel
//!        NeedItemID / Count: one crafting coin); LifeLvNotEnough for bait above the fishing
//!        level (Lv.N bait: level 2N-1, Lv.5 also 7, as the bait texts say).
//!   costTime seconds later the server itself pushes FishingResultNotice{items: the bait's and
//!   the coin's new totals, then each catch (its amount)}, then the bag's PackNotice: the bait
//!   and the cost are paid then (a cancelled cast costs nothing).
//!   FishingReq{is_cancel} -> {isCancel}: the waiting cast is dropped, unpaid.
//!
//! A cast: first its events, each by its own chance (a wear event adds 5 wear, a catch-chance
//! event adds its Param1 when that raises the chance, an extra-catch event gives a second
//! catch). Then the catch chance (0.6, plus the Luck skill, plus events) and, with a catch,
//! Windfall's chance of one more. A catch is drawn among the fish the fishing level allows,
//! the fish the bait favours weighted x8 and the size skills adding their share; its length is
//! evenly spread over its range. The wear follows what was caught, and the wait is a base of
//! 6-24 s less the Mastery skill, rounded down. The rod is never worn in the bag;
//! costEndurance is the cast's report only.
//! Each catch counts for the fishing level quests and the fish's handbook (game::life), also by
//! its size class, a miss for the failed ones, and every cast for those by day or by night (when
//! it was cast).
//! A paid cast may give Wish Fragments as its result comes (game::play_rewards).
//!
//! A learnt skill with an event (210/220/230: the size masteries) shows it now and then.
//!
//! Not built: fish-type events (200's variants, no effect), the
//! special bait's own fish (Grain Rain).

use super::{Ctx, Game, HandlerResult, PlayerState, inventory, life, play_rewards, quests, scene};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::fishing::{
    BASE_CATCH, EVENT_CHANCES, FAVOURED, Fish, SKILL_EVENT_CHANCE, WAIT_S, wait_s,
};
use crate::log::unix_ms;
use crate::proto::pb::{EBagItemTag, LifeType};
use crate::proto::{Status, pb};

/// A cast waiting for its result (in the session: a disconnect drops it, unpaid).
#[derive(Debug, Clone)]
pub struct Cast {
    pub due_ms: i64,
    pub bait: u32,
    pub cost: Option<(u32, i64)>,
    /// What was caught: (item, length).
    pub catches: Vec<(u32, f32)>,
    /// Cast by day, not by night.
    pub day: bool,
}

/// Skill effects (NewLifeSpellEffectType) of the fishing skills.
const LUCK: u32 = 11;
/// Windfall: its chance of one more catch.
const WINDFALL: u32 = 12;
const MASTERY: u32 = 13;
/// Small / Medium / Large Fish Mastery: +Param1 of that size's share.
const SIZE_MASTERY: [(u32, u32); 3] = [(14, 1), (15, 2), (16, 3)];
/// ELifeFishEventType
const WEAR_EVENT: u32 = 0;
const CHANCE_EVENT: u32 = 2;
const EXTRA_EVENT: u32 = 3;
/// Param1: the skill it shows.
const SKILL_EVENT: u32 = 4;

pub fn fishing(ctx: &mut Ctx, req: pb::FishingReq) -> HandlerResult {
    if req.is_cancel {
        ctx.session.fishing = None;
        ctx.reply(&pb::FishingRsp {
            status: Status::Ok as i32,
            is_cancel: true,
            ..Default::default()
        });
        return Ok(());
    }
    ensure!(
        ctx.session.fishing.is_none(),
        Status::IsFishing,
        "a cast is waiting"
    );
    let data = ctx.shared.data.clone();
    let f = &data.fishing;
    ensure!(
        f.ponds.contains(&req.fishing_pond_id),
        Status::CfgNotFound,
        "no pond {}",
        req.fishing_pond_id
    );
    let level = life::base(ctx.player, LifeType::Fishing).level;
    let bait = req.fishing_box_id;
    ensure!(
        data.items.tag(bait) == Some(EBagItemTag::Baitbox as i32) && ctx.player.count(bait) > 0,
        Status::ItemNotEnough,
        "no bait {bait}"
    );
    let bait_level = data.items.quality(bait) + 1;
    let needs = (2 * bait_level - 1).min(7);
    ensure!(
        level >= needs,
        Status::LifeLvNotEnough,
        "bait Lv.{bait_level} needs fishing level {needs}, has {level}"
    );
    ensure!(
        ctx.player.count(req.fishing_rod_id) > 0,
        Status::ItemNotEnough,
        "no rod {}",
        req.fishing_rod_id
    );
    super::stamina::refill_energy(ctx)?; // A player online across the reset
    let cost = f.cast_cost.get(&level).copied().filter(|c| c.1 > 0);
    if let Some((item, n)) = cost {
        ensure!(
            ctx.player.count(item) >= n,
            Status::ItemNotEnough,
            "a cast costs {n} of {item}"
        );
    }
    let skills = life::skill_effects(ctx.player, &data, LifeType::Fishing);
    let (rsp, catches) = roll(&data, level, bait_level, &skills);
    ctx.session.fishing = Some(Cast {
        due_ms: unix_ms() + i64::from(rsp.cost_time) * ctx.world.settings.fishing_ms_per_s as i64,
        bait,
        cost,
        catches,
        day: scene::is_day(scene::tod_time()),
    });
    ctx.reply(&pb::FishingRsp {
        status: Status::Ok as i32,
        is_cancel: false,
        fishing_event_result: Some(rsp),
    });
    Ok(())
}

/// One cast decided: what the client is told now, and what is caught.
fn roll(
    data: &GameData,
    level: u32,
    bait_level: u32,
    skills: &[(u32, f64)],
) -> (pb::FishingEventResult, Vec<(u32, f32)>) {
    let f = &data.fishing;
    let effect = |e: u32| skills.iter().filter(|s| s.0 == e).map(|s| s.1).sum::<f64>();
    let mut events = Vec::new();
    let (mut wear, mut chance, mut extra) = (0u32, BASE_CATCH + effect(LUCK), 0);
    for &(id, p) in &EVENT_CHANCES {
        let Some(items) = f.events.get(&id).filter(|i| !i.is_empty()) else {
            continue;
        };
        if !rand::random_bool(p) {
            continue;
        }
        let item = items[rand::random_range(0..items.len())];
        match item.kind {
            WEAR_EVENT if item.param < 0.0 => wear += (-item.param).round() as u32,
            // 100/3 (-0.2, "you cast too hard, and the bait's gone") lowers nothing, and the
            // cast pays one bait as any cast.
            CHANCE_EVENT if item.param > 0.0 => chance += item.param,
            EXTRA_EVENT => extra += item.param.max(0.0).round() as usize,
            _ => {}
        }
        events.push(pb::FishingEventMsg {
            id,
            index: item.index,
        });
    }
    events.extend(skill_events(data, skills));
    let mut catches = Vec::new();
    if rand::random_bool(chance.clamp(0.0, 1.0)) {
        if rand::random_bool(effect(WINDFALL).clamp(0.0, 1.0)) {
            extra += 1;
        }
        for _ in 0..1 + extra {
            if let Some(fish) = pick(&f.fish, level, bait_level, skills) {
                let length = fish.min + rand::random::<f64>() * (fish.max - fish.min);
                wear += fish.wear();
                catches.push((fish.id, length as f32));
            }
        }
    }
    let rsp = pb::FishingEventResult {
        cost_endurance: wear,
        fishing_event_list: events,
        cost_time: wait_s(rand::random_range(WAIT_S), effect(MASTERY)),
        fish_infos: catches
            .iter()
            .map(|&(id, length)| pb::FishData { id, length })
            .collect(),
    };
    (rsp, catches)
}

/// The skill events of a cast: each learnt skill's by its chance. Only a message: catches are
/// the same sizes with and without them.
fn skill_events(data: &GameData, skills: &[(u32, f64)]) -> Vec<pb::FishingEventMsg> {
    let Some(table) = data.life.skill(LifeType::Fishing) else {
        return vec![];
    };
    let learnt = |skill: u32| {
        table
            .skills
            .get(&skill)
            .and_then(|levels| levels.first())
            .is_some_and(|l| skills.iter().any(|s| s.0 == l.effect))
    };
    let mut events: Vec<pb::FishingEventMsg> = data
        .fishing
        .events
        .iter()
        .filter_map(|(&id, items)| {
            let item = items.first().filter(|i| i.kind == SKILL_EVENT)?;
            let fires = learnt(item.param as u32) && rand::random_bool(SKILL_EVENT_CHANCE);
            fires.then_some(pb::FishingEventMsg {
                id,
                index: item.index,
            })
        })
        .collect();
    events.sort_by_key(|e| e.id);
    events
}

/// A catch among the fish the level allows: the bait's favourites `FAVOURED` times, a size
/// skill adding its share to that size.
pub fn pick<'a>(
    fish: &'a [Fish],
    level: u32,
    bait_level: u32,
    skills: &[(u32, f64)],
) -> Option<&'a Fish> {
    let weight = |x: &Fish| {
        let favoured = if x.favoured_bait() == bait_level {
            FAVOURED
        } else {
            1.0
        };
        let size: f64 = SIZE_MASTERY
            .iter()
            .filter(|(_, s)| *s == x.size)
            .flat_map(|(e, _)| skills.iter().filter(move |k| k.0 == *e))
            .map(|k| k.1)
            .sum();
        favoured * (1.0 + size)
    };
    let allowed: Vec<&Fish> = fish.iter().filter(|x| x.need_level <= level).collect();
    let total: f64 = allowed.iter().map(|x| weight(x)).sum();
    let mut at = rand::random::<f64>() * total;
    for x in &allowed {
        at -= weight(x);
        if at <= 0.0 {
            return Some(x);
        }
    }
    allowed.last().copied()
}

/// Pay and deliver every cast that is due (each game round).
pub fn finish_due(game: &mut Game) {
    let now = unix_ms();
    let due: Vec<_> = game
        .sessions
        .iter()
        .filter(|(_, s)| s.fishing.as_ref().is_some_and(|c| c.due_ms <= now))
        .map(|(id, _)| *id)
        .collect();
    for sid in due {
        game.with_ctx(sid, None, |ctx| {
            ctx.request = "FishingResult";
            if let Some(cast) = ctx.session.fishing.take() {
                deliver(ctx, cast);
            }
        });
    }
}

fn deliver(ctx: &mut Ctx, cast: Cast) {
    let costs: Vec<(u32, i64)> = std::iter::once((cast.bait, 1)).chain(cast.cost).collect();
    if let Err(r) = inventory::spend(ctx, &costs) {
        // The bait or coin went in the meantime: the cast ends with nothing.
        crate::log!(
            ctx.shared.log,
            "fishing-unpaid",
            player = ctx.player.id(),
            why = r.why,
            at = r.place()
        );
        ctx.notify(&pb::FishingResultNotice {
            status: Status::Ok as i32,
            items: vec![],
        });
        return;
    }
    let data = ctx.shared.data.clone();
    let mut items: Vec<pb::ItemDetail> = costs
        .iter()
        .map(|&(item, _)| total(ctx.player, &data, item))
        .collect();
    let gains: Vec<(u32, i64)> = cast.catches.iter().map(|&(id, _)| (id, 1)).collect();
    match inventory::grant(ctx, &gains) {
        Ok(got) => items.extend(got),
        Err(r) => {
            crate::log!(
                ctx.shared.log,
                "fishing-ungranted",
                player = ctx.player.id(),
                why = r.why,
                at = r.place()
            )
        }
    }
    let recipes = data.life.skill(LifeType::Fishing).map(|s| &s.recipes);
    if cast.catches.is_empty() {
        life::on(ctx, LifeType::Fishing, life::Event::Failed);
    }
    for &(id, _) in &cast.catches {
        quests::on(ctx, quests::Event::Fished(id));
        if let Some(recipe) = recipes.and_then(|r| r.values().find(|r| r.result == id)) {
            let made = life::Event::Made {
                recipe,
                ok: true,
                material: false,
            };
            life::on(ctx, LifeType::Fishing, made);
        }
        if let Some(fish) = data.fishing.fish.iter().find(|f| f.id == id) {
            life::on(ctx, LifeType::Fishing, life::Event::CaughtSize(fish.size));
        }
    }
    life::on(ctx, LifeType::Fishing, life::Event::Cast { day: cast.day });
    play_rewards::fished(ctx);
    ctx.notify(&pb::FishingResultNotice {
        status: Status::Ok as i32,
        items,
    });
}

/// An item's new total, as the result lists the bait and the coin.
fn total(p: &PlayerState, data: &GameData, item: u32) -> pb::ItemDetail {
    let tag = data.items.tag(item).unwrap_or_default();
    inventory::detail(inventory::stack_info(item, tag, p.count(item)))
}
