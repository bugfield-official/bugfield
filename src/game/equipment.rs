//! New weapons and armor, rolled as the game rolls them (see gamedata::equipment): a level
//! for the player's and world level (`new_level`), each stat a roll of 1-100 the client
//! scales, star 1, a tool's durability.

use rand::seq::SliceRandom;

use super::Ctx;
use crate::gamedata::GameData;
use crate::gamedata::equipment::{self as cfg, ARMOR_MAIN};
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

fn roll() -> u32 {
    rand::random_range(1..=100)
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
    let mut kinds = data.equipment.weapon_random.clone();
    kinds.shuffle(&mut rand::rng());
    let n = rand::random_range(cfg::weapon_random_count(data.items.quality(weapon_id)));
    Some(pb::WeaponInstance {
        weapon_id,
        attack: roll(),
        damage_balance: roll(),
        critical_ratio: roll(),
        random_property: kinds
            .into_iter()
            .take(n)
            .map(|kind| pb::RandomProperty {
                property_type: kind,
                value: roll(),
            })
            .collect(),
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
    Some(pb::ArmorInstance {
        armor_id,
        main_property_type: ARMOR_MAIN[rand::random_range(0..ARMOR_MAIN.len())],
        main_property_val: roll(),
        level,
        property_index,
        ..Default::default()
    })
}
