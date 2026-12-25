//! Pets (the caught Ashen Creatures), each an instance in the bag (bag tag Pet). At most one
//! follows the player (main data's petInstanceId), seen by everyone who sees the player. Its
//! steps come with the player's own movement (PlayerRecorderData.petRecordDataLst), relayed
//! with it.
//!
//!   GetPetReq{startIndex, endIndex} -> {pets [start, end) as they were caught, totalNum,
//!     endIndex: where the list ended}; no endIndex: no pets, the total alone.  The login bag
//!     leaves pets out.
//!   ChangePetReq{petInstanceId} -> {petInstanceId}: the pet that follows from now on, 0: none.
//!     Then UPDATA_PET{petItemId, petName} for everyone who sees the player, empty without one.
//!   PetRenameReq{petInstanceId, name} -> {petInstanceId, name}; UPDATA_PET when that pet is
//!     the one that follows.  A name is as long as a player's may be (1 to
//!     Player_Name_Max_Length characters): else ILLEGAL_LEN, with spaces or control characters
//!     ILLEGAL_CHAR, with a listed word BAD_WORD (game::words).
//!   A pet the player lacks: PET_NOT_FOUND.
//!   PetWarehouseLimitNotice at login: how many pets the player can keep (GlobalConfig
//!     PetBagOriginal).
//!   PetCaptureReq{monsterId, hp, maxHp, catcherId: the tower's item id} in a field fight ->
//!     {success, items [the pet]}, or nothing more when it escaped; then the PackNotice with the
//!     pet and the towers left. A try costs the tower either way. The chance ([pets]) is the
//!     tower's, better in its season, and rises as the monster's health falls. The client then
//!     reports the caught monster dead. A monster that can't be caught or an item that is no
//!     tower: CFG_NOT_FOUND; no tower left ITEM_NOT_ENOUGH; no room PET_GRID_FULL.
//!   The pet that follows helps its player by its nature (`change`): more or fewer slots in the
//!     exploration bag, a better or worse chance in handicraft, more or less gold in chests.
//!   PetDecomposeReq{petInstanceIds} -> {petInstanceIds, items}: the pets released, each giving
//!     from the least to the most of every material of its kind; UPDATA_PET when one of them
//!     followed. A pet the player lacks among them: none is released.

use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use rand::distr::{Distribution, weighted::WeightedIndex};

use super::state::{Item, PlayerState};
use super::{Ctx, HandlerResult, inventory, refuse, scene, words};
use crate::config::PetSettings;
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::pets::{Tower, Trait, tower};
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, SceneActionType, item_info::Item as Kind};

/// A new pet's size (cm) and weight (g).
const SIZE: RangeInclusive<u32> = 60..=250;
const WEIGHT: RangeInclusive<u32> = 80_000..=480_000;

fn of(it: &Item) -> Option<&pb::PetInstance> {
    match it.kind() {
        Some(Kind::Pet(p)) => Some(p),
        _ => None,
    }
}

/// The part of a player's card that shows the pet following them (empty without one).
pub fn shown(player: &PlayerState) -> pb::ScenePlayer {
    player
        .instance(Tag::Pet, player.profile.pet_instance_id)
        .and_then(of)
        .map(|p| pb::ScenePlayer {
            pet_item_id: p.item_id,
            pet_name: p.name.clone(),
            ..Default::default()
        })
        .unwrap_or_default()
}

/// How much the pet following the player changes a trait, as a share of 1 (0: not at all).
pub fn change(player: &PlayerState, data: &GameData, what: Trait) -> f32 {
    let pet = player.instance(Tag::Pet, player.profile.pet_instance_id);
    pet.and_then(of)
        .map_or(0.0, |p| data.pets.change(p.nature_id, p.integrity_id, what))
}

/// How many pets the player can keep.
fn storage(ctx: &Ctx) -> u32 {
    let limit = ctx.data().items.global_number("PetBagOriginal");
    limit.and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
}

