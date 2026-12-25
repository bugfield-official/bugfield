//! New weapons and armor, rolled as the game rolls them (see gamedata::equipment): a level
//! for the player's and world level (`new_level`), each stat a roll of 1-100 the client
//! scales, random properties, star 1, a tool's durability.

use rand::seq::IndexedRandom;

use super::{Ctx, temp_pack};
use crate::gamedata::GameData;
use crate::gamedata::equipment::{self as cfg, ARMOR_RANDOM};
use crate::log;
use crate::proto::pb::{self, item_info::Item as Kind};

/// Give tools made before durability was set (0: the client shows them locked) their table
/// durability; at login, before the bag is sent. Wear is not kept (rods reset on re-casting),
/// so a tool at 0 was never worn down.
pub fn mend_tools(ctx: &mut Ctx) {
    let data = ctx.shared.data.clone();
    let needs_mending = |info: &pb::ItemInfo| match &info.item {
        Some(Kind::Weapon(w)) => w.durability == 0 && data.equipment.durability(w.weapon_id) > 0,
        _ => false,
    };
    let unmended: Vec<(i64, pb::ItemInfo)> = (ctx.player.items.iter())
        .filter(|it| needs_mending(&it.info))
        .map(|it| (it.row_id, it.info.clone()))
        .collect();
    for (row_id, mut info) in unmended {
        let weapon = info.item_id;
        if let Some(Kind::Weapon(w)) = info.item.as_mut() {
            w.durability = data.equipment.durability(w.weapon_id);
        }
        if ctx.player.set_item_info(row_id, info, &mut ctx.uow) {
            log!(
                ctx.shared.log,
                "tool-mended",
                player = ctx.player.id(),
                weapon = weapon
            );
        }
    }
}

/// Give the weapons and armor made without the random properties of their quality those they
/// should have had, once; at login, before the bag is sent. What waits in the exploration bag
/// too; everything else of a piece stays as it is.
pub fn mend_gear(ctx: &mut Ctx) {
    if ctx.player.counter(GEAR_MENDED) != 0 {
        return;
    }
    let data = ctx.shared.data.clone();
    let mend = |info: &mut pb::ItemInfo| match info.item.as_mut() {
        Some(Kind::Weapon(w)) if w.random_property.is_empty() => {
            w.random_property = weapon_random(&data, w.weapon_id, w.level);
            !w.random_property.is_empty()
        }
        Some(Kind::Armor(a)) if a.random_property.is_empty() => {
            a.random_property = armor_random(&data, a.armor_id, a.level);
            !a.random_property.is_empty()
        }
        _ => false,
    };
    let mended: Vec<(i64, pb::ItemInfo)> = (ctx.player.items.iter())
        .filter_map(|it| {
            let mut info = it.info.clone();
            mend(&mut info).then_some((it.row_id, info))
        })
        .collect();
    let mut pieces = temp_pack::change_each(ctx, mend);
    for (row_id, info) in mended {
        pieces += usize::from(ctx.player.set_item_info(row_id, info, &mut ctx.uow));
    }
    ctx.player.set_counter(GEAR_MENDED, 1, &mut ctx.uow);
    if pieces > 0 {
        log!(
            ctx.shared.log,
            "gear-mended",
            player = ctx.player.id(),
            pieces = pieces
        );
    }
}

/// Counter: whether the player's gear was given its random properties (`mend_gear`).
const GEAR_MENDED: &str = "gear_mended";

fn roll() -> u32 {
    rand::random_range(1..=100)
}

fn random_property(kind: i32) -> pb::RandomProperty {
    pb::RandomProperty {
        property_type: kind,
        value: roll(),
    }
}

/// How many random properties a new weapon or armor piece gets.
fn random_count(data: &GameData, item_id: u32, level: u32) -> usize {
    let (count, one_more) = cfg::random_count(data.items.quality(item_id), level);
    count + usize::from(roll() <= one_more)
}

/// The random properties of a weapon of this level; a tool has none.
fn weapon_random(data: &GameData, weapon_id: u32, level: u32) -> Vec<pb::RandomProperty> {
    if data.equipment.durability(weapon_id) > 0 {
        return Vec::new();
    }
    (0..random_count(data, weapon_id, level))
        .filter_map(|_| data.equipment.weapon_random.choose(&mut rand::rng()))
        .map(|&kind| random_property(kind))
        .collect()
}

/// The random properties of a piece of armor of this level.
fn armor_random(data: &GameData, armor_id: u32, level: u32) -> Vec<pb::RandomProperty> {
    (0..random_count(data, armor_id, level))
        .filter_map(|_| {
            ARMOR_RANDOM
                .choose_weighted(&mut rand::rng(), |(_, weight)| *weight)
                .ok()
        })
        .map(|(kind, _)| random_property(*kind as i32))
        .collect()
}

/// The level of a new weapon or armor piece a player gets.
pub fn new_level(data: &GameData, player_level: u32, world_level: u32) -> u32 {
    rand::random_range(data.equipment.new_levels(player_level, world_level))
}

/// The band holding `level` and the level, kept within the table: (propertyIndex, level).
fn level_in(bands: &cfg::Bands, level: u32) -> Option<(u32, u32)> {
    let (index, range) = cfg::band(bands, level)?;
    Some((index, level.clamp(*range.start(), *range.end())))
}

/// A new weapon (instance id 0: the bag gives it one); None for an unknown weapon.
pub fn weapon(data: &GameData, weapon_id: u32, level: u32) -> Option<pb::WeaponInstance> {
    let (property_index, level) = level_in(data.equipment.weapon_bands(weapon_id)?, level)?;
    Some(pb::WeaponInstance {
        weapon_id,
        attack: roll(),
        damage_balance: roll(),
        critical_ratio: roll(),
        random_property: weapon_random(data, weapon_id, level),
        level,
        star: 1,
        property_index,
        durability: data.equipment.durability(weapon_id),
        ..Default::default()
    })
}

/// A new armor piece (instance id 0: the bag gives it one); None for an unknown piece.
pub fn armor(data: &GameData, armor_id: u32, level: u32) -> Option<pb::ArmorInstance> {
    let (property_index, level) = level_in(data.equipment.armor_bands(armor_id)?, level)?;
    let main = data.equipment.armor_main(armor_id);
    Some(pb::ArmorInstance {
        armor_id,
        main_property_type: *main.choose(&mut rand::rng())? as i32,
        main_property_val: roll(),
        random_property: armor_random(data, armor_id, level),
        level,
        property_index,
        ..Default::default()
    })
}
