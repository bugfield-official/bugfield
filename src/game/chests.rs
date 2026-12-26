//! Treasure chests, opened in two steps: the opening rolls what is inside and shows it
//! (TempStorageArea, not yet in the bag); the pickup puts it in the bag.
//!
//!   TreasureBoxOpenReq{boxType, treasureBoxIndex, loc_type}
//!     STATIC  -> a chest of the scene (SceneData.treasureBoxes, by index): closed, or open and
//!                past its nextRefreshTime. It becomes open, its contents kept in the scene
//!                (TreasureBoxData.rewards) and its nextRefreshTime set (CollectionTreasureBox;
//!                none = it stays open). Reply {items, nextRefreshTime}.
//!     DYNAMIC -> a chest dropped this session (index from `drop_chest`): a won fight's (the
//!                field's drop pool, or a tutorial fight's reward) or a finished challenge's
//!                (gamedata::challenges: a first finish's reward, a repeat's field gold)
//!                (`Holds`).
//!     Weapons and armor are rolled at the opening and shown whole (instance id, level, stats);
//!     opening again before the pickup shows the same contents.
//!   TreasureBoxPickupReq{boxType, boxIndex, pickIndex} -> the contents, the gear as shown
//!     (pickIndex -1: all, else that one): currency into the bag, the rest into the exploration
//!     bag (game::temp_pack; TEMP_PACK_IS_FULL if it has no room); a big chest's all into the
//!     bag; reply {items gained}, then PackNotice. A field chest keeps what was not picked up
//!     (open, until picked up); what a dropped chest still holds, opened or not, is mailed when
//!     the player is back home or leaves the game (game::temp_pack).
//!   A chest that isn't there (or is open) is TREASURE_BOX_NOT_EXIST.
//!
//! In a dungeon (loc DUNGEON) the chests are the dungeon run's (game::dungeon).
//!
//! Which chests a field has and what a chest holds: gamedata::chests.

use std::collections::HashMap;

use super::{
    Ctx, HandlerResult, Refused, dungeon, fatigue, inventory, pets, play_rewards, quests, refuse,
    rolls, scene, temp_pack,
};
use crate::gamedata::GOLD;
use crate::gamedata::challenges::{FIRST_CHEST_BOX, FIRST_REWARD, REPEAT_CHEST_BOX};
use crate::gamedata::chests::{self as cfg, DROP_BOX, Opener};
use crate::gamedata::pets::Trait;
use crate::log;
use crate::log::unix_ms;
use crate::proto::Status;
use crate::proto::pb::{self, TreasureBoxLocType, TreasureBoxState, TreasureBoxType};
use prost::Message;

/// Counter: the modules field chests gave the player since the last gold one.
const SINCE_GOLD: &str = "chest_modules_since_gold";
/// The first index of a dropped chest in a session.
const FIRST_DROP_INDEX: u32 = 1000;

/// Chests dropped by won fights in this session, by index.
#[derive(Debug, Default)]
pub struct Drops {
    next: u32,
    chests: HashMap<u32, Drop>,
}

#[derive(Debug)]
struct Drop {
    scene_id: u32,
    holds: Holds,
    /// The chest drop rate as it dropped, in percent.
    rate: u32,
    /// As shown, once opened.
    contents: Option<Vec<pb::ItemDetail>>,
}

/// What a dropped chest holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds {
    /// The field's drop pool: a won field fight or mission.
    FieldDrop,
    /// A whole reward (reward pool id): a tutorial fight's GamePlayReward.
    Reward(u32),
    /// A challenge's first finish or a puzzle's first win: its reward.
    FirstFinish,
    /// The gold of the field's drop pool: a repeated challenge or puzzle.
    FieldGold,
}

impl Holds {
    /// The chest it comes in.
    fn box_id(self) -> u32 {
        match self {
            Holds::FieldDrop | Holds::Reward(_) => DROP_BOX,
            Holds::FirstFinish => FIRST_CHEST_BOX,
            Holds::FieldGold => REPEAT_CHEST_BOX,
        }
    }
}

