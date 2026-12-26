//! Dungeons: going in with a chosen team, and coming back out to the field.
//!
//!   DungeonEnterReq (team, dungeon, the field spot it is entered from) -> DungeonEnterRsp: the
//!     team as others see it (SceneTeam, each member placed at the level's spawn point:
//!     gamedata::spawns) and the player's record for the dungeon (DungeonData), updated: one
//!     more entry, that team, the time, the field spot. A team larger than the dungeon takes is
//!     DUNGEON_TEAM_FULL, one without a leader or with a character twice DUNGEON_TEAM_ERROR.
//!   DungeonRepeatEnterReq (team: "Challenge Again", asked from within the dungeon) ->
//!     DungeonRepeatEnterRsp: the same dungeon from its start, as entering it does; what the
//!     run before still held is handed over as on leaving, the field spot stays. Outside a
//!     dungeon PLAYER_NOT_IN_DUNGEON.
//!     An entrance a quest leads to, not shown yet: DUNGEON_UNLOCK (game::gates). A Resource
//!     Field costs a key and names the layout of what stands in it (game::field_keys).
//!   DungeonExitReq -> DungeonExitRsp (the field's scene id), then the field entry
//!     (scene::enter) at the spot the dungeon was entered from.
//! While in a dungeon the client's position updates are dungeon coordinates; they are not kept
//! as the field position (scene::save_position).
//!   DungeonOperateReq START/END -> the run's time and stars (StarTimer1..3); MonsterDeadReq
//!     -> OK (a kill in a field may drop items: game::kill_drops; in a dungeon none);
//!     DungeonFinishReq -> one more finish, the run time, the dungeon's RewardID if any
//!     (not for a dungeon with objectives: its RewardID pays for completing them).
//!
//! Resource dungeons (gamedata::dungeons: the Sequence, Training, Model and Phantom Moon
//! Fields):
//!   GenericGameAReq{DUNGEON_MULTI, [stage, times]} (the start screen's ×2 / ×3, for a stage
//!     paid in Stamina) -> OK; the stage's next run counts `times` times (see `multiply`).
//!   DungeonEnterRsp lists the stage's final box (chest 3 + its id) at index 0.
//!   DungeonEnterReq for a stage its field does not open, above the player's level, or whose
//!     stage before was never cleared -> DUNGEON_UNLOCK ("Area Locked").
//!   DungeonFinishReq -> after the reply, DungeonOpenFinalBoxNotice {dungeonId}: the stage's
//!     final box waits.
//!   TreasureBoxOpenReq{loc DUNGEON, no index} -> the box opens: its cost (Stamina) is paid and
//!     its pool shown (TempStorageArea), both `times` times for a run counting several times
//!     (the pool rolled that often); opening again shows the same. Outside a dungeon
//!     PLAYER_NOT_IN_DUNGEON; with no box waiting DUNGEON_CANT_REWARD; short of the cost
//!     ITEM_NOT_ENOUGH, nothing changed.
//!   TreasureBoxPickupReq{loc DUNGEON, pickIndex} -> what was shown into the bag (-1: all).
//!     Leaving the dungeon hands over what is left of a paid box.
//!   DungeonSweepReq{dungeon_id} -> the box's pool straight into the bag for its cost, without
//!     the run: only a stage that can be swept (IsCanSweep) and was cleared before (else FAIL).
//!     It counts as a battle won for the team only while its leader led the stage's last battle.
//!     It counts as a clear for quests, not as a finish.
//!
//! Aberrant Fields (EMissionType Dungeon; their chests and Yellow Stars: gamedata::dungeons):
//!   DungeonEnterRsp lists the field's chests at their indexes, open if opened before (an
//!     opened chest stays open: record DungeonChests), save the boss chest, which is back on
//!     every visit (TreasureBox.json NewRefreshType 4, SceneRefresh).
//!   TreasureBoxOpenReq{loc DUNGEON, index} -> the chest's pool (gamedata::dungeons::chest_pool)
//!     shown; the boss chest only once the field was finished this run (DUNGEON_CANT_REWARD),
//!     once a run, and from the second time on another pool (gamedata::dungeons::boss_again_pool);
//!     the hidden chest also sets DungeonData.isOpenSecretBox. No such chest, or one opened
//!     before: TREASURE_BOX_NOT_EXIST.
//!   TreasureBoxPickupReq{loc DUNGEON, index, pickIndex} -> picked up as from a field chest
//!     (currency into the bag, the rest into the exploration bag: TEMP_PACK_IS_FULL without room),
//!     save the hidden chest's item, straight into the bag. Leaving the field mails home what
//!     opened chests still show, as a field chest's leftovers.
//!   CollectCoinReq{coinIndex} -> the star kept in DungeonData.coins; again ALREADY_COLLECTED.
//!   DungeonViewReq -> the player's DungeonData (a never entered dungeon: its id alone) and the
//!     field's objectives counted so far.
//!   The objectives (kills, chests, stars) and their reward: game::aberrant.
//!
//! An event's dungeon (Dungeon.event) is an Aberrant Field that runs between two times:
//!   DungeonEnterReq outside them: Activity_Close.
//!   Its last chest is back on every visit, opens once the dungeon was finished this run
//!     (DungeonOpenFinalBoxNotice shows it; DUNGEON_CANT_REWARD before) and costs a ticket
//!     (ItemID x ItemNum; ITEM_NOT_ENOUGH without). What its chests show goes straight into the
//!     bag.
//!   When it runs again under the same id, everyone starts over (`start_over`).
//!
//! Not built yet: what a star pays.

