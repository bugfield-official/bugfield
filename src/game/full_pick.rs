//! The full pick: for enough pulls on a banner, one Salvager of the player's choice, once
//! (gamedata::gacha::FullPick: 300 on Regular Recruitment, any of its SSR Salvagers).
//!
//!   GachaFullPickReq{gachaId, itemId} -> {item: the Salvager}, then the PackNotice. From then
//!     on the banner's GachaInfo has hasFullPick, and the client hides the button. A banner
//!     that isn't open GACHA_ERR ({} too); one without a pick, or too few pulls,
//!     GACHA_FULL_PICK_NOT_EXIST; picked before GACHA_ALREADY_FULL_PICK; a Salvager not among
//!     the choices GACHA_ITEM_NOT_EXIST.
//!
//! It is no pull: it costs nothing, gives no Skin Coupons, and leaves the pull count, the pity
//! and the history as they are. A Salvager the player has pays as any duplicate
//! (inventory::give_character).

use super::{Ctx, HandlerResult, gacha, inventory, refuse};
use crate::ensure;
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb;

pub fn choose(ctx: &mut Ctx, req: pb::GachaFullPickReq) -> HandlerResult {
    let now = unix_now();
    let (banner, item) = (req.gacha_id, req.item_id);
    let open = ctx.data().gacha.banner(banner).filter(|b| b.open_at(now));
    let Some(b) = open.cloned() else {
        return refuse(Status::GachaErr, format!("banner {banner} is not open"));
    };
    let Some(pick) = b.full_pick else {
        return refuse(
            Status::GachaFullPickNotExist,
            format!("banner {banner} has no full pick"),
        );
    };
    let mut info = gacha::info(ctx, &b);
    ensure!(
        !info.has_full_pick,
        Status::GachaAlreadyFullPick,
        "the full pick of banner {banner} is used"
    );
    ensure!(
        info.gacha_times >= pick.pulls,
        Status::GachaFullPickNotExist,
        "{} of {} pulls on banner {banner}",
        info.gacha_times,
        pick.pulls
    );
    ensure!(
        ctx.data().gacha.pool_items(pick.pool, now).contains(&item),
        Status::GachaItemNotExist,
        "item {item} is no choice of banner {banner}"
    );
    let mut detail = inventory::give_character(ctx, item, &[])?;
    detail.extra_quality = ctx.data().items.quality(item);
    inventory::show(ctx, detail.clone());
    info.has_full_pick = true;
    gacha::save(ctx, &info);
    ctx.reply(&pb::GachaFullPickRsp {
        status: Status::Ok as i32,
        item: vec![detail],
    });
    log!(
        ctx.shared.log,
        "full-pick",
        player = ctx.player.id(),
        banner = banner,
        item = item
    );
    Ok(())
}