/// A won fight, a finished challenge or a won puzzle drops a chest; the reply carries it. A field
/// drop, a challenge's or a puzzle's chest takes a chest point (game::fatigue).
pub fn drop_chest(ctx: &mut Ctx, holds: Holds) -> Result<pb::DynamicTreasureBoxBaseData, Refused> {
    let rate = fatigue::next_chest_rate(ctx)?;
    if matches!(
        holds,
        Holds::FieldDrop | Holds::FirstFinish | Holds::FieldGold
    ) {
        fatigue::chest_appeared(ctx)?;
    }
    let scene_id = ctx.player.row.scene_id;
    let drops = &mut ctx.session.drops;
    let index = FIRST_DROP_INDEX + drops.next;
    drops.next += 1;
    drops.chests.insert(
        index,
        Drop {
            scene_id,
            holds,
            rate,
            contents: None,
        },
    );
    Ok(pb::DynamicTreasureBoxBaseData {
        box_id: holds.box_id(),
        index,
        ..Default::default()
    })
}

/// What this session's dropped chests still hold, taken out of them: one list per chest, in the
/// order they dropped; an opened one's contents as shown (less what was picked up), an unopened
/// one's rolled now. game::temp_pack mails each. A field's own chests keep what they hold.
pub fn take_dropped(ctx: &mut Ctx) -> Vec<Vec<pb::ItemDetail>> {
    let mut dropped: Vec<(u32, Drop)> = ctx.session.drops.chests.drain().collect();
    dropped.sort_unstable_by_key(|(index, _)| *index);
    let mut lists = Vec::with_capacity(dropped.len());
    for (index, d) in dropped {
        let items = match d.contents {
            Some(shown) => shown,
            None => match roll_drop(ctx, d.holds, d.scene_id, d.rate) {
                Ok(rolled) => rolled,
                Err(e) => {
                    log!(
                        ctx.shared.log,
                        "dropped-chest-unrolled",
                        player = ctx.player.id(),
                        index = index,
                        why = format!("{e:?}")
                    );
                    continue;
                }
            },
        };
        if !items.is_empty() {
            lists.push(items);
        }
    }
    lists
}

/// A scene chest may be opened: closed, or open and its refresh time passed.
fn available(b: &pb::TreasureBoxData, now_ms: i64) -> bool {
    b.state == TreasureBoxState::Close as i32
        || (b.next_refresh_time > 0 && now_ms >= b.next_refresh_time && b.rewards.is_empty())
}

/// Chests whose refresh time passed show closed again (on entering the scene).
pub fn refresh(data: &mut pb::SceneData, now_ms: i64) {
    for b in &mut data.treasure_boxes {
        if b.state == TreasureBoxState::Open as i32 && available(b, now_ms) {
            b.state = TreasureBoxState::Close as i32;
            b.next_refresh_time = 0;
        }
    }
}

fn scene_box(ctx: &Ctx, scene_id: u32, index: u32) -> Option<pb::TreasureBoxData> {
    let row = ctx.player.scene(scene_id)?;
    pb::SceneData::decode(row.data.as_slice())
        .ok()?
        .treasure_boxes
        .into_iter()
        .find(|b| b.index == index)
}

/// What an opening finds at a chest drop rate (percent), as shown: its pools rolled, weapons and
/// armor made whole.
fn roll(
    ctx: &mut Ctx,
    box_id: u32,
    scene_id: u32,
    rate: u32,
) -> Result<Vec<pb::ItemDetail>, super::Refused> {
    let items = &ctx.data().items;
    let pools = cfg::pools(items, box_id, scene_id);
    if pools.is_empty() {
        return refuse(Status::CfgNotFound, format!("chest {box_id} has no pool"));
    }
    let (level, world) = (ctx.player.row.level, ctx.player.profile.world_level);
    let grantable = |id| inventory::grantable(ctx.data(), id);
    let allowed = |id| rolls::may_get(ctx.player, ctx.data(), id);
    let mut since_gold = ctx.player.counter(SINCE_GOLD) as u32;
    let mut contents = vec![];
    for pool in pools {
        if cfg::is_big(box_id) {
            contents.extend(cfg::fixed(items, pool, level, world, grantable, &allowed));
            continue;
        }
        let opener = Opener {
            level,
            world_level: world,
            rate,
            since_gold,
        };
        let found = cfg::roll(items, pool, opener, grantable, &allowed);
        contents.extend(found.items);
        since_gold = found.since_gold;
    }
    if i64::from(since_gold) != ctx.player.counter(SINCE_GOLD) {
        (ctx.player).set_counter(SINCE_GOLD, since_gold.into(), &mut ctx.uow);
    }
    show(ctx, contents)
}

