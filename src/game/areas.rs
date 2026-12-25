//! A field's areas and their terminals: opening an area, its missions and its levels.
//!
//!   AreaUnlockReq{areaId}      -> {area}: logging in at an area's terminal opens it (AreaState
//!                                 Unlock) in the scene whose Area row lists it. Refused: no such
//!                                 area CFG_NOT_FOUND; the player in another scene BAD_REQ, open
//!                                 or not; an area already open AREA_ALREADY_UNLOCK.
//!   AreaCloseReq{areaId}       -> {area as it is (closed, level 1, if not listed)}: the
//!                                 client's approach to a closed area's terminal; no such area
//!                                 or another scene's BAD_REQ.
//!
//! The scene data lists open areas only: a closed one is not listed (the client draws every
//! terminal from its tables and asks on approach only for those it is not told are open).
//!   AreaAchieveListReq{areaId} -> {areaId, achieves}: the missions of the area's level and how
//!                                 far each is; an area the tables don't know BAD_REQ.
//!   AreaLevelUpReq{areaId}     -> {area at its next level, items: the level's reward (`REWARD`,
//!                                 `LAST_REWARD`), achieves: the next level's missions}.
//!                                 Refused: an
//!                                 area not open (or none named) AREA_NOT_UNLOCK, at its last
//!                                 level AREA_LEVEL_LIMIT, a mission not done
//!                                 AREA_LEVEL_QUEST_NOT_FINISH.
//!
//! Every area sent lists what raising it from its level pays (AreaData.items: `dress`).
//!
//! A mission counts what its area holds (gamedata::areas::Holds) that the player has in that
//! scene: collectibles found, scenic spots discovered, speed challenges done, puzzles won;
//! stopped at its target.

use prost::Message;

use super::{Ctx, HandlerResult, challenge, inventory, puzzles, quests, refuse, scene};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::areas::Holds;
use crate::gamedata::quests::Condition;
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EMissionType, area_data::AreaState};

/// What raising an area a level pays (item, count): player EXP, item 102 and gold; to its last
/// level item 192 in place of the gold. Alike for every area.
const REWARD: &[(u32, i64)] = &[(1, 300), (102, 10), (101, 1000)];
const LAST_REWARD: &[(u32, i64)] = &[(1, 300), (102, 10), (192, 20)];

/// What raising the area from this level pays (empty at its last level).
fn reward(data: &GameData, area_id: u32, level: u32) -> &'static [(u32, i64)] {
    let rises = |level| !data.area_missions.achieves(area_id, level).is_empty();
    match (rises(level), rises(level + 1)) {
        (false, _) => &[],
        (true, true) => REWARD,
        (true, false) => LAST_REWARD,
    }
}

/// An area as it is sent: with what its next level pays.
pub fn dress(data: &GameData, area: &mut pb::AreaData) {
    area.items = (reward(data, area.area_id, area.level.max(1)).iter())
        .map(|&(item_id, num)| pb::BaseItem { item_id, num })
        .collect();
}

/// The scene whose Area row lists the area: the first that does, as field 6, which the game never
/// opened, lists field 3's areas as its own.
pub fn scene_of(data: &GameData, area_id: u32) -> Option<u32> {
    (data.areas.iter())
        .filter(|(_, areas)| areas.contains(&area_id))
        .map(|(scene, _)| *scene)
        .min()
}

/// The player's data of a scene (empty if never there).
fn scene_data(ctx: &Ctx, scene_id: u32) -> pb::SceneData {
    (ctx.player.scene(scene_id))
        .and_then(|s| pb::SceneData::decode(s.data.as_slice()).ok())
        .unwrap_or_default()
}

/// How many of a scene's areas the player opened.
pub(super) fn open_in(ctx: &Ctx, scene_id: u32) -> usize {
    let open = |a: &&pb::AreaData| a.area_state == AreaState::Unlock as i32;
    scene_data(ctx, scene_id).areas.iter().filter(open).count()
}

/// How many of a scene's scenic spots the player discovered.
pub(super) fn spots_in(ctx: &Ctx, scene_id: u32) -> usize {
    (scene_data(ctx, scene_id).flags.iter())
        .filter(|f| discovered(f))
        .count()
}

fn discovered(f: &pb::FlagBattleData) -> bool {
    f.r#type == EMissionType::ScenicSpot as i32 && f.finish_times > 0
}

