//! The client's archive: settings and progress flags it saves on the server under free text
//! keys (which guide pages were shown, the battle button mode, camera follow mode, ...).
//!
//!   GetArchiveInfoReq{key}        -> the value (no key in the reply, no value if unset)
//!   SetArchiveInfoReq{key, value} -> stored; the reply echoes both. Refused BAD_REQ: an empty
//!     key, a key or value over MAX_LEN bytes, a new key past MAX_KEYS (players use under 50).

use super::{Ctx, HandlerResult};
use crate::ensure;
use crate::proto::{Status, pb};

/// Longest key and value kept (keys are short labels; values are flags and dates).
const MAX_LEN: usize = 1024;
/// Most keys a player keeps: a safety cap, well above the under 50 that players use.
pub const MAX_KEYS: usize = 256;

pub fn get(ctx: &mut Ctx, req: pb::GetArchiveInfoReq) -> HandlerResult {
    let value = ctx
        .player
        .archive
        .get(&req.key)
        .cloned()
        .unwrap_or_default();
    ctx.reply(&pb::GetArchiveInfoRsp {
        status: Status::Ok as i32,
        key: String::new(),
        value,
    });
    Ok(())
}

pub fn set(ctx: &mut Ctx, req: pb::SetArchiveInfoReq) -> HandlerResult {
    ensure!(
        !req.key.is_empty() && req.key.len() <= MAX_LEN && req.value.len() <= MAX_LEN,
        Status::BadReq,
        "archive key/value sizes {}/{}",
        req.key.len(),
        req.value.len()
    );
    let held = ctx.player.archive.len();
    ensure!(
        held < MAX_KEYS || ctx.player.archive.contains_key(&req.key),
        Status::BadReq,
        "a new archive key past {MAX_KEYS}"
    );
    ctx.player
        .set_archive(req.key.clone(), req.value.clone(), &mut ctx.uow);
    ctx.reply(&pb::SetArchiveInfoRsp {
        status: Status::Ok as i32,
        key: req.key,
        value: req.value,
    });
    Ok(())
}