/// What the opening of a chest dropped at this chest drop rate finds.
fn roll_drop(
    ctx: &mut Ctx,
    holds: Holds,
    scene_id: u32,
    rate: u32,
) -> Result<Vec<pb::ItemDetail>, super::Refused> {
    match holds {
        Holds::FieldDrop => roll(ctx, DROP_BOX, scene_id, rate),
        Holds::Reward(pool) => reward(ctx, pool),
        Holds::FirstFinish => reward(ctx, FIRST_REWARD),
        Holds::FieldGold => {
            let (level, world) = (ctx.player.row.level, ctx.player.profile.world_level);
            let items = &ctx.data().items;
            let contents = (cfg::pools(items, DROP_BOX, scene_id).into_iter())
                .flat_map(|pool| cfg::gold(items, pool, level, world))
                .collect();
            show(ctx, contents)
        }
    }
}

/// A whole reward pool, as a chest shows it.
fn reward(ctx: &mut Ctx, pool: u32) -> Result<Vec<pb::ItemDetail>, super::Refused> {
    let contents = rolls::reward(ctx, pool);
    show(ctx, contents)
}

/// Rolled contents as a chest shows them: weapons and armor made whole, the gold as the nature
/// of the pet that follows makes it (game::pets).
pub(super) fn show(
    ctx: &mut Ctx,
    contents: Vec<(u32, i64)>,
) -> Result<Vec<pb::ItemDetail>, super::Refused> {
    let more = f64::from(pets::change(ctx.player, ctx.data(), Trait::ChestGold));
    let mut shown = Vec::with_capacity(contents.len());
    for (id, n) in contents {
        if inventory::is_instance(ctx.data(), id) {
            for _ in 0..n {
                shown.push(temp_storage(inventory::roll_new(ctx, id)?));
            }
        } else {
            let tag = ctx.data().items.tag(id).unwrap_or(0);
            let n = match id {
                GOLD => n + (n as f64 * more).round() as i64,
                _ => n,
            };
            shown.push(temp_storage(inventory::stack_info(id, tag, n)));
        }
    }
    Ok(shown)
}

/// An item shown in a chest, not yet picked up.
fn temp_storage(info: pb::ItemInfo) -> pb::ItemDetail {
    pb::ItemDetail {
        pack_type: pb::item_detail::PackType::TempStorageArea as i32,
        ..inventory::detail(info)
    }
}

fn no_chest(what: String) -> HandlerResult {
    refuse(Status::TreasureBoxNotExist, what)
}

pub fn open(ctx: &mut Ctx, req: pb::TreasureBoxOpenReq) -> HandlerResult {
    if req.loc_type == TreasureBoxLocType::Dungeon as i32 {
        return dungeon::open_chest(ctx, req.treasure_box_index);
    }
    let index = req.treasure_box_index;
    // A field chest opened now (not one dropped in battle, nor one opened before).
    let mut first_open = false;
    let (items, next_refresh_time) = if req.box_type == TreasureBoxType::Dynamic as i32 {
        let Some(drop) = ctx.session.drops.chests.get(&index) else {
            return no_chest(format!("no dropped chest {index}"));
        };
        let (scene_id, holds, rate) = (drop.scene_id, drop.holds, drop.rate);
        let held = drop.contents.clone();
        let items = match held {
            Some(c) => c,
            None => {
                let items = roll_drop(ctx, holds, scene_id, rate)?;
                play_rewards::chest(ctx);
                items
            }
        };
        if let Some(d) = ctx.session.drops.chests.get_mut(&index) {
            d.contents = Some(items.clone());
        }
        (items, 0)
    } else {
        let scene_id = ctx.player.row.scene_id;
        let now = unix_ms();
        let Some(b) = scene_box(ctx, scene_id, index) else {
            return no_chest(format!("no chest {index} in scene {scene_id}"));
        };
        if !b.rewards.is_empty() {
            (b.rewards, b.next_refresh_time) // Opened, not picked up yet
        } else {
            if !available(&b, now) {
                return no_chest(format!("chest {index} is open"));
            }
            let rate = fatigue::next_chest_rate(ctx)?;
            let items = roll(ctx, b.box_id, scene_id, rate)?;
            first_open = true;
            let next = ctx
                .data()
                .chests
                .refresh_secs(b.box_id)
                .map_or(0, |s| now + s * 1000);
            let kept = items.clone();
            scene::update_data(ctx, scene_id, |s| {
                if let Some(b) = s.treasure_boxes.iter_mut().find(|b| b.index == index) {
                    b.state = TreasureBoxState::Open as i32;
                    b.next_refresh_time = next;
                    b.rewards = kept;
                }
            });
            (items, next)
        }
    };
    if first_open {
        fatigue::chest_appeared(ctx)?;
        quests::on(ctx, quests::Event::Chest(ctx.player.row.scene_id));
        play_rewards::chest(ctx);
    }
    ctx.reply(&pb::TreasureBoxOpenRsp {
        status: Status::Ok as i32,
        items,
        next_refresh_time,
    });
    Ok(())
}

