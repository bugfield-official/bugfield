//! Which gathering tool of each kind a character carries: CharacterAppearance's per-kind
//! instance ids (fishing rod, water bottle, axe, net, gloves, hammer, vehicle, shovel).
//!
//! The client offers a kind of tool in a field's interaction menu only while the character's
//! slot for it holds a tool (GatherItemUtil.OnCheckGatherWeapon: an empty slot is greyed out,
//! "LifeWeapon_Npc_Unlock" / "..._MoonStone_..._Unlock": buy it first). So:
//!   - the first tool of a kind a player gets fills that slot of every character lacking one,
//!     and CharacterAppearanceUpdateNotice{appearance} goes out before the reply (the notice,
//!     then the reply, then PackNotice).  The client applies the notice to all its characters
//!     (PlayerModel.UpdateCharacterAppearance), so it carries the team leader's appearance.
//!   - a new character starts with the player's tools in its slots.
//!   - at login, slots still empty while the player holds a tool of that kind are filled
//!     (players whose tools came before this rule), before the main data is sent.
//!
//!   UpdateCharacterAppearanceReq{charId, appearance} -> the character's appearance as asked;
//!     {OK, charId, appearance: as asked}.  The client sends only the looks it changes (the
//!     umbrella alone), so a field left 0 keeps what the character wears: a badge, umbrella or
//!     tool is changed, never taken off.  The reply names the same looks and no others: the
//!     client takes each one in it for changed and keeps the rest.  CHAR_NOT_EXIST for a
//!     character the player lacks; GATHER_WEAPON_TYPE_DIFFER for a tool slot naming no owned
//!     tool of that kind.
//!     A badge or umbrella changed must be a held item of its bag tag (Badge, Umbrella): of
//!     another kind CFG_NOT_FOUND, not held ITEM_NOT_ENOUGH (the client lists only held ones).
//!     One already worn stays as it is: a new character wears the starting umbrella before the
//!     first plaza reward brings it.

use super::{Ctx, HandlerResult, PlayerState, inventory, quests, refuse};
use crate::ensure;
use crate::gamedata::GameData;
use crate::log;
use crate::proto::pb::{
    self, CharacterAppearance as Appearance, EBagItemTag, EPlayerAppearanceType as Look,
    EWeaponType as W,
};
use crate::proto::{Status, pb::item_info::Item as Kind};

/// The tool kinds with a slot, and the slot.
const KINDS: [W; 8] = [
    W::FishingRod,
    W::WaterBottle,
    W::LoggingAxe,
    W::InsectNet,
    W::CollectionGloves,
    W::MiningHammer,
    W::Vehicle,
    W::Shovel,
];

fn slot(a: &mut Appearance, kind: W) -> Option<&mut u32> {
    Some(match kind {
        W::FishingRod => &mut a.fishing_rod_instance_id,
        W::WaterBottle => &mut a.water_bottle_instance_id,
        W::LoggingAxe => &mut a.logging_axe_instance_id,
        W::InsectNet => &mut a.insect_net_instance_id,
        W::CollectionGloves => &mut a.collection_gloves_instance_id,
        W::MiningHammer => &mut a.mining_hammer_instance_id,
        W::Vehicle => &mut a.vehicle_instance_id,
        W::Shovel => &mut a.shovel_instance_id,
        _ => return None,
    })
}

/// A held weapon's kind and instance id.
fn tool_of(data: &GameData, info: &pb::ItemInfo) -> Option<(W, u32)> {
    match &info.item {
        Some(Kind::Weapon(w)) => Some((data.equipment.weapon_type(w.weapon_id)?, w.instance_id)),
        _ => None,
    }
}

/// The player's first tool (lowest instance id) of each kind.
fn held(p: &PlayerState, data: &GameData) -> Vec<(W, u32)> {
    let mut out: Vec<(W, u32)> = Vec::new();
    for it in p.items_tagged(EBagItemTag::Weapon) {
        let Some((kind, id)) = tool_of(data, &it.info) else {
            continue;
        };
        if !KINDS.contains(&kind) {
            continue;
        }
        match out.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, have)) => *have = (*have).min(id),
            None => out.push((kind, id)),
        }
    }
    out
}

/// Fill a new character's empty slots with the player's tools.
pub fn equip_held(p: &PlayerState, data: &GameData, a: &mut Appearance) {
    for (kind, id) in held(p, data) {
        if let Some(s) = slot(a, kind).filter(|s| **s == 0) {
            *s = id;
        }
    }
}

/// Fill empty slots of every character with `tools`; returns whether any changed.
fn fill(ctx: &mut Ctx, tools: &[(W, u32)]) -> bool {
    let mut any = false;
    for mut ch in ctx.player.characters.clone() {
        let a = ch.character_appearance.get_or_insert_with(Default::default);
        let mut changed = false;
        for &(kind, id) in tools {
            if let Some(s) = slot(a, kind).filter(|s| **s == 0) {
                *s = id;
                changed = true;
            }
        }
        if changed {
            ctx.player.put_character(ch, &mut ctx.uow);
            any = true;
        }
    }
    any
}

