//! Gathering: flowers, wood, stone, insects, water and seaside pickings at the scenes' nodes.
//!
//!   GatherReq{gatherItem{index, reward, isLucky}} -> one of the reward's entries (GatherReward;
//!       a lucky gather, which the client rolled, one of its Lucky entries: 3 instead of 1),
//!       nothing spent (the PackNotice lists only the gathered item). In a field it waits in
//!       the exploration bag (game::temp_pack), in the plaza it goes straight into the bag. In a
//!       Resource Field (game::field_keys) it counts for that field, which has an allowance of
//!       its own, and for the visit, in place of the group; the exploration bag takes any number
//!       of slots. The reply: {index, items, groupGatherLimit{gatherLimit},
//!       sceneGatherLimit{sceneId, [the type's limit]}}; the bag's PackNotice follows.
//!   Each scene allows a number of gathers a day per gather type, and of those a number of lucky
//!   ones (gamedata::gathering). GatherLimit: gatherType; gatherNum = every gather of that type
//!   ever made there (it grows past the day's allowance); gatherLimitNum / luckyGatherLimitNum =
//!   today's (the client shows the allowance minus these). The group's limits (group 0, all
//!   scenes) carry today's count in both numbers. A gather past the day's allowance, or a lucky
//!   gather past the lucky allowance, is GATHER_LIMIT.  The days start at 04:00 server time
//!   (game::periods).
//!   GatherSceneLimitRecoveryNotice at login: every scene's limits.
//!
//! A gather counts for the gathered item's handbook conditions (game::life; gathering has no
//! level quests, and no LifeProficiencyNotice).
//!
//! The seaside's nodes need no tool (Reward::needs_tool). At any other, GATHER_WEAPON_NOT_WEAR
//! when no one in the team wears a gathering tool. The exact rule would be the tool held by the
//! character who is out, but only scene sync while playing reports it, so the team's tools stand
//! in, and a client whose character holds one is never refused. The tool's type is not matched to
//! the node: the types differ per tool (gloves are 4, 19 and 21) and the client maps them itself.
//!
//! Not built: the gathering skills' effects, the mid-session GatherSceneLimitRecoveryNotice at
//! the day's start, the gathering battles (BattleGather), and achievements counting gathers
//! (AchieveNotice after some).

use super::periods::Period;
use super::{Ctx, HandlerResult, field_keys, inventory, life, quests, refuse, temp_pack};
use crate::ensure;
use crate::gamedata::PLAZA;
use crate::proto::pb::LifeType;
use crate::proto::{Status, pb};
use crate::store::System;

/// Records of `System::Life`: a scene's limit per type (id = scene * 10 + type) and the group's
/// (id = type), each a GatherLimit.
pub const SCENE: i64 = 20;
pub const GROUP: i64 = 21;
/// The day the "today" numbers count (its start, unix seconds).
const DAY: &str = "gather_day";

/// A new day: every scene's and the group's today numbers start again from 0.
fn roll_day(ctx: &mut Ctx) {
    let day = Period::Day.start(ctx);
    if ctx.player.counter(DAY) == day {
        return;
    }
    for kind in [SCENE, GROUP] {
        for id in ctx.player.record_ids(System::Life, kind) {
            if let Some(mut l) = ctx.player.record::<pb::GatherLimit>(System::Life, kind, id) {
                (l.gather_limit_num, l.lucky_gather_limit_num) = (0, 0);
                ctx.player
                    .put_record(System::Life, kind, id, &l, &mut ctx.uow);
            }
        }
    }
    ctx.player.set_counter(DAY, day, &mut ctx.uow);
}

fn limit(ctx: &Ctx, kind: i64, id: i64, gather_type: u32) -> pb::GatherLimit {
    ctx.player
        .record(System::Life, kind, id)
        .unwrap_or(pb::GatherLimit {
            gather_type,
            ..Default::default()
        })
}

