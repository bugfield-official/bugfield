//! Promotion Certificates past a Salvager's last star.
//!
//! Each is worth Character_FullStarQuality{q}_Exchange then: 8 Stardust for an SSR Salvager, 3 for
//! an SR. The client has no request for it, so the server looks:
//!   - `instead`: certificates that come in (a mail, a reward, a shop) for a Salvager with all
//!     their stars come as the Stardust itself;
//!   - `settle`: the last star leaves some over: they are paid in its reply's items;
//!   - `owed`: main data, for what a player already holds.
//!
//! Certificates of a Salvager below the last star, or one the player lacks, stay for promotions.

use super::{Ctx, HandlerResult, PlayerState, Refused, inventory};
use crate::gamedata::GameData;
use crate::gamedata::characters::CharacterCfg;
use crate::proto::pb;

/// Whether the player has this Salvager with every star.
fn finished(player: &PlayerState, cfg: &CharacterCfg) -> bool {
    let most = cfg.stars.keys().max().copied().unwrap_or(0);
    player.character(cfg.id).is_some_and(|c| c.star >= most)
}

/// What one certificate of this Salvager is worth past the last star.
fn worth(data: &GameData, cfg: &CharacterCfg) -> Option<(u32, i64)> {
    data.gacha.certificate_pay(data.items.quality(cfg.id))
}

/// `gains` with the certificates nobody can use any more as what they are worth.
pub fn instead(ctx: &Ctx, gains: &[(u32, i64)]) -> Vec<(u32, i64)> {
    let data = ctx.data();
    let paid = |item: u32| {
        let cfg = (data.characters.values()).find(|c| c.repeat_item == item && item != 0)?;
        worth(data, cfg).filter(|_| finished(ctx.player, cfg))
    };
    (gains.iter())
        .map(|&(item, n)| match paid(item) {
            Some((pay, each)) => (pay, n.saturating_mul(each)),
            None => (item, n),
        })
        .collect()
}

/// The certificates left of a Salvager with every star, paid. Returns what came for them.
pub fn settle(ctx: &mut Ctx, char_id: u32) -> Result<Vec<pb::ItemDetail>, Refused> {
    let Some(cfg) = ctx.data().characters.get(&char_id) else {
        return Ok(vec![]);
    };
    let certificate = cfg.repeat_item;
    let held = ctx.player.count(certificate);
    if held <= 0 || !finished(ctx.player, cfg) {
        return Ok(vec![]);
    }
    let Some((pay, each)) = worth(ctx.data(), cfg) else {
        return Ok(vec![]);
    };
    inventory::spend(ctx, &[(certificate, held)])?;
    inventory::grant(ctx, &[(pay, held.saturating_mul(each))])
}

/// Every certificate the player holds past a last star, paid.
pub fn owed(ctx: &mut Ctx) -> HandlerResult {
    let mut ids: Vec<u32> = (ctx.data().characters.values())
        .filter(|c| ctx.player.count(c.repeat_item) > 0)
        .map(|c| c.id)
        .collect();
    ids.sort_unstable();
    for id in ids {
        settle(ctx, id)?;
    }
    Ok(())
}
