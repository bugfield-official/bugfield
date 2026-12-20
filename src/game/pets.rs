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
//!     ILLEGAL_CHAR.
//!   A pet the player lacks: PET_NOT_FOUND.
//!   PetWarehouseLimitNotice at login: how many pets the player can keep (GlobalConfig
//!     PetBagOriginal).
//! Not built: catching (PetCaptureReq) and releasing (PetDecomposeReq).

use super::state::{Item, PlayerState};
use super::{Ctx, HandlerResult, refuse, scene};
use crate::ensure;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, SceneActionType, item_info::Item as Kind};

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

pub fn storage_notice(ctx: &Ctx) -> pb::PetWarehouseLimitNotice {
    let limit = ctx.data().items.global_number("PetBagOriginal");
    pb::PetWarehouseLimitNotice {
        status: Status::Ok as i32,
        warehouse_limit: limit.and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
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

/// Everyone who sees the player, told of the pet that follows them now.
fn show(ctx: &mut Ctx) {
    let pet = shown(ctx.player);
    scene::announce_change(ctx, SceneActionType::UpdataPet, pet);
}
