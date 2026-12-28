//! Life skills: per life type the level and proficiency, the skills, and the conditions that
//! pay proficiency and the handbook's rewards (gamedata::life).
//!
//!   GetLifeInfoReq{type}        -> that type's base info, skills and conditions; a type never
//!                                  practised: level 1 and nothing else
//!   GetLifeSkillReq{type}       -> its skills; GetLifeAchieveReq{type} -> its conditions
//!   GetOneTypeLifePictorialBookCountReq{type} -> how many of each thing were made (caught,
//!                                  gathered): the handbook's counts
//!   LifeLeveUpReq{type}         -> the next level for the level's proficiency (10000) and its
//!                                  cost; proficiency starts again from 0 (the reply has none).
//!                                  ProficiencyNotEnough short of it, LifeMaxLv on the last level
//!                                  (gathering has one)
//!   LifeSkillLevelUpReq{type, skill} -> the skill's next level, its cost paid, studied from now
//!                                  for the level's time (startStudyTime = now; -1 once done);
//!                                  shown at the level below while studied.
//!                                  PlayerLifeSkillNotExist, LifeSkillMaxLv, LifeLvNotEnough (the
//!                                  life level it needs), CantLearningTwoSkill while any study
//!                                  runs (the same skill's too).  SkillAlreadyStudy and IsLearning
//!                                  are never sent.
//!                                  {is_force_study}: the study finished now for its time left
//!                                  (`finish_now_cost`) -> lv done, startStudyTime -1, items = what
//!                                  the level gives; BAD_REQ for a skill not being studied; both
//!                                  echo is_force_study.  Both replies list only that skill.
//!   a study whose time is up       -> LifeSkillLevelUpNotice{the skills it finished, items}:
//!                                  checked each round, and once after main data for studies
//!                                  that ended while offline
//!
//! Every learned skill level gives its stat item (gamedata::life SkillLevel::gives) when its
//! study is done.
//!   GetLifeAchievementRewardReq{achieve_id, type} -> every finished handbook condition of the
//!                                  type not yet rewarded is paid at once (one request, several
//!                                  ids); BAD_REQ with none
//!
//! What a player does is an `Event` (`on`): it counts for the conditions of the type's current
//! level (each completion of a level quest pays its proficiency, `limit` completions at most;
//! LifeProficiencyNotice before the reply) and for the thing's handbook conditions.
//!
//! The level quests are in the quest list too (`level_quests`): questId 0 and the condition,
//! completeCount the completions so far, Finish at the limit. Main data lists the current
//! level's; a completion goes out in the request's QuestNotice after the reply, and so do the
//! next level's quests after a level up.
//!
//! Records of `System::Life`, by kind and life type: BASE, SKILLS, CONDITIONS (the game's own
//! messages, as main data lists them), and per type BOOK + type (id = the item made).

use super::{Ctx, Game, HandlerResult, PlayerState, Refused, inventory, refuse, rolls};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::fishing::LARGE;
use crate::gamedata::life::Quest;
use crate::gamedata::life::{Condition, Recipe, Skill};
use crate::log::unix_now;
use crate::proto::pb::LifeType;
use crate::proto::{Status, pb};
use crate::store::System;

pub const BASE: i64 = 0;
pub const SKILLS: i64 = 1;
pub const CONDITIONS: i64 = 2;
/// BOOK + life type: the handbook's counts.
pub const BOOK: i64 = 10;

/// What a player did, for the conditions it counts toward.
pub enum Event<'a> {
    /// A recipe made (`ok`) or failed; `material`: it gives a material (a processed one).
    Made {
        recipe: &'a Recipe,
        ok: bool,
        material: bool,
    },
    /// A skill level learned.
    Learned,
    /// A try that made nothing, with no recipe to name (a fishing cast that caught nothing).
    Failed,
    /// A fishing cast, with a catch or without, by day or by night.
    Cast { day: bool },
    /// A fish of this size class caught (gamedata::fishing::Fish).
    CaughtSize(u32),
}

/// Fished by day or by night (the condition's parameter: DAY or NIGHT).
const FISHED_AT: u32 = 30;
const DAY: u32 = 1;
const NIGHT: u32 = 2;
/// Caught a fish of a size class (the parameter; the goal of the large ones has none).
const CAUGHT_SIZE: u32 = 31;