use std::collections::{HashMap, HashSet};

use super::world::vector;
use super::{
    Ctx, HandlerResult, aberrant, abyss, character, chests, field_keys, gates, inventory,
    kill_drops, play_rewards, quests, refuse, rolls, scene, snowmen, stamina,
};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::dungeons::{Dungeon, DungeonChest, boss_again_pool};
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb;
use crate::proto::pb::TreasureBoxState as BoxState;
use crate::store::System;

/// The most times one run of a resource stage may count: the start screen's ×1 / ×2 / ×3.
pub const MAX_TIMES: u32 = 3;

/// A cleared resource stage's final box, waiting in the dungeon.
#[derive(Debug)]
pub struct FinalBox {
    dungeon_id: u32,
    pool: u32,
    cost: Option<(u32, i64)>,
    /// How many times the run counts (its pool rolled that often, its cost paid that often).
    times: u32,
    /// What it showed when opened (paid for), until picked up.
    shown: Option<Vec<pb::ItemDetail>>,
}

/// A resource stage's run asked to count several times (GenericGameAReq DUNGEON_MULTI), until
/// the next DungeonEnterReq takes it up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    pub dungeon_id: u32,
    pub times: u32,
}

/// What a dungeon run holds while the player is in it.
#[derive(Debug, Default)]
pub struct Run {
    /// How many times this run counts: a resource stage entered after DUNGEON_MULTI for it, else 1.
    times: Option<u32>,
    /// A cleared resource stage's final box.
    final_box: Option<FinalBox>,
    /// Aberrant Field chests opened this run, by index, until picked up.
    shown: HashMap<u32, Shown>,
    /// The dungeon was finished this run: its boss is beaten.
    cleared: bool,
    /// In a Resource Field, the visit's layout and what was gathered.
    pub visit: Option<field_keys::Visit>,
    /// The chests that are back on every visit and were opened in this run, by index.
    opened_again: HashSet<u32>,
}

/// What an opened Aberrant Field chest shows until picked up.
#[derive(Debug)]
struct Shown {
    items: Vec<pb::ItemDetail>,
    /// Whether it is picked up as a field chest's (currency into the bag, the rest into the
    /// exploration bag); false for the hidden chest's and all of an event dungeon's, which go
    /// straight into the bag.
    packed: bool,
}

/// The chests a dungeon's level shows, as its entry lists them (DungeonEnterRsp.treasureBoxes;
/// the client opens one by its index there): a resource stage's final box at index 0, chest
/// 3 + the stage's id; an Aberrant Field's chests at their indexes in its list, open if the
/// player opened them before (never one that is back on every visit). Other dungeons list none.
fn chests_of(ctx: &Ctx, d: &Dungeon) -> Vec<pb::TreasureBoxData> {
    let listed = |index, box_id, open: bool| pb::TreasureBoxData {
        index,
        box_id,
        r#type: pb::ETreasureBoxType::Normal as i32,
        state: if open {
            BoxState::Open
        } else {
            BoxState::Close
        } as i32,
        ..Default::default()
    };
    if d.final_box.is_some() {
        return vec![listed(0, FINAL_BOX_IDS + d.id, false)];
    }
    let opened = opened_chests(ctx, d.id);
    let back = |box_id| (ctx.data().dungeon_chests.kind(box_id)).is_some_and(comes_back);
    (0..)
        .zip(&d.chests)
        .map(|(i, &box_id)| listed(i, box_id, opened.contains(&i) && !back(box_id)))
        .collect()
}

/// Whether a chest is back on every visit: the boss's and the ticket's.
fn comes_back(kind: DungeonChest) -> bool {
    matches!(kind, DungeonChest::Boss | DungeonChest::Ticket)
}

/// The indexes of the chests the player opened in an Aberrant Field (an opened chest stays open).
fn opened_chests(ctx: &Ctx, dungeon_id: u32) -> HashSet<u32> {
    (ctx.player
        .record_ids(System::DungeonChests, dungeon_id.into())
        .into_iter())
    .filter_map(|i| u32::try_from(i).ok())
    .collect()
}

/// A resource stage's final box is chest 3 + the stage's id (3120107 for stage 120107).
const FINAL_BOX_IDS: u32 = 3_000_000;

