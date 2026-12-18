//! Weapon attachments (the protocol's Inscription; gamedata::attachments): one per battle
//! weapon, held at a level 1-10 and installed at that level's price.
//!
//! An attachment is one bag item (tag Inscription: its id, level and the weapon it is on); the
//! weapon names it too (WeaponInstance.inscription1).
//!
//!   Gained (quest rewards, mail, anything granting it): the first one comes at level 1, each
//!     more raises it one level, up to its last (the table's 10; one more at the last changes
//!     nothing and is logged). Shown as the attachment with its new level.
//!   WeaponInscriptionInlaidReq{weaponInstanceId, inscriptionId} -> {weaponInstances,
//!     inscriptions}: the weapon now holding it (and the weapon it left, if it was on another),
//!     the attachment (and the one it displaced, now on no weapon). Costs the attachment's
//!     current level's gold and items (the client shows that level's: InscriptionData
//!     .UpdateConfig), paid at every install, then the bag's new counts (PackNotice). The client
//!     reads only those two lists (InscriptionSystem.OnWeaponInlayAddCallback); `items` stays
//!     empty.
//!   WeaponInscriptionRemoveReq{weaponInstanceId} -> {weaponInstanceId}: free; a weapon with
//!     none is OK too.
//! Refused BAD_REQ: no weapon named, or not the player's; an
//! attachment unknown or not held, for another weapon kind (NewWeaponSystemType) or a
//! gathering tool, on a weapon below the slot's strengthening level (the client locks the slot:
//! Set_Inlay_Lock), or already on that weapon. Too little gold or items: ITEM_NOT_ENOUGH.
//! A change on a weapon a team member wears is shown to the scene (UPDATE_INSCRIPTION).
//! At login, quests finished before attachments could be granted pay what they owe (`owed`).

use std::collections::BTreeMap;

use super::{Ctx, HandlerResult, Refused, inventory, quests, refuse, scene};
use crate::ensure;
use crate::gamedata::GameData;
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, SceneActionType, item_info::Item as Kind};

pub fn install(ctx: &mut Ctx, req: pb::WeaponInscriptionInlaidReq) -> HandlerResult {
    let (weapon_id, id) = (req.weapon_instance_id, req.inscription_id);
    let Some((weapon_row, mut weapon)) = weapon_of(ctx, weapon_id) else {
        return refuse(Status::BadReq, format!("no weapon {weapon_id}"));
    };
    let data = ctx.shared.data.clone();
    let Some(cfg) = data.attachments.get(id) else {
        return refuse(Status::BadReq, format!("no attachment {id}"));
    };
    let Some((row, mut attachment)) = held(ctx, id) else {
        return refuse(Status::BadReq, format!("attachment {id} is not held"));
    };
    let system = data.weapon_system.get(&weapon.weapon_id).copied();
    ensure!(
        system.is_some_and(|s| GameData::is_battle_system(s) && cfg.fits(s)),
        Status::BadReq,
        "attachment {id} does not fit weapon {weapon_id} (kind {system:?})"
    );
    ensure!(
        weapon.strength_level >= data.attachments.unlock_level,
        Status::BadReq,
        "weapon {weapon_id} at strengthening level {}: the slot is locked",
        weapon.strength_level
    );
    ensure!(
        attachment.weapon_instance_id != weapon_id,
        Status::BadReq,
        "attachment {id} is on weapon {weapon_id} already"
    );
    let level = attachment.level.clamp(1, cfg.max_level());
    let cost = cfg.cost(level).unwrap_or_default().to_vec();
    inventory::spend(ctx, &cost)?;

    let (mut weapons, mut attachments) = (vec![], vec![]);
    let left = attachment.weapon_instance_id;
    if let Some((from_row, mut from)) = weapon_of(ctx, left) {
        from.inscription1 = 0;
        put_weapon(ctx, from_row, &from);
        weapons.push(from);
    }
    if let Some((old_row, mut old)) = on_weapon(ctx, weapon_id) {
        old.weapon_instance_id = 0;
        put(ctx, old_row, &old);
        attachments.push(old);
    }
    attachment.weapon_instance_id = weapon_id;
    put(ctx, row, &attachment);
    attachments.insert(0, attachment);
    weapon.inscription1 = id;
    put_weapon(ctx, weapon_row, &weapon);
    weapons.insert(0, weapon);
    ctx.reply(&pb::WeaponInscriptionInlaidRsp {
        status: Status::Ok as i32,
        weapon_instances: weapons.clone(),
        inscriptions: attachments,
        items: vec![],
    });
    announce(ctx, &weapons);
    log!(
        ctx.shared.log,
        "attachment-installed",
        player = ctx.player.id(),
        attachment = id,
        level = level,
        weapon = weapon_id,
        from = left,
        cost = cost
    );
    Ok(())
}