/// Each life skill's condition kinds (Achieve NewAchieveCondition; gamedata::life notes).
struct Kinds {
    ok: u32,
    failed: Option<u32>,
    /// Made this thing (the condition names it).
    this: u32,
    /// Processed a material (handicraft, sewing).
    material: Option<u32>,
    /// Cooked with this tool (the condition names it).
    tool: Option<u32>,
    learned: u32,
}

fn kinds(t: LifeType) -> Option<Kinds> {
    let k = |ok, failed, this, material, tool, learned| Kinds {
        ok,
        failed,
        this,
        material,
        tool,
        learned,
    };
    Some(match t {
        LifeType::Cooking => k(22, Some(23), 20, None, Some(21), 24),
        LifeType::Fishing => k(26, Some(27), 28, None, None, 29),
        LifeType::Making => k(47, None, 56, None, None, 53),
        LifeType::Handicraft => k(46, None, 55, Some(49), None, 52),
        LifeType::Sewing => k(48, None, 57, Some(51), None, 54),
        LifeType::Gathering | LifeType::None => return None,
    })
}

impl Event<'_> {
    /// Whether this counts for condition `c` of a `t` skill.
    pub fn counts(&self, t: LifeType, c: &Condition) -> bool {
        let Some(k) = kinds(t) else {
            // Gathering: only its handbook (the gathered thing's own conditions).
            return matches!(self, Event::Made { ok: true, .. });
        };
        match *self {
            Event::Made {
                recipe,
                ok: true,
                material,
            } => {
                c.kind == k.ok
                    || (c.kind == k.this && c.param == Some(recipe.result))
                    || (material && Some(c.kind) == k.material)
                    || (Some(c.kind) == k.tool && c.param.is_some() && c.param == recipe.tool)
            }
            Event::Made { ok: false, .. } => Some(c.kind) == k.failed,
            Event::Learned => c.kind == k.learned,
            Event::Failed => Some(c.kind) == k.failed,
            Event::Cast { day } => {
                c.kind == FISHED_AT && c.param == Some(if day { DAY } else { NIGHT })
            }
            Event::CaughtSize(size) => c.kind == CAUGHT_SIZE && c.param.unwrap_or(LARGE) == size,
        }
    }
}

/// The life type a request names; BAD_REQ for none (the reads and reward claims).
pub fn life_type(t: i32) -> Result<LifeType, super::Refused> {
    life_type_or(t, Status::BadReq)
}

/// The same refused with `status` (CFG_NOT_FOUND for level ups naming none).
fn life_type_or(t: i32, status: Status) -> Result<LifeType, super::Refused> {
    match LifeType::try_from(t) {
        Ok(t) if t != LifeType::None => Ok(t),
        _ => refuse(status, format!("no life type {t}")),
    }
}

fn skill_of(data: &GameData, t: LifeType) -> Result<&Skill, super::Refused> {
    match data.life.skill(t) {
        Some(s) => Ok(s),
        None => refuse(Status::CfgNotFound, format!("no tables for {t:?}")),
    }
}

pub fn base(p: &PlayerState, t: LifeType) -> pb::LifeBaseInfo {
    p.record(System::Life, BASE, t as i64)
        .unwrap_or(pb::LifeBaseInfo {
            life_type: t as i32,
            level: 1,
            ..Default::default()
        })
}

fn conditions(p: &PlayerState, t: LifeType) -> pb::LifeAchieve {
    p.record(System::Life, CONDITIONS, t as i64)
        .unwrap_or(pb::LifeAchieve {
            life_type: t as i32,
            ..Default::default()
        })
}

/// The skills as stored: a study stays running (startStudyTime >= 0) until it is paid
/// (`finish_studies`).
fn stored(p: &PlayerState, t: LifeType) -> pb::LifeSkill {
    p.record(System::Life, SKILLS, t as i64)
        .unwrap_or(pb::LifeSkill {
            life_type: t as i32,
            ..Default::default()
        })
}