/// A resource stage may be played: its field opens it, the player has its level, and the stage
/// before it was cleared. An event's dungeon: while it runs. An abyss stage: game::abyss. One a
/// quest leads to: while the quest shows its entrance (game::gates).
fn check_unlocked(ctx: &Ctx, d: &Dungeon) -> HandlerResult {
    gates::check_dungeon(ctx, d.id)?;
    if let Some(event) = d.event {
        ensure!(
            event.open_at(unix_now()),
            Status::ActivityClose,
            "event dungeon {} is not running",
            d.id
        );
    }
    if !d.is_resource() {
        return abyss::check_open(ctx, d);
    }
    ensure!(d.open, Status::DungeonUnlock, "stage {} is not open", d.id);
    let level = ctx.player.row.level;
    ensure!(
        level >= d.need_level,
        Status::DungeonUnlock,
        "stage {} needs level {}, the player is {level}",
        d.id,
        d.need_level
    );
    if let Some(before) = d.previous {
        ensure!(
            ctx.player.dungeon(before).finish_times > 0,
            Status::DungeonUnlock,
            "stage {} opens once stage {before} is cleared",
            d.id
        );
    }
    Ok(())
}

/// An event's dungeon that runs again under the same id: what the player did in an earlier run
/// (entries, stars, monsters, chests, objectives and their reward) is taken back, once: at the
/// login, or when they look at it or enter after it opened.
fn start_over(ctx: &mut Ctx, d: &Dungeon) {
    let Some(event) = d.event.filter(|e| e.open_at(unix_now())) else {
        return;
    };
    let before = ctx.player.dungeon(d.id);
    if before.enter_times == 0 || before.last_enter_time >= event.opens {
        return;
    }
    for system in [System::DungeonChests, System::DungeonObjectives] {
        for id in ctx.player.record_ids(system, d.id.into()) {
            ctx.player
                .delete_record(system, d.id.into(), id, &mut ctx.uow);
        }
    }
    let fresh = pb::DungeonData {
        dungeon_id: d.id,
        ..Default::default()
    };
    ctx.player.put_dungeon(fresh, &mut ctx.uow);
    log!(
        ctx.shared.log,
        "dungeon-start-over",
        player = ctx.player.id(),
        dungeon = d.id,
        entered = before.enter_times
    );
}

/// The running events' dungeons start over, before the login tells the player's records.
pub fn new_events(ctx: &mut Ctx) {
    let running: Vec<Dungeon> = (ctx.player.dungeons.keys())
        .filter_map(|id| ctx.data().dungeons.get(id))
        .filter(|d| d.event.is_some())
        .cloned()
        .collect();
    for d in &running {
        start_over(ctx, d);
    }
}

/// Where in the field a dungeon was entered from: position and rotation.
type Spot = (Option<pb::Vector3>, Option<pb::Vector3>);

/// The way into a run: through the dungeon's entrance, with the key it may cost, or once more
/// from within.
enum Way {
    Entrance { spot: Spot, key: u32 },
    Again,
}

/// What a run starts with, as both ways into a dungeon tell it.
struct Started {
    team: pb::SceneTeam,
    data: pb::DungeonData,
    chests: Vec<pb::TreasureBoxData>,
}

pub fn enter(ctx: &mut Ctx, req: pb::DungeonEnterReq) -> HandlerResult {
    let team = [req.char1, req.char2, req.char3];
    let from = Way::Entrance {
        spot: (req.pos, req.rot),
        key: req.cost_item_id,
    };
    let run = start(ctx, req.dungeon_id, team, from)?;
    ctx.reply(&pb::DungeonEnterRsp {
        status: Status::Ok as i32,
        team: Some(run.team),
        dungeon_data: Some(run.data),
        treasure_boxes: run.chests,
        current_gather_group_id: ctx.session.dungeon_run.visit.map_or(0, |v| v.layout),
        ..Default::default()
    });
    Ok(())
}

pub fn enter_again(ctx: &mut Ctx, req: pb::DungeonRepeatEnterReq) -> HandlerResult {
    let here = ctx.session.dungeon_id;
    ensure!(here != 0, Status::PlayerNotInDungeon, "not in a dungeon");
    let run = start(ctx, here, [req.char1, req.char2, req.char3], Way::Again)?;
    ctx.reply(&pb::DungeonRepeatEnterRsp {
        status: Status::Ok as i32,
        team: Some(run.team),
        dungeon_data: Some(run.data),
        treasure_boxes: run.chests,
        ..Default::default()
    });
    Ok(())
}