pub fn storage_notice(ctx: &Ctx) -> pb::PetWarehouseLimitNotice {
    pb::PetWarehouseLimitNotice {
        status: Status::Ok as i32,
        warehouse_limit: storage(ctx),
    }
}

pub fn list(ctx: &mut Ctx, req: pb::GetPetReq) -> HandlerResult {
    let mut pets: Vec<pb::PetInstance> = (ctx.player.items_tagged(Tag::Pet))
        .filter_map(|it| of(it).cloned())
        .collect();
    pets.sort_by_key(|p| p.instance_id);
    let end = (req.end_index as usize).min(pets.len());
    let start = (req.start_index as usize).min(end);
    ctx.reply(&pb::GetPetRsp {
        status: Status::Ok as i32,
        pets: pets[start..end].to_vec(),
        total_num: pets.len() as u32,
        end_index: end as u32,
    });
    Ok(())
}

pub fn follow(ctx: &mut Ctx, req: pb::ChangePetReq) -> HandlerResult {
    let id = req.pet_instance_id;
    ensure!(
        id == 0 || ctx.player.instance(Tag::Pet, id).is_some(),
        Status::PetNotFound,
        "no pet {id}"
    );
    let changed = ctx.player.profile.pet_instance_id != id;
    if changed {
        ctx.player.profile.pet_instance_id = id;
        ctx.player.save_profile(&mut ctx.uow);
    }
    ctx.reply(&pb::ChangePetRsp {
        status: Status::Ok as i32,
        pet_instance_id: id,
    });
    if changed {
        show(ctx);
    }
    Ok(())
}

pub fn rename(ctx: &mut Ctx, req: pb::PetRenameReq) -> HandlerResult {
    let id = req.pet_instance_id;
    let Some(it) = ctx.player.instance(Tag::Pet, id) else {
        return refuse(Status::PetNotFound, format!("no pet {id}"));
    };
    let name = req.name;
    let max = ctx.data().new_player.name_max;
    let n = name.chars().count();
    ensure!(
        (1..=max).contains(&n),
        Status::IllegalLen,
        "a name of {n} characters (1 to {max})"
    );
    ensure!(
        !name.chars().any(|c| c.is_whitespace() || c.is_control()),
        Status::IllegalChar,
        "a name with spaces or control characters"
    );
    words::allowed(ctx, "pet's name", &name)?;
    let (row, mut info) = (it.row_id, it.info.clone());
    if let Some(Kind::Pet(p)) = info.item.as_mut() {
        p.name.clone_from(&name);
    }
    ctx.player.set_item_info(row, info, &mut ctx.uow);
    ctx.reply(&pb::PetRenameRsp {
        status: Status::Ok as i32,
        pet_instance_id: id,
        name,
    });
    if ctx.player.profile.pet_instance_id == id {
        show(ctx);
    }
    Ok(())
}

/// A tower's chance in percent to catch a monster with `left` of its health (0 to 1).
pub fn chance(odds: &PetSettings, tower: Tower, in_season: bool, left: f64) -> f64 {
    let (full, none) = match tower {
        Tower::Basic => odds.basic,
        Tower::Seasonal(_) if in_season => odds.in_season,
        Tower::Seasonal(_) => odds.off_season,
        Tower::Standard => odds.standard,
        Tower::Quantum => return 100.0,
    };
    none + (full - none) * left.clamp(0.0, 1.0)
}