fn ended(data: &GameData, t: LifeType, info: &pb::SingleLifeSkillInfo, now: i64) -> bool {
    info.start_study_time >= 0 && study_end(data, t, info).is_none_or(|end| now >= end)
}

/// The skills, a study whose time is up shown finished (startStudyTime -1), even before the
/// round pays it.
fn skills(p: &PlayerState, data: &GameData, t: LifeType, now: i64) -> pb::LifeSkill {
    let mut s = stored(p, t);
    for info in &mut s.life_skill_info {
        if ended(data, t, info, now) {
            info.start_study_time = -1;
        }
    }
    s
}

/// The skills as the client is shown them: a level still being studied is shown at the level
/// below it (a first study shows no lv, a study of Lv.3 shows lv 2), with its startStudyTime.
/// The record keeps the level studied for.
fn shown(mut s: pb::LifeSkill) -> pb::LifeSkill {
    for info in &mut s.life_skill_info {
        if info.start_study_time >= 0 {
            info.lv = info.lv.saturating_sub(1);
        }
    }
    s
}

/// Only the skills `ids` of `s`, as shown: a level-up's reply and notice name only the skills
/// it changed (the client opens a dialog for each skill listed).
fn shown_only(s: &pb::LifeSkill, ids: &[u32]) -> pb::LifeSkill {
    shown(pb::LifeSkill {
        life_type: s.life_type,
        life_skill_info: (s.life_skill_info.iter())
            .filter(|i| ids.contains(&i.skill_id))
            .copied()
            .collect(),
    })
}

/// The learned skills' effects (NewLifeSpellEffectType, Param1): a level still being studied
/// does not count yet, the one below it does.
pub fn skill_effects(p: &PlayerState, data: &GameData, t: LifeType) -> Vec<(u32, f64)> {
    (skill_params(p, data, t).into_iter())
        .map(|(effect, params)| (effect, params[0]))
        .collect()
}

/// The same with both of an effect's parameters.
pub fn skill_params(p: &PlayerState, data: &GameData, t: LifeType) -> Vec<(u32, [f64; 2])> {
    let Some(table) = data.life.skill(t) else {
        return vec![];
    };
    skills(p, data, t, unix_now())
        .life_skill_info
        .iter()
        .filter_map(|i| {
            let lv = if i.start_study_time >= 0 {
                i.lv - 1
            } else {
                i.lv
            };
            let row = table
                .skills
                .get(&i.skill_id)?
                .iter()
                .find(|l| l.level == lv)?;
            Some((row.effect, row.params))
        })
        .collect()
}

/// When a skill level's study ends (None: no table row for it).
fn study_end(data: &GameData, t: LifeType, info: &pb::SingleLifeSkillInfo) -> Option<i64> {
    let row = data
        .life
        .skill(t)?
        .skills
        .get(&info.skill_id)?
        .iter()
        .find(|l| l.level == info.lv)?;
    Some(info.start_study_time + row.study_s)
}

/// When the player's next study ends, of every type.
fn next_due(p: &PlayerState, data: &GameData) -> Option<i64> {
    life_types(data)
        .flat_map(|t| {
            stored(p, t)
                .life_skill_info
                .iter()
                .filter(|i| i.start_study_time >= 0)
                .filter_map(|i| study_end(data, t, i))
                .collect::<Vec<_>>()
        })
        .min()
}

fn life_types(data: &GameData) -> impl Iterator<Item = LifeType> {
    let mut types: Vec<i32> = data.life.skills.keys().copied().collect();
    types.sort_unstable();
    types.into_iter().filter_map(|t| LifeType::try_from(t).ok())
}

/// Marks the study of `skill_id` done and returns what its level gives.
fn finish(data: &GameData, t: LifeType, s: &mut pb::LifeSkill, skill_id: u32) -> Vec<(u32, i64)> {
    let Some(info) = s
        .life_skill_info
        .iter_mut()
        .find(|i| i.skill_id == skill_id)
    else {
        return vec![];
    };
    info.start_study_time = -1;
    data.life
        .skill(t)
        .and_then(|k| k.skills.get(&skill_id))
        .and_then(|levels| levels.iter().find(|l| l.level == info.lv))
        .map(|l| l.gives.clone())
        .unwrap_or_default()
}