/// Puts picked-up chest items into the player's hands. With `packed`, currency goes into the
/// bag and the rest into the exploration bag (game::temp_pack), refused whole when it has no
/// room; otherwise everything goes straight into the bag. Returns the pickup reply's items.
pub(super) fn hand_over(
    ctx: &mut Ctx,
    taken: Vec<pb::ItemInfo>,
    packed: bool,
) -> Result<Vec<pb::ItemDetail>, Refused> {
    if packed {
        temp_pack::check_room(ctx, &taken)?;
    }
    let mut items = Vec::with_capacity(taken.len());
    for info in taken {
        if packed && temp_pack::waits(&info) {
            items.push(temp_pack::put(ctx, info)?);
        } else {
            items.extend(inventory::grant_rolled(ctx, vec![info])?);
        }
    }
    Ok(items)
}

/// What a chest shown in a dungeon still holds when the player leaves: kept like a dropped
/// chest's, mailed once the player is back home (`take_dropped`).
pub(super) fn left_behind(ctx: &mut Ctx, items: Vec<pb::ItemDetail>) {
    let drops = &mut ctx.session.drops;
    let index = FIRST_DROP_INDEX + drops.next;
    drops.next += 1;
    drops.chests.insert(
        index,
        Drop {
            scene_id: ctx.player.row.scene_id,
            holds: Holds::FieldDrop,
            rate: 100, // Rolled already
            contents: Some(items),
        },
    );
}

pub fn pickup(ctx: &mut Ctx, req: pb::TreasureBoxPickupReq) -> HandlerResult {
    if req.loc_type == TreasureBoxLocType::Dungeon as i32 {
        return dungeon::pickup_chest(ctx, req.box_index, req.pick_index);
    }
    let index = req.box_index;
    let dynamic = req.box_type == TreasureBoxType::Dynamic as i32;
    let scene_id = ctx.player.row.scene_id;
    let (mut contents, big) = if dynamic {
        let held = ctx.session.drops.chests.get(&index);
        let Some(c) = held.and_then(|d| d.contents.clone()) else {
            return no_chest(format!("dropped chest {index} is not open"));
        };
        (c, false)
    } else {
        let Some(b) = scene_box(ctx, scene_id, index).filter(|b| !b.rewards.is_empty()) else {
            return no_chest(format!("chest {index} holds nothing to pick up"));
        };
        (b.rewards, cfg::is_big(b.box_id))
    };
    let taken = match usize::try_from(req.pick_index) {
        Ok(i) if i < contents.len() => vec![contents.remove(i)],
        Ok(i) => return no_chest(format!("chest {index} has no item {i}")),
        Err(_) => std::mem::take(&mut contents), // -1: all
    };
    // A big chest's reward, and a dropped chest's in a dungeon, straight into the bag.
    let taken: Vec<pb::ItemInfo> = taken.into_iter().filter_map(|d| d.main_item).collect();
    let packed = ctx.session.dungeon_id == 0 && !big;
    let items = hand_over(ctx, taken, packed)?;
    // Granted: what is left stays in the chest.
    if dynamic {
        if contents.is_empty() {
            ctx.session.drops.chests.remove(&index);
        } else if let Some(d) = ctx.session.drops.chests.get_mut(&index) {
            d.contents = Some(contents);
        }
    } else {
        scene::update_data(ctx, scene_id, |s| {
            if let Some(b) = s.treasure_boxes.iter_mut().find(|b| b.index == index) {
                b.rewards = contents;
            }
        });
    }
    ctx.reply(&pb::TreasureBoxPickupRsp {
        status: Status::Ok as i32,
        items,
    });
    Ok(())
}