/// A new run of a dungeon. Started again from within, it keeps the field spot the player first
/// came from.
fn start(
    ctx: &mut Ctx,
    dungeon_id: u32,
    team: [u32; 3],
    way: Way,
) -> Result<Started, super::Refused> {
    let Some(dungeon) = ctx.data().dungeons.get(&dungeon_id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no dungeon {dungeon_id}"));
    };
    let (max_chars, level) = (dungeon.max_chars, dungeon.scene_id);
    check_unlocked(ctx, &dungeon)?;
    character::check_team(ctx.player, team, max_chars, Status::DungeonTeamError)?;
    let (spot, key) = match way {
        Way::Entrance { spot, key } => (Some(spot), key),
        Way::Again => (None, 0),
    };
    field_keys::pay(ctx, &dungeon, key)?;
    hand_over_left(ctx)?; // A run left without DungeonExitReq, or ended by this one
    start_over(ctx, &dungeon);
    ctx.session.dungeon_run.visit = field_keys::visit(&dungeon);
    // A multiplier asked for counts for this entry only, and only for its own stage.
    let asked = ctx.session.dungeon_times.take();
    ctx.session.dungeon_run.times = asked
        .filter(|t| t.dungeon_id == dungeon_id)
        .map(|t| t.times);
    scene::save_position(ctx); // The field spot, before dungeon updates start
    let mut d = ctx.player.dungeon(dungeon_id);
    let again = spot.is_none();
    if let Some(spot) = spot {
        (d.pos, d.rot) = spot;
    }
    d.enter_times += 1;
    (d.char1, d.char2, d.char3) = (team[0], team[1], team[2]);
    d.last_enter_time = unix_now();
    ctx.player.put_dungeon(d.clone(), &mut ctx.uow);
    ctx.session.dungeon_id = dungeon_id;
    ctx.session.snowmen = None;
    ctx.session.moved_on();
    (ctx.session.run_started_ms, ctx.session.run_ms) = (None, None);
    // The field no longer sees the player (LEAVE); leaving the dungeon enters it again.
    ctx.world.leave(ctx.player.id());
    let mut scene_team = character::scene_team(ctx.player, ctx.data(), &team, None, None);
    place_team(ctx.data(), &mut scene_team, level);
    log!(
        ctx.shared.log,
        "dungeon-enter",
        player = ctx.player.id(),
        dungeon = dungeon_id,
        team = team,
        times = d.enter_times,
        again = again
    );
    Ok(Started {
        team: scene_team,
        data: d,
        chests: chests_of(ctx, &dungeon),
    })
}

/// Each member of a team at its slot of the level's spawn point (gamedata::spawns), if known.
/// A team is placed this way on entry and again when an abyss stage's second team takes over
/// (AbyssTeamSwitchRsp: the same point and formation).
pub fn place_team(data: &GameData, team: &mut pb::SceneTeam, level: u32) {
    let Some(spots) = data.team_spawn(level) else {
        return;
    };
    let slots = [&mut team.char1, &mut team.char2, &mut team.char3];
    for (slot, (pos, rot)) in slots.into_iter().zip(spots) {
        if let Some(c) = slot {
            (c.pos, c.rot) = (Some(vector(pos)), Some(vector(rot)));
        }
    }
}