/// Pays every study whose time is up (LifeSkillLevelUpNotice per type, then the bag) and notes
/// when the next one ends.
pub fn finish_studies(ctx: &mut Ctx) {
    let now = unix_now();
    let data = ctx.shared.data.clone();
    for t in life_types(&data) {
        let mut s = stored(ctx.player, t);
        let done: Vec<u32> = s
            .life_skill_info
            .iter()
            .filter(|i| ended(&data, t, i, now))
            .map(|i| i.skill_id)
            .collect();
        if done.is_empty() {
            continue;
        }
        let gives: Vec<(u32, i64)> = done
            .iter()
            .flat_map(|id| finish(&data, t, &mut s, *id))
            .collect();
        ctx.player
            .put_record(System::Life, SKILLS, t as i64, &s, &mut ctx.uow);
        let items = inventory::grant(ctx, &gives).unwrap_or_else(|r| {
            crate::log!(
                ctx.shared.log,
                "life-study-unpaid",
                player = ctx.player.id(),
                why = r.why,
                at = r.place()
            );
            vec![]
        });
        ctx.notify(&pb::LifeSkillLevelUpNotice {
            status: Status::Ok as i32,
            life_skills: vec![shown_only(&s, &done)],
            items,
        });
    }
    ctx.session.study_due = next_due(ctx.player, &data);
}

/// Each round: the players whose study time is up.
pub fn finish_due(game: &mut Game) {
    let now = unix_now();
    let due: Vec<_> = game
        .sessions
        .iter()
        .filter(|(_, s)| s.study_due.is_some_and(|end| end <= now))
        .map(|(id, _)| *id)
        .collect();
    for sid in due {
        game.with_ctx(sid, None, |ctx| {
            ctx.request = "LifeSkillLevelUp";
            finish_studies(ctx);
        });
    }
}

/// What finishing a study now costs: GlobalConfig ClearCDByItemConfig (item:price a minute) for
/// the time left, as the client prices it (UILifeInfoSystem: (int)(seconds / 60f * price + 0.5f):
/// a 7200 s study at "102:5" costs 600 Starstones).
fn finish_now_cost(data: &GameData, left_s: i64) -> Option<(u32, i64)> {
    let (item, per_minute) = data.items.global_cost("ClearCDByItemConfig")?;
    Some((
        item,
        (left_s as f32 / 60.0 * per_minute as f32 + 0.5) as i64,
    ))
}

/// Finishes the study of `skill_id` now, its cost paid; the items its level gave.
fn finish_now(
    ctx: &mut Ctx,
    t: LifeType,
    s: &mut pb::LifeSkill,
    skill_id: u32,
) -> Result<Vec<pb::ItemDetail>, Refused> {
    let data = ctx.shared.data.clone();
    let Some(info) = s
        .life_skill_info
        .iter()
        .find(|i| i.skill_id == skill_id && i.start_study_time >= 0)
    else {
        return refuse(
            Status::BadReq,
            format!("{t:?} skill {skill_id}: no study of it to finish"),
        );
    };
    let left = study_end(&data, t, info).map_or(0, |end| (end - unix_now()).max(0));
    let Some(cost) = finish_now_cost(&data, left) else {
        return refuse(Status::CfgNotFound, "no ClearCDByItemConfig");
    };
    inventory::spend(ctx, &inventory::payment(ctx, cost.0, cost.1))?;
    let gives = finish(&data, t, s, skill_id);
    ctx.player
        .put_record(System::Life, SKILLS, t as i64, s, &mut ctx.uow);
    ctx.session.study_due = next_due(ctx.player, &data);
    inventory::grant(ctx, &gives)
}

