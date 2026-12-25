//! Locking weapons and armor, so that they are not dismantled (game::dismantle).
//!
//!   LockEquipReq{instanceId, equipType} -> {}: a piece not locked is locked, a locked one
//!     unlocked, worn or not; the client changes its own copy on the reply. A piece the player
//!     does not have BAD_REQ. One waiting in the exploration bag is changed there
//!     (game::temp_pack).

use super::{Ctx, HandlerResult, refuse, temp_pack};
use crate::log;
use crate::proto::Status;
use crate::proto::pb::lock_equip_req::LockEquipEquipType as Gear;
use crate::proto::pb::{self, EBagItemTag as Tag, item_info::Item as Kind};

/// Turns a piece's lock; whether it is locked now.
fn turn(info: &mut pb::ItemInfo) -> Option<bool> {
    let lock = match info.item.as_mut()? {
        Kind::Weapon(w) => &mut w.is_lock,
        Kind::Armor(a) => &mut a.is_lock,
        _ => return None,
    };
    *lock = !*lock;
    Some(*lock)
}

pub fn lock(ctx: &mut Ctx, req: pb::LockEquipReq) -> HandlerResult {
    let tag = match req.equip_type() {
        Gear::Weapon => Tag::Weapon,
        Gear::Armor => Tag::Armor,
    };
    let id = req.instance_id;
    let owned = (ctx.player.instance(tag, id)).map(|it| (it.row_id, it.info.clone()));
    let locked = match owned {
        Some((row, mut info)) => {
            let locked = turn(&mut info);
            ctx.player.set_item_info(row, info, &mut ctx.uow);
            locked
        }
        None => {
            let mut locked = None;
            temp_pack::change(ctx, (tag, id), |info| locked = turn(info));
            locked
        }
    };
    let Some(locked) = locked else {
        return refuse(Status::BadReq, format!("no {tag:?} {id}"));
    };
    log!(
        ctx.shared.log,
        "gear-locked",
        player = ctx.player.id(),
        piece = format!("{tag:?} {id}"),
        locked = locked
    );
    ctx.reply(&pb::LockEquipRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}