pub fn gather(ctx: &mut Ctx, req: pb::GatherReq) -> HandlerResult {
    let Some(node) = req.gather_item else {
        return refuse(Status::BadReq, "no gather item");
    };
    let data = ctx.shared.data.clone();
    let Some(reward) = u32::try_from(node.reward)
        .ok()
        .and_then(|r| data.gathering.rewards.get(&r))
    else {
        return refuse(
            Status::CfgNotFound,
            format!("no gather reward {}", node.reward),
        );
    };
    // The exact rule is the tool held by the character who is out, but the server only knows what
    // the team wears, so the gather is refused only when no one in the team wears any tool.
    let tooled = ctx
        .player
        .team()
        .into_iter()
        .filter_map(|c| ctx.player.character(c))
        .any(|c| c.gather_weapon != 0);
    ensure!(
        tooled || !reward.needs_tool,
        Status::GatherWeaponNotWear,
        "no one in the team wears a gathering tool"
    );
    let key_field = field_keys::level(ctx);
    let scene = key_field.unwrap_or(ctx.player.row.scene_id);
    let gather_type = reward.kind;
    let Some(&(allowed, lucky_allowed)) = data
        .gathering
        .allowance(scene)
        .and_then(|a| a.get(gather_type as usize))
    else {
        return refuse(
            Status::CfgNotFound,
            format!("scene {scene} has no gathering of type {gather_type}"),
        );
    };
    roll_day(ctx);
    let scene_id = i64::from(scene) * 10 + i64::from(gather_type);
    let mut here = limit(ctx, SCENE, scene_id, gather_type);
    let visit = ctx
        .session
        .dungeon_run
        .visit
        .filter(|_| key_field.is_some());
    let mut group = match &visit {
        Some(v) => v.gathered[gather_type as usize],
        None => limit(ctx, GROUP, gather_type.into(), gather_type),
    };
    if let Some(v) = &visit {
        let given = data
            .gathering
            .layout(v.layout)
            .map_or(0, |l| l[gather_type as usize].0);
        ensure!(
            group.gather_limit_num < given,
            Status::GatherLimit,
            "layout {} type {gather_type}: {} of {given} this visit",
            v.layout,
            group.gather_limit_num
        );
    }
    ensure!(
        here.gather_limit_num < allowed,
        Status::GatherLimit,
        "scene {scene} type {gather_type}: {} of {allowed} today",
        here.gather_limit_num
    );
    ensure!(
        !node.is_lucky || here.lucky_gather_limit_num < lucky_allowed,
        Status::GatherLimit,
        "scene {scene} type {gather_type}: {} lucky of {lucky_allowed} today",
        here.lucky_gather_limit_num
    );
    let entries = if node.is_lucky {
        &reward.lucky
    } else {
        &reward.plain
    };
    ensure!(
        !entries.is_empty(),
        Status::CfgNotFound,
        "gather reward {} has no {} entry",
        node.reward,
        if node.is_lucky { "lucky" } else { "plain" }
    );
    let (item, count) = entries[rand::random_range(0..entries.len())];
    let Some(tag) = data.items.tag(item) else {
        return refuse(Status::CfgNotFound, format!("no item {item}"));
    };
    let field = scene != PLAZA && ctx.session.dungeon_id == 0;
    let info = inventory::stack_info(item, tag, count);
    let items = if (field || key_field.is_some()) && temp_pack::waits(&info) {
        temp_pack::check_room(ctx, std::slice::from_ref(&info))?;
        vec![temp_pack::put(ctx, info)?]
    } else {
        inventory::grant(ctx, &[(item, count)])?
    };
    for l in [&mut here, &mut group] {
        l.gather_limit_num += 1;
        l.lucky_gather_limit_num += u32::from(node.is_lucky);
    }
    here.gather_num += 1;
    group.gather_num = group.gather_limit_num;
    ctx.player
        .put_record(System::Life, SCENE, scene_id, &here, &mut ctx.uow);
    match &mut ctx.session.dungeon_run.visit {
        Some(v) if key_field.is_some() => v.gathered[gather_type as usize] = group,
        _ => {
            let id = gather_type.into();
            (ctx.player).put_record(System::Life, GROUP, id, &group, &mut ctx.uow);
        }
    }
    if let Some(recipe) = data
        .life
        .skill(LifeType::Gathering)
        .and_then(|s| s.recipes.get(&item))
    {
        let made = life::Event::Made {
            recipe,
            ok: true,
            material: false,
        };
        life::on(ctx, LifeType::Gathering, made);
    }
    let n = u32::try_from(count).unwrap_or(0);
    quests::on(
        ctx,
        quests::Event::Gather {
            tool: gather_type,
            item,
            n,
        },
    );
    ctx.reply(&pb::GatherRsp {
        status: Status::Ok as i32,
        index: node.index,
        items,
        group_gather_limit: Some(pb::GroupGatherLimit {
            gather_group_id: visit.map_or(0, |v| v.layout),
            gather_limit: Some(group),
        }),
        scene_gather_limit: Some(pb::SceneGatherLimit {
            scene_id: scene,
            gather_limits: vec![here],
        }),
        item_level: 0,
    });
    Ok(())
}

/// Every scene's limits (GatherSceneLimitRecoveryNotice, at login).
pub fn limits_notice(ctx: &mut Ctx) -> pb::GatherSceneLimitRecoveryNotice {
    roll_day(ctx);
    let mut scenes: Vec<pb::SceneGatherLimit> = Vec::new();
    for id in ctx.player.record_ids(System::Life, SCENE) {
        let Some(l) = ctx
            .player
            .record::<pb::GatherLimit>(System::Life, SCENE, id)
        else {
            continue;
        };
        let scene_id = (id / 10) as u32;
        match scenes.iter_mut().find(|s| s.scene_id == scene_id) {
            Some(s) => s.gather_limits.push(l),
            None => scenes.push(pb::SceneGatherLimit {
                scene_id,
                gather_limits: vec![l],
            }),
        }
    }
    pb::GatherSceneLimitRecoveryNotice {
        status: Status::Ok as i32,
        scene_gather_limits: scenes,
    }
}