/// Count `event` for the type's current level's conditions and, for a made thing, its
/// handbook's; pays the proficiency of new completions (LifeProficiencyNotice).
pub fn on(ctx: &mut Ctx, t: LifeType, event: Event) {
    let data = ctx.shared.data.clone();
    let Some(skill) = data.life.skill(t) else {
        return;
    };
    let mut base = base(ctx.player, t);
    let quests = skill
        .level(base.level)
        .map(|l| l.quests.clone())
        .unwrap_or_default();
    let book: &[(u32, u32)] = match &event {
        Event::Made {
            recipe, ok: true, ..
        } => &recipe.handbook,
        _ => &[],
    };
    let mut record = conditions(ctx.player, t);
    let mut gained = 0;
    let mut moved = Vec::new();
    let ids = quests
        .iter()
        .map(|q| q.condition)
        .chain(book.iter().map(|b| b.0));
    for id in ids {
        let Some(c) = data.life.conditions.get(&id) else {
            continue;
        };
        if !event.counts(t, c) {
            continue;
        }
        let before = bump(&mut record, id);
        if let Some(q) = quests.iter().find(|q| q.condition == id) {
            let more = completions(before + 1, c, q) - completions(before, c, q);
            gained += more * q.proficiency;
            if more > 0 {
                moved.push(q);
            }
        }
    }
    for q in moved {
        ctx.quests.tell_also(level_quest(&record, &data, q));
    }
    ctx.player
        .put_record(System::Life, CONDITIONS, t as i64, &record, &mut ctx.uow);
    if let Event::Made {
        recipe, ok: true, ..
    } = event
    {
        count_in_book(ctx, t, recipe.result);
    }
    if gained > 0 {
        base.proficiency_value += gained;
        ctx.player
            .put_record(System::Life, BASE, t as i64, &base, &mut ctx.uow);
        ctx.notify(&pb::LifeProficiencyNotice {
            status: Status::Ok as i32,
            life_proficiency: Some(pb::LifeProficiency {
                life_type: t as i32,
                proficiency_value: base.proficiency_value,
            }),
        });
    }
}

/// How many times a level quest is completed at `count` of its condition: up to its limit.
fn completions(count: u64, c: &Condition, q: &Quest) -> u32 {
    (count / u64::from(c.count)).min(u64::from(q.limit)) as u32
}

/// A level quest as the quest list shows it: its completions so far, Finish at its limit.
fn level_quest(record: &pb::LifeAchieve, data: &GameData, q: &Quest) -> pb::Quest {
    let count = (record.life_achieve.iter())
        .find(|a| a.achieve_id == q.condition)
        .map_or(0, |a| a.count);
    let done = (data.life.conditions.get(&q.condition)).map_or(0, |c| completions(count, c, q));
    let status = match done >= q.limit {
        true => pb::QuestStatus::Finish,
        false => pb::QuestStatus::InProgress,
    } as i32;
    pb::Quest {
        conditions: vec![pb::Condition {
            condition_id: q.condition,
            progress: u32::from(done >= q.limit),
            status,
        }],
        status,
        complete_count: done,
        bonus_times: 1,
        ..Default::default()
    }
}

/// The quests of a skill's current level, as the quest list shows them.
fn current_quests(p: &PlayerState, data: &GameData, t: LifeType) -> Vec<pb::Quest> {
    let Some(level) = (data.life.skill(t)).and_then(|s| s.level(base(p, t).level)) else {
        return vec![];
    };
    let record = conditions(p, t);
    (level.quests.iter())
        .map(|q| level_quest(&record, data, q))
        .collect()
}

/// Every life skill's current level quests, as main data lists them.
pub fn level_quests(p: &PlayerState, data: &GameData) -> Vec<pb::Quest> {
    (LifeType::Cooking as i32..=LifeType::Gathering as i32)
        .filter_map(|t| LifeType::try_from(t).ok())
        .flat_map(|t| current_quests(p, data, t))
        .collect()
}

/// One more for condition `id`; returns its count before.
fn bump(record: &mut pb::LifeAchieve, id: u32) -> u64 {
    match record.life_achieve.iter_mut().find(|a| a.achieve_id == id) {
        Some(a) => {
            a.count += 1;
            a.count - 1
        }
        None => {
            record.life_achieve.push(pb::Achieve {
                achieve_id: id,
                count: 1,
            });
            0
        }
    }
}

fn count_in_book(ctx: &mut Ctx, t: LifeType, item: u32) {
    let kind = BOOK + t as i64;
    let mut n = ctx
        .player
        .record::<pb::LifeAchieveCount>(System::Life, kind, item.into())
        .unwrap_or(pb::LifeAchieveCount { id: item, count: 0 });
    n.count += 1;
    ctx.player
        .put_record(System::Life, kind, item.into(), &n, &mut ctx.uow);
}