pub fn exit(ctx: &mut Ctx, req: pb::DungeonExitReq) -> HandlerResult {
    let (mut pos, mut rot) = (None, None);
    let dungeon_id = std::mem::take(&mut ctx.session.dungeon_id);
    hand_over_left(ctx)?;
    if dungeon_id != 0 {
        let mut d = ctx.player.dungeon(dungeon_id);
        d.exit_times += 1;
        (pos, rot) = (scene::vec(&d.pos), scene::vec(&d.rot));
        ctx.player.put_dungeon(d, &mut ctx.uow);
        log!(
            ctx.shared.log,
            "dungeon-exit",
            player = ctx.player.id(),
            dungeon = dungeon_id,
            forced = req.is_force_exit
        );
    }
    let (scene_id, channel_id) = (ctx.player.row.scene_id, ctx.player.row.channel_id);
    // Back where they stood at the entry (saved when they went in), if the client gave no spot.
    if pos.is_none()
        && let Some(s) = ctx.player.scene(scene_id)
    {
        (pos, rot) = (s.pos, s.rot);
    }
    ctx.reply(&pb::DungeonExitRsp {
        status: Status::Ok as i32,
        scene_id,
    });
    scene::enter(
        ctx,
        scene::Entry {
            scene_id,
            channel_id,
            pos,
            rot,
            reply: false,
            plaza: None,
        },
    );
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Stars a run earns: one per star timer (seconds, slowest first) it finished within.
pub fn stars(timers: &[u32], run_ms: i64) -> u32 {
    timers
        .iter()
        .filter(|t| run_ms <= i64::from(**t) * 1000)
        .count() as u32
}

/// The fight's start and end inside a dungeon: START is answered with status only;
/// END with how long the run took (ms) and the stars it earned.
pub fn operate(ctx: &mut Ctx, req: pb::DungeonOperateReq) -> HandlerResult {
    use pb::dungeon_operate_req::DungeonOperateType as Op;
    let mut rsp = pb::DungeonOperateRsp {
        status: Status::Ok as i32,
        ..Default::default()
    };
    ctx.session.abyss_tier = req.bonus_type;
    match Op::try_from(req.operate_type) {
        Ok(Op::Start) => ctx.session.run_started_ms = Some(now_ms()),
        Ok(Op::End) => {
            let run = ctx
                .session
                .run_started_ms
                .map_or(0, |t| (now_ms() - t).max(0));
            ctx.session.run_ms = Some(run);
            let timers = ctx
                .data()
                .dungeons
                .get(&ctx.session.dungeon_id)
                .map(|d| d.star_timers.clone())
                .unwrap_or_default();
            rsp.consume_time = run as u64;
            rsp.star = stars(&timers, run);
        }
        Err(_) => return refuse(Status::BadReq, format!("operate {}", req.operate_type)),
    }
    ctx.reply(&rsp);
    Ok(())
}

/// A monster killed: acknowledged with what it drops in a field (game::kill_drops), then
/// counted for quests and, in a dungeon, the field's objectives (game::aberrant).
pub fn monster_dead(ctx: &mut Ctx, req: pb::MonsterDeadReq) -> HandlerResult {
    let drop_item = kill_drops::killed(ctx, req.monster_id)?;
    ctx.reply(&pb::MonsterDeadRsp {
        status: Status::Ok as i32,
        drop_item,
        ..Default::default()
    });
    quests::on(ctx, quests::Event::Kill(req.monster_id));
    if let Some(d) = ctx.data().dungeons.get(&ctx.session.dungeon_id).cloned() {
        aberrant::killed(ctx, &d, req.monster_id, req.monster_index);
    }
    Ok(())
}

/// The dungeon cleared: one more finish, the run's time as lastFinishTime, and the dungeon's
/// reward (RewardID, rolled for the player's level and world level) if it has one and no
/// objectives (an Aberrant Field's pays for completing them: game::aberrant; its clear opens
/// the boss chest). The reply names the field the player returns to; DungeonExitReq follows.
pub fn finish(ctx: &mut Ctx, _req: pb::DungeonFinishReq) -> HandlerResult {
    let dungeon_id = ctx.session.dungeon_id;
    let here = ctx.data().dungeons.get(&dungeon_id);
    let Some((objectives, reward_id)) = here.map(|d| {
        let objectives = !d.objectives.is_empty();
        (objectives, d.reward_id.filter(|_| !objectives))
    }) else {
        return refuse(
            Status::CfgNotFound,
            format!("not in a dungeon ({dungeon_id})"),
        );
    };
    if !std::mem::replace(&mut ctx.session.dungeon_run.cleared, true) {
        snowmen::won(ctx, dungeon_id);
    }
    let mut d = ctx.player.dungeon(dungeon_id);
    d.finish_times += 1;
    d.last_finish_time = ctx.session.run_ms.unwrap_or(0);
    if !objectives {
        d.monsters = vec![0]; // A field with objectives keeps the monsters killed in it
    }
    ctx.player.put_dungeon(d.clone(), &mut ctx.uow);
    let team = [d.char1, d.char2, d.char3]; // Who fought it
    let rewards = match reward_id {
        Some(r) => {
            let gains = rolls::reward(ctx, r);
            inventory::grant(ctx, &gains)?
        }
        None => vec![],
    };
    ctx.reply(&pb::DungeonFinishRsp {
        status: Status::Ok as i32,
        scene_id: ctx.player.row.scene_id,
        dungeon_data: Some(d),
        rewards,
        ..Default::default()
    });
    log!(
        ctx.shared.log,
        "dungeon-finish",
        player = ctx.player.id(),
        dungeon = dungeon_id,
        run_ms = ctx.session.run_ms
    );
    if let Some(ms) = ctx.session.run_ms {
        abyss::record_clear(ctx, dungeon_id, ms);
    }
    super::character_achievements::won(ctx, &team);
    let here = ctx.data().dungeons.get(&dungeon_id);
    let (mission, final_box) =
        here.map_or((0, None), |d| (d.mission, d.final_box.map(|p| (p, d.cost))));
    let ticket_chest = here.is_some_and(|d| {
        let kinds = &ctx.data().dungeon_chests;
        (d.chests.iter()).any(|&b| kinds.kind(b) == Some(DungeonChest::Ticket))
    });
    quests::on(
        ctx,
        quests::Event::Dungeon {
            id: dungeon_id,
            mission,
        },
    );
    if let Some((pool, cost)) = final_box {
        let times = ctx.session.dungeon_run.times.unwrap_or(1);
        ctx.session.dungeon_run.final_box = Some(FinalBox {
            dungeon_id,
            pool,
            cost,
            times,
            shown: None,
        });
    }
    if final_box.is_some() || ticket_chest {
        ctx.notify(&pb::DungeonOpenFinalBoxNotice {
            status: Status::Ok as i32,
            dungeon_id,
        });
    }
    Ok(())
}

/// TreasureBoxOpenReq for the dungeon's final box: paid and rolled at the first opening.
fn open_final_box(ctx: &mut Ctx) -> HandlerResult {
    let here = ctx.session.dungeon_id;
    ensure!(here != 0, Status::PlayerNotInDungeon, "not in a dungeon");
    let Some(b) = ctx
        .session
        .dungeon_run
        .final_box
        .as_ref()
        .filter(|b| b.dungeon_id == here)
    else {
        return refuse(
            Status::DungeonCantReward,
            format!("dungeon {here} has no final box waiting"),
        );
    };
    let (pool, cost, times, shown) = (b.pool, b.cost, b.times, b.shown.clone());
    let items = match shown {
        Some(items) => items,
        None => {
            let gains = roll_paid(ctx, pool, cost, times)?;
            let items = chests::show(ctx, gains)?;
            if let Some(b) = ctx.session.dungeon_run.final_box.as_mut() {
                b.shown = Some(items.clone());
            }
            play_rewards::chest(ctx);
            log!(
                ctx.shared.log,
                "dungeon-box",
                player = ctx.player.id(),
                dungeon = here,
                pool = pool,
                cost = cost,
                times = times
            );
            items
        }
    };
    ctx.reply(&pb::TreasureBoxOpenRsp {
        status: Status::Ok as i32,
        items,
        next_refresh_time: 0,
    });
    Ok(())
}

/// TreasureBoxPickupReq for the opened final box: what it showed into the bag (`pick` -1: all,
/// else that one); the rest stays shown.
fn pickup_final_box(ctx: &mut Ctx, pick: i32) -> HandlerResult {
    let Some(shown) = ctx
        .session
        .dungeon_run
        .final_box
        .as_mut()
        .and_then(|b| b.shown.as_mut())
    else {
        return refuse(Status::TreasureBoxNotExist, "no opened final box");
    };
    let taken = match usize::try_from(pick) {
        Ok(i) if i < shown.len() => vec![shown.remove(i)],
        Ok(i) => {
            return refuse(
                Status::TreasureBoxNotExist,
                format!("the final box has no item {i}"),
            );
        }
        Err(_) => std::mem::take(shown), // -1: all
    };
    if shown.is_empty() {
        ctx.session.dungeon_run.final_box = None;
    }
    let items =
        inventory::grant_rolled(ctx, taken.into_iter().filter_map(|d| d.main_item).collect())?;
    ctx.reply(&pb::TreasureBoxPickupRsp {
        status: Status::Ok as i32,
        items,
    });
    Ok(())
}

/// The dungeon the player is in, refusing outside one.
fn current(ctx: &Ctx) -> Result<Dungeon, super::Refused> {
    let here = ctx.session.dungeon_id;
    ensure!(here != 0, Status::PlayerNotInDungeon, "not in a dungeon");
    match ctx.data().dungeons.get(&here) {
        Some(d) => Ok(d.clone()),
        None => refuse(Status::CfgNotFound, format!("no dungeon {here}")),
    }
}

/// TreasureBoxOpenReq inside a dungeon: a resource stage's final box (index 0) or one of an
/// Aberrant Field's chests.
pub fn open_chest(ctx: &mut Ctx, index: u32) -> HandlerResult {
    let d = current(ctx)?;
    if d.final_box.is_some() {
        ensure!(
            index == 0,
            Status::TreasureBoxNotExist,
            "stage {} has no chest {index}",
            d.id
        );
        return open_final_box(ctx);
    }
    let Some(&box_id) = d.chests.get(index as usize) else {
        return refuse(
            Status::TreasureBoxNotExist,
            format!("{} has no chest {index}", d.id),
        );
    };
    if let Some(shown) = ctx.session.dungeon_run.shown.get(&index) {
        let items = shown.items.clone(); // Opened, not picked up yet
        ctx.reply(&pb::TreasureBoxOpenRsp {
            status: Status::Ok as i32,
            items,
            next_refresh_time: 0,
        });
        return Ok(());
    }
    let opened_before = opened_chests(ctx, d.id).contains(&index);
    let paid = d.chest_pool(&ctx.data().dungeon_chests, index as usize);
    let paid = match paid {
        Some((DungeonChest::Boss, _)) if opened_before => {
            boss_again_pool(d.id).map(|pool| (DungeonChest::Boss, pool))
        }
        first => first,
    };
    let Some((kind, pool)) = paid.filter(|(_, p)| ctx.data().items.has_reward(*p)) else {
        return refuse(
            Status::CfgNotFound,
            format!("chest {box_id} of {} pays from no pool", d.id),
        );
    };
    if comes_back(kind) {
        ensure!(
            ctx.session.dungeon_run.cleared,
            Status::DungeonCantReward,
            "the boss of {} is not beaten",
            d.id
        );
    }
    let open = if comes_back(kind) {
        ctx.session.dungeon_run.opened_again.contains(&index)
    } else {
        opened_before
    };
    ensure!(
        !open,
        Status::TreasureBoxNotExist,
        "chest {index} of {} is open",
        d.id
    );
    let cost = d.cost.filter(|_| kind == DungeonChest::Ticket);
    let gains = roll_paid(ctx, pool, cost, 1)?;
    let items = chests::show(ctx, gains)?;
    ctx.player.put_record(
        System::DungeonChests,
        d.id.into(),
        index.into(),
        &(),
        &mut ctx.uow,
    );
    if kind == DungeonChest::Hidden {
        let mut data = ctx.player.dungeon(d.id);
        data.is_open_secret_box = true;
        ctx.player.put_dungeon(data, &mut ctx.uow);
    }
    if comes_back(kind) {
        ctx.session.dungeon_run.opened_again.insert(index);
    }
    let packed = kind != DungeonChest::Hidden && d.event.is_none();
    let shown = Shown {
        items: items.clone(),
        packed,
    };
    ctx.session.dungeon_run.shown.insert(index, shown);
    play_rewards::chest(ctx);
    log!(
        ctx.shared.log,
        "dungeon-chest",
        player = ctx.player.id(),
        dungeon = d.id,
        index = index,
        pool = pool,
        cost = cost
    );
    ctx.reply(&pb::TreasureBoxOpenRsp {
        status: Status::Ok as i32,
        items,
        next_refresh_time: 0,
    });
    if matches!(kind, DungeonChest::Normal(_) | DungeonChest::Sealed(_)) {
        aberrant::chest_opened(ctx, &d);
    }
    Ok(())
}

/// TreasureBoxPickupReq inside a dungeon: from the final box, or from an opened chest of an
/// Aberrant Field (`pick` -1: all, else that one; the rest stays shown).
pub fn pickup_chest(ctx: &mut Ctx, index: u32, pick: i32) -> HandlerResult {
    let d = current(ctx)?;
    if d.final_box.is_some() {
        ensure!(
            index == 0,
            Status::TreasureBoxNotExist,
            "stage {} has no chest {index}",
            d.id
        );
        return pickup_final_box(ctx, pick);
    }
    let Some(shown) = ctx.session.dungeon_run.shown.get(&index) else {
        return refuse(
            Status::TreasureBoxNotExist,
            format!("chest {index} is not open"),
        );
    };
    let (one, packed) = (usize::try_from(pick).ok(), shown.packed); // `pick` -1: all
    let taken: Vec<pb::ItemInfo> = match one {
        Some(i) if i < shown.items.len() => shown.items[i].main_item.clone().into_iter().collect(),
        Some(i) => {
            return refuse(
                Status::TreasureBoxNotExist,
                format!("chest {index} has no item {i}"),
            );
        }
        None => shown
            .items
            .iter()
            .filter_map(|d| d.main_item.clone())
            .collect(),
    };
    let items = chests::hand_over(ctx, taken, packed)?;
    // Handed over: what is left stays shown.
    if let Some(shown) = ctx.session.dungeon_run.shown.get_mut(&index) {
        match one {
            Some(i) => drop(shown.items.remove(i)),
            None => shown.items.clear(),
        }
        if shown.items.is_empty() {
            ctx.session.dungeon_run.shown.remove(&index);
        }
    }
    ctx.reply(&pb::TreasureBoxPickupRsp {
        status: Status::Ok as i32,
        items,
    });
    Ok(())
}

/// CollectCoinReq: one of an Aberrant Field's Yellow Stars picked up, kept in its DungeonData
/// (coins); one already collected is ALREADY_COLLECTED.
pub fn collect_coin(ctx: &mut Ctx, req: pb::CollectCoinReq) -> HandlerResult {
    let d = current(ctx)?;
    let coin = req.coin_index;
    ensure!(
        coin < d.coins,
        Status::CfgNotFound,
        "{} has no star {coin}",
        d.id
    );
    let mut data = ctx.player.dungeon(d.id);
    ensure!(
        !data.coins.contains(&coin),
        Status::AlreadyCollected,
        "star {coin} of {} is collected",
        d.id
    );
    data.coins.push(coin);
    ctx.player.put_dungeon(data, &mut ctx.uow);
    ctx.reply(&pb::CollectCoinRsp {
        status: Status::Ok as i32,
        coin_index: coin,
        rewards: vec![],
    });
    aberrant::star_collected(ctx, &d);
    Ok(())
}

/// DungeonViewReq: the player's record of a dungeon (a never entered one: its id alone) and its
/// objectives counted so far.
pub fn view(ctx: &mut Ctx, req: pb::DungeonViewReq) -> HandlerResult {
    let id = req.dungeon_id;
    let Some(d) = ctx.data().dungeons.get(&id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no dungeon {id}"));
    };
    start_over(ctx, &d);
    ctx.reply(&pb::DungeonViewRsp {
        status: Status::Ok as i32,
        dungeon_data: Some(ctx.player.dungeon(id)),
        task_data_lst: aberrant::progress(ctx, &d),
    });
    Ok(())
}

/// Leaving a dungeon ends its run: what a paid final box and the hidden chest still show goes
/// into the bag, as an event dungeon's; what other opened chests still show is mailed home like any chest's leftovers.
fn hand_over_left(ctx: &mut Ctx) -> HandlerResult {
    let run = std::mem::take(&mut ctx.session.dungeon_run);
    let mut straight: Vec<pb::ItemDetail> = run
        .final_box
        .and_then(|b| b.shown)
        .into_iter()
        .flatten()
        .collect();
    for shown in run.shown.into_values() {
        if shown.packed {
            chests::left_behind(ctx, shown.items); // Mailed home, as an opened chest's leftovers
        } else {
            straight.extend(shown.items);
        }
    }
    let straight: Vec<pb::ItemInfo> = straight.into_iter().filter_map(|d| d.main_item).collect();
    if !straight.is_empty() {
        inventory::grant_rolled(ctx, straight)?;
    }
    Ok(())
}

/// A chest's contents, rolled from its pool for the player's level and world level, once
/// its cost is paid: a run counting `times` rolls the pool that often (each roll on its own,
/// the same items added together) and pays the cost that often, in one spend. Nothing is paid
/// unless all of it can be granted.
fn roll_paid(
    ctx: &mut Ctx,
    pool: u32,
    cost: Option<(u32, i64)>,
    times: u32,
) -> Result<Vec<(u32, i64)>, super::Refused> {
    let mut gains: Vec<(u32, i64)> = Vec::new();
    for _ in 0..times {
        for (item, n) in rolls::reward(ctx, pool) {
            match gains.iter_mut().find(|(i, _)| *i == item) {
                Some((_, total)) => *total += n,
                None => gains.push((item, n)),
            }
        }
    }
    ensure!(
        !gains.is_empty(),
        Status::CfgNotFound,
        "pool {pool} gives nothing"
    );
    inventory::can_grant(ctx.data(), &gains)?;
    if let Some((item, n)) = cost {
        inventory::spend_runs(ctx, &[(item, n * i64::from(times))], times)?;
    }
    Ok(gains)
}

/// GenericGameAReq{DUNGEON_MULTI, [stage, times]}: the start screen's ×2 / ×3.
///
/// It is asked for a resource stage paid in Stamina, before its team is chosen. The stage's
/// next run counts `times` times (its final box: `times` rolls for `times` × its
/// cost); the next DungeonEnterReq takes it up, for that stage only. The client asks nothing
/// for ×1, so a multiplier asked for and left (the team screen closed) still counts for the
/// stage's next entry. Refused: params missing or `times` outside 1..=MAX_TIMES BAD_REQ; no
/// such stage CFG_NOT_FOUND; a stage not paid in Stamina BAD_REQ; a stage the player may not
/// play DUNGEON_UNLOCK (as an entry); short of `times` × the cost ITEM_NOT_ENOUGH. Nothing is
/// spent here.
pub fn multiply(ctx: &mut Ctx, params: &[pb::CommonParam]) -> HandlerResult {
    let [stage, times] = params else {
        return refuse(
            Status::BadReq,
            format!("{} params, not [stage, times]", params.len()),
        );
    };
    let id = u32::try_from(stage.int_value).unwrap_or(0);
    let times = u32::try_from(times.int_value)
        .ok()
        .filter(|t| (1..=MAX_TIMES).contains(t));
    let Some(times) = times else {
        return refuse(
            Status::BadReq,
            format!("times {} (1 to {MAX_TIMES})", params[1].int_value),
        );
    };
    let Some(d) = ctx.data().dungeons.get(&id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no dungeon {id}"));
    };
    let Some((item, n)) = d.cost.filter(|&(item, _)| item == stamina::VITALITY) else {
        return refuse(
            Status::BadReq,
            format!("dungeon {id} is not paid in Stamina ({:?})", d.cost),
        );
    };
    check_unlocked(ctx, &d)?;
    let need = n * i64::from(times);
    let have = ctx.player.count(item);
    ensure!(
        have >= need,
        Status::ItemNotEnough,
        "{times} x stage {id} costs {need} Stamina, the player has {have}"
    );
    ctx.session.dungeon_times = Some(Times {
        dungeon_id: id,
        times,
    });
    log!(
        ctx.shared.log,
        "dungeon-times",
        player = ctx.player.id(),
        dungeon = id,
        times = times
    );
    Ok(())
}

/// DungeonSweepReq: a cleared stage's final box without the run.
pub fn sweep(ctx: &mut Ctx, req: pb::DungeonSweepReq) -> HandlerResult {
    let id = req.dungeon_id;
    let Some(d) = ctx.data().dungeons.get(&id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no dungeon {id}"));
    };
    let Some(pool) = d.final_box.filter(|_| d.sweepable) else {
        return refuse(Status::Fail, format!("dungeon {id} cannot be swept"));
    };
    ensure!(
        ctx.player.dungeon(id).finish_times > 0,
        Status::Fail,
        "dungeon {id} was never cleared"
    );
    let gains = roll_paid(ctx, pool, d.cost, 1)?;
    let rewards = inventory::grant(ctx, &gains)?;
    ctx.reply(&pb::DungeonSweepRsp {
        status: Status::Ok as i32,
        rewards,
    });
    log!(
        ctx.shared.log,
        "dungeon-sweep",
        player = ctx.player.id(),
        dungeon = id,
        pool = pool
    );
    // A win for the team of the moment, though nobody fought, but only while its leader is the one
    // who led the stage's last battle.
    let team = ctx.player.row.team;
    if team[0] != 0 && team[0] == ctx.player.dungeon(id).char1 {
        super::character_achievements::won(ctx, &team);
    }
    quests::on(
        ctx,
        quests::Event::Dungeon {
            id,
            mission: d.mission,
        },
    );
    Ok(())
}