/// At login: slots left empty while a tool of their kind is held.
pub fn mend_slots(ctx: &mut Ctx) {
    let tools = held(ctx.player, ctx.data());
    if fill(ctx, &tools) {
        log!(
            ctx.shared.log,
            "tool-slots-filled",
            player = ctx.player.id()
        );
    }
}

/// A weapon just put in the bag: a tool fills the empty slots of its kind (see the notes).
pub fn gained(ctx: &mut Ctx, info: &pb::ItemInfo) {
    let Some(tool) = tool_of(ctx.data(), info).filter(|(k, _)| KINDS.contains(k)) else {
        return;
    };
    if !fill(ctx, &[tool]) || ctx.request == "PlayerLoginReq" {
        return; // At login the main data carries it
    }
    let leader = ctx.player.team().first().copied();
    let appearance = leader
        .or_else(|| ctx.player.characters.first().map(|c| c.character_id))
        .and_then(|c| ctx.player.character(c))
        .and_then(|c| c.character_appearance);
    ctx.notify(&pb::CharacterAppearanceUpdateNotice {
        status: Status::Ok as i32,
        appearance,
    });
    log!(
        ctx.shared.log,
        "tool-slot-filled",
        player = ctx.player.id(),
        kind = tool.0.as_str_name(),
        tool = tool.1
    );
}

pub fn update(ctx: &mut Ctx, req: pb::UpdateCharacterAppearanceReq) -> HandlerResult {
    let Some(mut ch) = ctx.player.character(req.char_id).cloned() else {
        return refuse(
            Status::CharNotExist,
            format!("no character {}", req.char_id),
        );
    };
    let mut asked = req.appearance.unwrap_or_default();
    for kind in KINDS {
        let id = *slot(&mut asked, kind).expect("every kind has a slot");
        if id == 0 {
            continue;
        }
        let owned = ctx
            .player
            .instance(EBagItemTag::Weapon, id)
            .and_then(|it| tool_of(ctx.data(), &it.info))
            .is_some_and(|(k, _)| k == kind);
        ensure!(
            owned,
            Status::GatherWeaponTypeDiffer,
            "{}: no owned tool {id}",
            kind.as_str_name()
        );
    }
    let worn = ch.character_appearance.unwrap_or_default();
    let now = kept(worn, asked);
    for (id, was, tag) in [
        (now.badge, worn.badge, EBagItemTag::Badge),
        (now.umbrella_id, worn.umbrella_id, EBagItemTag::Umbrella),
    ] {
        if id != 0 && id != was {
            inventory::check_held(ctx, id, tag, Status::CfgNotFound, Status::ItemNotEnough)?;
        }
    }
    ch.character_appearance = Some(now);
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&pb::UpdateCharacterAppearanceRsp {
        status: Status::Ok as i32,
        char_id: req.char_id,
        appearance: Some(asked),
    });
    if now.badge != worn.badge {
        quests::on(ctx, quests::Event::CardChanged);
    }
    for kind in looks_changed(&worn, &now) {
        quests::on(ctx, quests::Event::LookChanged(kind as u32));
    }
    Ok(())
}

/// The appearance `asked` leaves the character in: each field it leaves 0 keeps what `worn`
/// has.
fn kept(mut worn: Appearance, mut asked: Appearance) -> Appearance {
    let keep = |a: &mut u32, w: u32| {
        if *a == 0 {
            *a = w;
        }
    };
    keep(&mut asked.badge, worn.badge);
    keep(&mut asked.umbrella_id, worn.umbrella_id);
    for kind in KINDS {
        let w = *slot(&mut worn, kind).expect("every kind has a slot");
        keep(slot(&mut asked, kind).expect("every kind has a slot"), w);
    }
    asked
}

/// The EPlayerAppearanceType of each look that differs from `worn` to `now` (the umbrella, the
/// tools).
fn looks_changed(worn: &Appearance, now: &Appearance) -> Vec<Look> {
    [
        (worn.umbrella_id, now.umbrella_id, Look::Umbrella),
        (
            worn.insect_net_instance_id,
            now.insect_net_instance_id,
            Look::InsectNet,
        ),
        (
            worn.logging_axe_instance_id,
            now.logging_axe_instance_id,
            Look::LoggingAxe,
        ),
        (
            worn.water_bottle_instance_id,
            now.water_bottle_instance_id,
            Look::WaterBottle,
        ),
        (
            worn.mining_hammer_instance_id,
            now.mining_hammer_instance_id,
            Look::MiningHammer,
        ),
        (
            worn.collection_gloves_instance_id,
            now.collection_gloves_instance_id,
            Look::CollectionGloves,
        ),
        (
            worn.fishing_rod_instance_id,
            now.fishing_rod_instance_id,
            Look::FishingRod,
        ),
    ]
    .into_iter()
    .filter(|(was, is, _)| was != is)
    .map(|(_, _, look)| look)
    .collect()
}