pub fn info(ctx: &mut Ctx, req: pb::GetLifeInfoReq) -> HandlerResult {
    let t = life_type(req.life_type)?;
    ctx.reply(&pb::GetLifeInfoRsp {
        status: Status::Ok as i32,
        life_base_info: Some(base(ctx.player, t)),
        life_skill: Some(shown(skills(ctx.player, ctx.data(), t, unix_now()))),
        life_achieve: Some(conditions(ctx.player, t)),
    });
    Ok(())
}

pub fn skill(ctx: &mut Ctx, req: pb::GetLifeSkillReq) -> HandlerResult {
    let t = life_type(req.life_type)?;
    let s = shown(skills(ctx.player, ctx.data(), t, unix_now()));
    ctx.reply(&pb::GetLifeSkillRsp {
        status: Status::Ok as i32,
        life_type: t as i32,
        skill_info: s.life_skill_info,
    });
    Ok(())
}

pub fn achieve(ctx: &mut Ctx, req: pb::GetLifeAchieveReq) -> HandlerResult {
    let t = life_type(req.life_type)?;
    ctx.reply(&pb::GetLifeAchieveRsp {
        status: Status::Ok as i32,
        life_achieve: Some(conditions(ctx.player, t)),
    });
    Ok(())
}

pub fn book_counts(ctx: &mut Ctx, req: pb::GetOneTypeLifePictorialBookCountReq) -> HandlerResult {
    let t = life_type(req.life_type)?;
    ctx.reply(&pb::GetOneTypeLifePictorialBookCountRsp {
        status: Status::Ok as i32,
        life_achieve_count_lst: ctx.player.records(System::Life, BOOK + t as i64),
    });
    Ok(())
}

pub fn level_up(ctx: &mut Ctx, req: pb::LifeLeveUpReq) -> HandlerResult {
    let t = life_type_or(req.life_type, Status::CfgNotFound)?;
    let skill = skill_of(ctx.data(), t)?;
    let (max, level) = (
        skill.max_level(),
        skill.level(base(ctx.player, t).level).cloned(),
    );
    let mut base = base(ctx.player, t);
    ensure!(
        base.level < max,
        Status::LifeMaxLv,
        "{t:?} is at its last level {}",
        base.level
    );
    let need = level.as_ref().map_or(0, |l| l.need);
    ensure!(
        base.proficiency_value >= need,
        Status::ProficiencyNotEnough,
        "{t:?}: proficiency {} of {need}",
        base.proficiency_value
    );
    if let Some(cost) = level.and_then(|l| l.cost) {
        inventory::spend(ctx, &[cost])?;
    }
    base.level += 1;
    base.proficiency_value = 0;
    ctx.player
        .put_record(System::Life, BASE, t as i64, &base, &mut ctx.uow);
    ctx.reply(&pb::LifeLeveUpRsp {
        status: Status::Ok as i32,
        life_base_info: Some(base),
    });
    for q in current_quests(ctx.player, ctx.data(), t) {
        ctx.quests.tell_also(q);
    }
    Ok(())
}

