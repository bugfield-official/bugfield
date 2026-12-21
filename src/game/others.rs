//! Changing another player's data from a request (a friendship, a like on their plaza).
//!
//! After the request's own writes, the change goes where the other player is: through their
//! session when they are online (their state and the database, with any notice), else straight
//! into the database.
//!
//! `change`: once the database write is done, through their session too if they logged in
//! meanwhile (their login may have read their data before the write). So it can be applied
//! twice and must come out the same: it sets values, it never adds to them.
//! `once`: one or the other, never both, so it may add (a reward, a count to report later); what
//! a player logging in meanwhile misses waits in the database for their next login.

use super::{Ctx, Game};
use crate::log;
use crate::store::{Db, Result};

/// Change player `other`: `online` on their session's context, else `offline` on the database.
pub fn change(
    ctx: &Ctx,
    other: u32,
    why: &'static str,
    online: impl Fn(&mut Ctx) + Send + 'static,
    offline: impl FnOnce(&mut Db) -> Result<()> + Send + 'static,
) {
    let store = ctx.shared.store.clone();
    ctx.defer(async {}, move |game: &mut Game, ()| {
        if in_session(game, other, why, |ctx| online(ctx)) {
            return;
        }
        game.defer(
            async move { store.call(offline).await },
            move |game: &mut Game, written| match written {
                Ok(()) => {
                    in_session(game, other, why, |ctx| online(ctx));
                }
                Err(e) => log!(
                    game.shared.log,
                    "store-error",
                    player = other,
                    why = e.to_string()
                ),
            },
        );
    });
}

/// Change player `other` once: `online` on their session's context, else `offline` on the
/// database.
pub fn once(
    ctx: &Ctx,
    other: u32,
    why: &'static str,
    online: impl FnOnce(&mut Ctx) + Send + 'static,
    offline: impl FnOnce(&mut Db) -> Result<()> + Send + 'static,
) {
    let store = ctx.shared.store.clone();
    ctx.defer(async {}, move |game: &mut Game, ()| {
        if game.session_of(other).is_some() {
            in_session(game, other, why, online);
            return;
        }
        game.defer(
            async move { store.call(offline).await },
            move |game: &mut Game, written| {
                if let Err(e) = written {
                    log!(
                        game.shared.log,
                        "store-error",
                        player = other,
                        why = e.to_string()
                    );
                }
            },
        );
    });
}

/// Run `f` on `other`'s session context; false if they are offline.
pub(super) fn in_session(
    game: &mut Game,
    other: u32,
    why: &'static str,
    f: impl FnOnce(&mut Ctx),
) -> bool {
    let Some(sid) = game.session_of(other) else {
        return false;
    };
    game.with_ctx(sid, None, |ctx| {
        ctx.request = why;
        f(ctx);
    })
    .is_some()
}