/// How far a mission is: what its area holds of its kind that the player has, up to its target.
fn mission_count(ctx: &Ctx, d: &pb::SceneData, c: &Condition) -> u64 {
    let (Some(&area), Some(what)) = (c.params.first(), Holds::of_kind(c.kind)) else {
        return 0;
    };
    let Some(ids) = ctx.data().area_missions.holds(area, what) else {
        return 0;
    };
    let has = |id: &u32| match what {
        Holds::Collection(kind) => {
            (d.collections.iter()).any(|col| col.r#type == kind && col.item_map.contains_key(id))
        }
        Holds::Scenic => (d.flags.iter()).any(|f| f.battle_id == *id && discovered(f)),
        Holds::Challenge => challenge::has(ctx.player, *id),
        Holds::Riddle => puzzles::has(ctx.player, *id),
    };
    (ids.iter().filter(|id| has(id)).count() as u64).min(u64::from(c.count))
}

/// The missions of an area's level, each with how far it is, and whether all are done.
fn missions(ctx: &Ctx, d: &pb::SceneData, area_id: u32, level: u32) -> (Vec<pb::Achieve>, bool) {
    let data = ctx.data();
    let mut done = true;
    let achieves = (data.area_missions.achieves(area_id, level).iter())
        .map(|&achieve_id| {
            let c = data.area_missions.conditions.get(&achieve_id);
            let count = c.map_or(0, |c| mission_count(ctx, d, c));
            done &= c.is_some_and(|c| count >= u64::from(c.count));
            pb::Achieve { achieve_id, count }
        })
        .collect();
    (achieves, done)
}

pub fn unlock(ctx: &mut Ctx, req: pb::AreaUnlockReq) -> HandlerResult {
    let id = req.area_id;
    let Some(scene_id) = scene_of(ctx.data(), id) else {
        return refuse(Status::CfgNotFound, format!("no area {id}"));
    };
    let here = ctx.player.row.scene_id;
    ensure!(
        scene_id == here,
        Status::BadReq,
        "area {id} is in scene {scene_id}, the player in {here}"
    );
    let open = |a: &pb::AreaData| a.area_id == id && a.area_state == AreaState::Unlock as i32;
    ensure!(
        !scene_data(ctx, scene_id).areas.iter().any(open),
        Status::AreaAlreadyUnlock,
        "area {id} is open"
    );
    let mut area = pb::AreaData::default();
    scene::update_data(ctx, scene_id, |d| {
        let i = match d.areas.iter().position(|a| a.area_id == id) {
            Some(i) => i,
            None => {
                d.areas.push(pb::AreaData {
                    area_id: id,
                    level: 1,
                    ..Default::default()
                });
                d.areas.len() - 1
            }
        };
        d.areas[i].area_state = AreaState::Unlock as i32;
        area = d.areas[i].clone();
    });
    log!(
        ctx.shared.log,
        "area-unlocked",
        player = ctx.player.id(),
        scene = scene_id,
        area = id
    );
    quests::on(ctx, quests::Event::AreaUnlock(scene_id));
    dress(ctx.data(), &mut area);
    ctx.reply(&pb::AreaUnlockRsp {
        status: Status::Ok as i32,
        area: Some(area),
    });
    Ok(())
}

/// The client asks when its player comes up to the terminal of an area it takes as closed, and
/// plays the area's arrival line (AreaVoice NearVoice) on the reply.
pub fn approach(ctx: &mut Ctx, req: pb::AreaCloseReq) -> HandlerResult {
    let id = req.area_id;
    let Some(scene_id) = scene_of(ctx.data(), id) else {
        return refuse(Status::BadReq, format!("no area {id}"));
    };
    let here = ctx.player.row.scene_id;
    ensure!(
        scene_id == here,
        Status::BadReq,
        "area {id} is in scene {scene_id}, the player in {here}"
    );
    let mut area = (scene_data(ctx, scene_id).areas.into_iter())
        .find(|a| a.area_id == id)
        .unwrap_or(pb::AreaData {
            area_id: id,
            level: 1,
            ..Default::default()
        });
    dress(ctx.data(), &mut area);
    ctx.reply(&pb::AreaCloseRsp {
        status: Status::Ok as i32,
        area: Some(area),
    });
    Ok(())
}

/// The area's level is the player's scene data's (1 for an area not listed there, as a whole
/// event map).
pub fn list(ctx: &mut Ctx, req: pb::AreaAchieveListReq) -> HandlerResult {
    let area_id = req.area_id;
    ensure!(
        ctx.data().area_missions.has_area(area_id),
        Status::BadReq,
        "no area {area_id}"
    );
    let d = scene_of(ctx.data(), area_id)
        .map(|s| scene_data(ctx, s))
        .unwrap_or_default();
    let level = (d.areas.iter())
        .find(|a| a.area_id == area_id)
        .map_or(1, |a| a.level.max(1));
    let (achieves, _) = missions(ctx, &d, area_id, level);
    ctx.reply(&pb::AreaAchieveListRsp {
        status: Status::Ok as i32,
        area_id,
        achieves,
    });
    Ok(())
}

pub fn level_up(ctx: &mut Ctx, req: pb::AreaLevelUpReq) -> HandlerResult {
    let area_id = req.area_id;
    let scene_id = scene_of(ctx.data(), area_id);
    let d = scene_id.map(|s| scene_data(ctx, s)).unwrap_or_default();
    let (Some(scene_id), Some(area)) = (
        scene_id,
        (d.areas.iter()).find(|a| a.area_id == area_id && a.area_state == AreaState::Unlock as i32),
    ) else {
        return refuse(Status::AreaNotUnlock, format!("area {area_id} is not open"));
    };
    let level = area.level.max(1);
    ensure!(
        !ctx.data().area_missions.achieves(area_id, level).is_empty(),
        Status::AreaLevelLimit,
        "area {area_id} is at its last level, {level}"
    );
    let (_, done) = missions(ctx, &d, area_id, level);
    ensure!(
        done,
        Status::AreaLevelQuestNotFinish,
        "area {area_id} level {level}: a mission is not done"
    );
    let items = inventory::grant(
        ctx,
        reward(ctx.shared.data.clone().as_ref(), area_id, level),
    )?;
    let mut area = pb::AreaData::default();
    scene::update_data(ctx, scene_id, |d| {
        if let Some(a) = d.areas.iter_mut().find(|a| a.area_id == area_id) {
            a.level = level + 1;
            area = a.clone();
        }
    });
    dress(ctx.data(), &mut area);
    log!(
        ctx.shared.log,
        "area-level-up",
        player = ctx.player.id(),
        scene = scene_id,
        area = area_id,
        level = level + 1
    );
    let (achieves, _) = missions(ctx, &scene_data(ctx, scene_id), area_id, level + 1);
    ctx.reply(&pb::AreaLevelUpRsp {
        status: Status::Ok as i32,
        area: Some(area),
        items,
        achieves,
    });
    quests::on(ctx, quests::Event::AreaLevelUp);
    Ok(())
}