pub fn skill_level_up(ctx: &mut Ctx, req: pb::LifeSkillLevelUpReq) -> HandlerResult {
    let t = life_type_or(req.life_type, Status::CfgNotFound)?;
    let now = unix_now();
    let data = ctx.shared.data.clone();
    let Some(levels) = skill_of(&data, t)?.skills.get(&req.skill_id) else {
        return refuse(
            Status::PlayerLifeSkillNotExist,
            format!("{t:?} has no skill {}", req.skill_id),
        );
    };
    // A study whose time is up is paid first, so the record below holds only running ones.
    finish_studies(ctx);
    let mut s = stored(ctx.player, t);
    if req.is_force_study {
        match finish_now(ctx, t, &mut s, req.skill_id) {
            Ok(items) => ctx.reply(&pb::LifeSkillLevelUpRsp {
                status: Status::Ok as i32,
                life_skills: Some(shown_only(&s, &[req.skill_id])),
                items,
                is_force_study: true,
            }),
            Err(r) => ctx.refused("LifeSkillLevelUpReq", r, |status| pb::LifeSkillLevelUpRsp {
                status,
                is_force_study: true,
                ..Default::default()
            }),
        }
        return Ok(());
    }
    let studied = s
        .life_skill_info
        .iter()
        .find(|i| i.start_study_time >= 0)
        .map(|i| i.skill_id);
    // CantLearningTwoSkill while any study runs, the same skill's too.
    if let Some(id) = studied {
        return refuse(
            Status::CantLearningTwoSkill,
            format!("{t:?} skill {}: skill {id} is being studied", req.skill_id),
        );
    }
    let lv = s
        .life_skill_info
        .iter()
        .find(|i| i.skill_id == req.skill_id)
        .map_or(0, |i| i.lv);
    let Some(next) = levels.iter().find(|l| l.level == lv + 1) else {
        return refuse(
            Status::LifeSkillMaxLv,
            format!("{t:?} skill {} is at its last level {lv}", req.skill_id),
        );
    };
    let life_level = base(ctx.player, t).level;
    ensure!(
        life_level >= next.need_level,
        Status::LifeLvNotEnough,
        "{t:?} skill {} level {} needs life level {}",
        req.skill_id,
        next.level,
        next.need_level
    );
    let costs: Vec<(u32, i64)> = (next.cost.into_iter().chain(next.items.clone()))
        .flat_map(|(item, n)| inventory::payment(ctx, item, n))
        .collect();
    inventory::spend(ctx, &costs)?;
    let info = pb::SingleLifeSkillInfo {
        skill_id: req.skill_id,
        lv: next.level,
        start_study_time: now,
    };
    s.life_skill_info.retain(|i| i.skill_id != req.skill_id);
    s.life_skill_info.push(info);
    // A level with no study time is done at once.
    let gives = match next.study_s > 0 {
        true => vec![],
        false => finish(&data, t, &mut s, req.skill_id),
    };
    ctx.player
        .put_record(System::Life, SKILLS, t as i64, &s, &mut ctx.uow);
    ctx.session.study_due = next_due(ctx.player, &data);
    let items = inventory::grant(ctx, &gives)?;
    on(ctx, t, Event::Learned);
    ctx.reply(&pb::LifeSkillLevelUpRsp {
        status: Status::Ok as i32,
        life_skills: Some(shown_only(&s, &[req.skill_id])),
        items,
        is_force_study: false,
    });
    // A level-up counts as it starts (finishing its study early is not another).
    super::quests::on(ctx, super::quests::Event::LifeSkillUp);
    Ok(())
}

pub fn claim_rewards(ctx: &mut Ctx, req: pb::GetLifeAchievementRewardReq) -> HandlerResult {
    let t = life_type(req.life_type)?;
    let data = ctx.shared.data.clone();
    let skill = skill_of(&data, t)?;
    let mut record = conditions(ctx.player, t);
    let done = |id: u32| {
        let c = data.life.conditions.get(&id)?;
        let n = record
            .life_achieve
            .iter()
            .find(|a| a.achieve_id == id)?
            .count;
        (n >= u64::from(c.count)).then_some(())
    };
    let due: Vec<(u32, u32)> = skill
        .recipes
        .values()
        .flat_map(|r| r.handbook.iter().copied())
        .filter(|(id, _)| !record.rewarded_life_achieve_id_lst.contains(id) && done(*id).is_some())
        .collect();
    ensure!(
        !due.is_empty(),
        Status::BadReq,
        "{t:?}: no finished handbook condition to reward (asked {})",
        req.achieve_id
    );
    let gains: Vec<(u32, i64)> = due
        .iter()
        .flat_map(|(_, reward)| rolls::reward(ctx, *reward))
        .collect();
    let items = inventory::grant(ctx, &gains)?;
    let ids: Vec<u32> = due.iter().map(|(id, _)| *id).collect();
    record.rewarded_life_achieve_id_lst.extend(&ids);
    ctx.player
        .put_record(System::Life, CONDITIONS, t as i64, &record, &mut ctx.uow);
    ctx.reply(&pb::GetLifeAchievementRewardRsp {
        status: Status::Ok as i32,
        items,
        rewarded_achieve_ids: ids,
    });
    Ok(())
}