pub fn remove(ctx: &mut Ctx, req: pb::WeaponInscriptionRemoveReq) -> HandlerResult {
    let weapon_id = req.weapon_instance_id;
    let Some((weapon_row, mut weapon)) = weapon_of(ctx, weapon_id) else {
        return refuse(Status::BadReq, format!("no weapon {weapon_id}"));
    };
    let removed = on_weapon(ctx, weapon_id).map(|(row, mut a)| {
        a.weapon_instance_id = 0;
        put(ctx, row, &a);
        a.inscription_id
    });
    let changed = removed.is_some() || weapon.inscription1 != 0;
    if weapon.inscription1 != 0 {
        weapon.inscription1 = 0;
        put_weapon(ctx, weapon_row, &weapon);
    }
    ctx.reply(&pb::WeaponInscriptionRemoveRsp {
        status: Status::Ok as i32,
        weapon_instance_id: weapon_id,
    });
    if changed {
        announce(ctx, &[weapon]);
        log!(
            ctx.shared.log,
            "attachment-removed",
            player = ctx.player.id(),
            attachment = removed.unwrap_or(0),
            weapon = weapon_id
        );
    }
    Ok(())
}

/// `n` more of an attachment (inventory::grant): new at level `n`, else `n` levels up, never
/// past its last. The attachment as it is now, for the reply; its row is in the PackNotice.
pub fn give(ctx: &mut Ctx, id: u32, n: i64) -> Result<pb::ItemInfo, Refused> {
    let Some(max) = ctx.data().attachments.get(id).map(|a| a.max_level()) else {
        return refuse(Status::CfgNotFound, format!("no attachment {id}"));
    };
    let n = u32::try_from(n).unwrap_or(u32::MAX);
    let (row, mut a) = match held(ctx, id) {
        Some(found) => found,
        None => {
            let a = pb::Inscription {
                inscription_id: id,
                level: n.min(max),
                weapon_instance_id: 0,
            };
            let row = ctx.player.add_item(
                super::state::Item {
                    row_id: ctx.shared.new_item_row(),
                    item_id: id,
                    tag: Tag::Inscription as i32,
                    instance_id: 0,
                    num: 1,
                    info: info(&a),
                },
                &mut ctx.uow,
            );
            ctx.bag.row(row);
            return Ok(info(&a));
        }
    };
    let level = a.level.saturating_add(n).min(max);
    if level == a.level {
        log!(
            ctx.shared.log,
            "attachment-at-last-level",
            player = ctx.player.id(),
            attachment = id,
            level = level
        );
        return Ok(info(&a));
    }
    a.level = level;
    put(ctx, row, &a);
    ctx.bag.row(row);
    if let Some((_, w)) = weapon_of(ctx, a.weapon_instance_id) {
        announce(ctx, &[w]);
    }
    Ok(info(&a))
}