pub fn capture(ctx: &mut Ctx, req: pb::PetCaptureReq) -> HandlerResult {
    let monster = req.monster_id;
    let Some(pet_id) = ctx.data().pets.of_monster(monster) else {
        return refuse(Status::CfgNotFound, format!("no pet of monster {monster}"));
    };
    let Some(tower) = tower(req.catcher_id) else {
        return refuse(
            Status::CfgNotFound,
            format!("item {} is no tower", req.catcher_id),
        );
    };
    ensure!(
        ctx.session.dungeon_id == 0,
        Status::BadReq,
        "in dungeon {}, not in a field",
        ctx.session.dungeon_id
    );
    ensure!(
        req.max_hp > 0 && req.hp <= req.max_hp,
        Status::BadReq,
        "health {} of {}",
        req.hp,
        req.max_hp
    );
    let room = storage(ctx) as usize;
    ensure!(
        ctx.player.items_tagged(Tag::Pet).count() < room,
        Status::PetGridFull,
        "{room} pets already"
    );
    ensure!(
        ctx.player.count(req.catcher_id) > 0,
        Status::ItemNotEnough,
        "no tower {}",
        req.catcher_id
    );
    let now = unix_now();
    let tz = i64::from(ctx.shared.settings.time_zone);
    let in_season = tower == Tower::Seasonal(ctx.data().pets.season(now, tz));
    let left = req.hp as f64 / req.max_hp as f64;
    let percent = chance(&ctx.shared.settings.pets, tower, in_season, left);
    let caught = rand::random_range(0.0..100.0) < percent;
    let mut items = vec![];
    if caught {
        let pet = roll(ctx, pet_id, now);
        items.push(inventory::detail(inventory::add_pet(ctx, pet)));
    }
    inventory::spend(ctx, &[(req.catcher_id, 1)])?;
    ctx.reply(&pb::PetCaptureRsp {
        status: Status::Ok as i32,
        success: caught,
        items,
    });
    log!(
        ctx.shared.log,
        "pet-capture",
        player = ctx.player.id(),
        monster = monster,
        tower = req.catcher_id,
        percent = percent,
        caught = caught
    );
    Ok(())
}

/// A pet just caught here: its nature, grade, stats, size and weight rolled.
fn roll(ctx: &Ctx, pet_id: u32, now: i64) -> pb::PetInstance {
    let pets = &ctx.data().pets;
    let odds = WeightedIndex::new(ctx.shared.settings.pets.grades).expect("checked at load");
    let grade = odds.sample(&mut rand::rng());
    pb::PetInstance {
        item_id: pet_id,
        level: 1,
        nature_id: pets.natures[rand::random_range(0..pets.natures.len())],
        integrity_id: pets.grades[grade],
        integrity: pets.roll_stats(grade),
        catch_scene_id: ctx.player.row.scene_id,
        catch_time: now,
        size: rand::random_range(SIZE),
        weight: rand::random_range(WEIGHT),
        ..Default::default()
    }
}

pub fn release(ctx: &mut Ctx, req: pb::PetDecomposeReq) -> HandlerResult {
    let ids: BTreeSet<u32> = req.pet_instance_ids.iter().copied().collect();
    let (mut rows, mut gains) = (vec![], vec![]);
    for &id in &ids {
        let Some(it) = ctx.player.instance(Tag::Pet, id) else {
            return refuse(Status::PetNotFound, format!("no pet {id}"));
        };
        rows.push(it.row_id);
        for m in ctx.data().pets.materials(it.item_id) {
            gains.push((m.item_id, rand::random_range(m.count.clone())));
        }
    }
    let items = inventory::grant(ctx, &gains)?;
    ctx.player.remove_items(&rows, &mut ctx.uow);
    let followed = ids.contains(&ctx.player.profile.pet_instance_id);
    if followed {
        ctx.player.profile.pet_instance_id = 0;
        ctx.player.save_profile(&mut ctx.uow);
    }
    let pet_instance_ids: Vec<u32> = ids.into_iter().collect();
    log!(
        ctx.shared.log,
        "pets-released",
        player = ctx.player.id(),
        pets = pet_instance_ids
    );
    ctx.reply(&pb::PetDecomposeRsp {
        status: Status::Ok as i32,
        pet_instance_ids,
        items,
    });
    if followed {
        show(ctx);
    }
    Ok(())
}

/// Everyone who sees the player, told of the pet that follows them now.
fn show(ctx: &mut Ctx) {
    let pet = shown(ctx.player);
    scene::announce_change(ctx, SceneActionType::UpdataPet, pet);
}