/// The levels finished quests should have given (before attachments could be granted they
/// were skipped): each attachment raised to the count of its sources finished, never lowered.
pub fn owed(ctx: &mut Ctx) -> HandlerResult {
    let mut due: BTreeMap<u32, u32> = BTreeMap::new();
    for s in &ctx.data().attachments.sources {
        let Some(q) = quests::quest(ctx.player, s.quest) else {
            continue;
        };
        let times = if s.first_only {
            u32::from(q.complete_count > 0)
        } else {
            q.complete_count
        };
        *due.entry(s.attachment).or_default() += times;
    }
    let owed: Vec<(u32, i64)> = (due.into_iter())
        .filter_map(|(id, n)| {
            let max = ctx.data().attachments.get(id)?.max_level();
            let have = held(ctx, id).map_or(0, |(_, a)| a.level);
            let short = n.min(max).saturating_sub(have);
            (short > 0).then_some((id, i64::from(short)))
        })
        .collect();
    if owed.is_empty() {
        return Ok(());
    }
    log!(
        ctx.shared.log,
        "attachments-owed",
        player = ctx.player.id(),
        levels = format!("{owed:?}")
    );
    inventory::grant(ctx, &owed).map(|_| ())
}

/// The attachment on a weapon that is gone goes back to the bag, on no weapon.
pub fn unseat(ctx: &mut Ctx, weapon_id: u32) {
    if let Some((row, mut a)) = on_weapon(ctx, weapon_id) {
        a.weapon_instance_id = 0;
        put(ctx, row, &a);
        ctx.bag.row(row);
    }
}

fn info(a: &pb::Inscription) -> pb::ItemInfo {
    pb::ItemInfo {
        item_id: a.inscription_id,
        item_tag: Tag::Inscription as i32,
        item: Some(Kind::Inscription(*a)),
        ..Default::default()
    }
}

/// The player's attachment of this id: its row and state.
fn held(ctx: &Ctx, id: u32) -> Option<(i64, pb::Inscription)> {
    ctx.player.items_of(id).find_map(|it| match it.kind() {
        Some(Kind::Inscription(a)) => Some((it.row_id, *a)),
        _ => None,
    })
}

/// The attachment on a weapon, if any.
fn on_weapon(ctx: &Ctx, weapon_id: u32) -> Option<(i64, pb::Inscription)> {
    if weapon_id == 0 {
        return None;
    }
    ctx.player
        .items_tagged(Tag::Inscription)
        .find_map(|it| match it.kind() {
            Some(Kind::Inscription(a)) if a.weapon_instance_id == weapon_id => {
                Some((it.row_id, *a))
            }
            _ => None,
        })
}

/// The player's weapon of this instance id (none for 0).
fn weapon_of(ctx: &Ctx, instance_id: u32) -> Option<(i64, pb::WeaponInstance)> {
    let it = (instance_id != 0)
        .then(|| ctx.player.instance(Tag::Weapon, instance_id))
        .flatten()?;
    match it.kind() {
        Some(Kind::Weapon(w)) => Some((it.row_id, w.clone())),
        _ => None,
    }
}

fn put(ctx: &mut Ctx, row: i64, a: &pb::Inscription) {
    ctx.player.set_item_info(row, info(a), &mut ctx.uow);
}

fn put_weapon(ctx: &mut Ctx, row: i64, w: &pb::WeaponInstance) {
    let Some(mut info) = ctx.player.item_by_row(row).map(|it| it.info.clone()) else {
        return;
    };
    info.item = Some(Kind::Weapon(w.clone()));
    ctx.player.set_item_info(row, info, &mut ctx.uow);
}

/// Show the scene the attachment of each weapon a team member wears.
fn announce(ctx: &mut Ctx, weapons: &[pb::WeaponInstance]) {
    for wearer in weapons.iter().map(|w| w.wearer_id).filter(|id| *id != 0) {
        let slot = scene::team_slot(ctx, wearer, |full, sc| {
            (sc.inscription_id, sc.inscription_lv) = (full.inscription_id, full.inscription_lv)
        });
        if slot.is_some() {
            scene::announce(ctx, SceneActionType::UpdateInscription, slot);
        }
    }
}
