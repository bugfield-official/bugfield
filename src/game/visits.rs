//! Who may come into a player's plaza, and how many came.
//!
//!   SwitchGardenStatusReq{isOpen, password}, in the player's own plaza (elsewhere BAD_REQ):
//!     {isOpen: true} opens it -> {isOpen}; {} closes it ->
//!     {password_expire_time}; {password} locks it with a password -> {password,
//!     password_expire_time}.  A lock lasts GardenPasswordExpireTime (3 days), then the plaza is
//!     open again.  A password is GardenPasswordLen (4) digits: another length ILLEGAL_LEN,
//!     other characters ILLEGAL_CHAR.
//!   Coming in (ChangeSceneChannelReq into another player's plaza, game::scene): a closed plaza
//!     keeps everyone out, SCENE_CHANNEL_PRIVATE, friends too.  A password plaza lets friends in
//!     without it; anyone else without one gets SCENE_CHANNEL_NEED_PASSWORD (the client then
//!     asks for it), and with a wrong one SCENE_CHANNEL_WRONG_PASSWORD.
//!     GardenPasswordPunishCount (5) wrong ones in a row lock the visitor out of that plaza for
//!     the next of GardenPasswordPunishTimeList's waits (60 s ... 3600 s): PLAYER_PASSWORD_LOCKED
//!     until it ends, the right password too.  A visitor's tries for a plaza are forgotten once
//!     TRIES_KEPT_S has passed since their last wrong one and its lockout (prune_tries).
//!   Visits: every entry of another player into the plaza counts. The count is the
//!     channel's while anyone is there, from the owner's stored one when the first comes (their
//!     plaza's SceneGardenData.accessPlayerNum, the same number as GetGardenInfo's accessNum),
//!     and each visit stores it back (game::others); an offline owner's is also put
//!     in their plaza inbox for the "visits and Likes" mail (game::likes).
//!
//! Wrong tries count per visitor and plaza. A right password or a lockout's end starts them
//! again, and a new password starts the lockouts over. Tries are kept in the server's memory (a
//! restart forgets them).

use std::collections::HashMap;

use prost::Message;

use super::{Ctx, HandlerResult, Refused, friendship, others, refuse, scene};
use crate::gamedata::PLAZA;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::System;
use crate::{ensure, log};

/// A visitor's wrong passwords for one plaza.
#[derive(Debug, Default, Clone, Copy)]
pub struct Tries {
    wrong: u32,
    /// Lockouts so far (the next one waits longer).
    lockouts: usize,
    /// Locked out until (unix seconds).
    until: i64,
    /// The last wrong one (unix seconds).
    last: i64,
}

impl Tries {
    /// A wrong password at `now`: the `max`th in a row locks the visitor out for
    /// `lockout_s(lockouts so far)` seconds and starts the count again.
    pub fn wrong_one(&mut self, now: i64, max: u32, lockout_s: impl Fn(usize) -> i64) {
        (self.wrong, self.last) = (self.wrong + 1, now);
        if self.wrong >= max {
            self.until = now + lockout_s(self.lockouts);
            (self.wrong, self.lockouts) = (0, self.lockouts + 1);
        }
    }

    /// Locked out until (unix seconds; in the past when not locked out).
    pub fn until(&self) -> i64 {
        self.until
    }
}

/// Wrong passwords, by (visitor, plaza owner).
pub type PasswordTries = HashMap<(u32, u32), Tries>;

/// How long a visitor's tries are kept after their last wrong one and its lockout (seconds).
pub const TRIES_KEPT_S: i64 = 86_400;

/// Forget the tries of visitors who stopped trying more than TRIES_KEPT_S before `now`.
pub fn prune_tries(tries: &mut PasswordTries, now: i64) {
    tries.retain(|_, t| now - t.last.max(t.until) < TRIES_KEPT_S);
}

/// The plaza's lock as it stands now.
#[derive(Debug, PartialEq, Eq)]
enum Lock<'a> {
    Open,
    Closed,
    Password(&'a str),
}

fn lock(info: &pb::GardenBaseInfo, now: i64) -> Lock<'_> {
    if info.is_open || info.password_expire_time <= now {
        Lock::Open
    } else if info.password.is_empty() {
        Lock::Closed
    } else {
        Lock::Password(&info.password)
    }
}

/// Whether the plaza lets everyone in at `now` (no lock, or a password lock that ran out).
pub fn is_open(info: &pb::GardenBaseInfo, now: i64) -> bool {
    lock(info, now) == Lock::Open
}

/// The player's plaza summary (GardenBaseInfo), its lock as it stands now.
pub fn garden_info(ctx: &Ctx) -> pb::GardenBaseInfo {
    let mut info: pb::GardenBaseInfo = ctx.player.record(System::Gardens, 0, 0).unwrap_or_default();
    if lock(&info, unix_now()) == Lock::Open {
        (info.is_open, info.password, info.password_expire_time) = (true, String::new(), 0);
    }
    info
}

pub fn switch(ctx: &mut Ctx, req: pb::SwitchGardenStatusReq) -> HandlerResult {
    let me = ctx.player.id();
    ensure!(
        ctx.world.location(me) == Some((PLAZA, me)),
        Status::BadReq,
        "not in the player's own plaza"
    );
    let rules = &ctx.data().plaza;
    let (len, lock_s) = (rules.password_len, rules.lock_s);
    let password = req.password;
    if !req.is_open && !password.is_empty() {
        ensure!(
            password.chars().count() == len,
            Status::IllegalLen,
            "a password of {} characters, not {len}",
            password.chars().count()
        );
        ensure!(
            password.chars().all(|c| c.is_ascii_digit()),
            Status::IllegalChar,
            "a password of digits only"
        );
        // A new password starts the lockouts over.
        ctx.world.tries.retain(|(_, owner), _| *owner != me);
    }
    let mut info = garden_info(ctx);
    let rsp = if req.is_open {
        (info.is_open, info.password, info.password_expire_time) = (true, String::new(), 0);
        pb::SwitchGardenStatusRsp {
            status: Status::Ok as i32,
            is_open: true,
            ..Default::default()
        }
    } else {
        let expire = unix_now() + lock_s;
        (info.is_open, info.password, info.password_expire_time) =
            (false, password.clone(), expire);
        pb::SwitchGardenStatusRsp {
            status: Status::Ok as i32,
            password,
            password_expire_time: expire,
            ..Default::default()
        }
    };
    ctx.player
        .put_record(System::Gardens, 0, 0, &info, &mut ctx.uow);
    // Visitors inside stay; who may come next, and whether it can be the hot channel, changes.
    ctx.world.set_plaza_lock((PLAZA, me), info.clone());
    log!(
        ctx.shared.log,
        "plaza-lock",
        player = me,
        open = info.is_open,
        password = !info.password.is_empty()
    );
    ctx.reply(&rsp);
    Ok(())
}

/// Whether the player may come into `owner`'s plaza (its summary `info`) with `password`.
pub fn admit(
    ctx: &mut Ctx,
    owner: u32,
    info: &pb::GardenBaseInfo,
    password: &str,
) -> Result<(), Refused> {
    let (me, now) = (ctx.player.id(), unix_now());
    let wanted = match lock(info, now) {
        Lock::Open => return Ok(()),
        // Closed keeps friends out too; only a password lock lets them in without the password.
        Lock::Closed => return refuse(Status::SceneChannelPrivate, "the plaza is closed"),
        _ if friendship::is_friend(ctx.player, owner) => return Ok(()),
        Lock::Password(p) => p,
    };
    let tries = ctx.world.tries.entry((me, owner)).or_default();
    if tries.until > now {
        return refuse(
            Status::PlayerPasswordLocked,
            format!("locked out of {owner}'s plaza for {} s", tries.until - now),
        );
    }
    if password.is_empty() {
        return refuse(Status::SceneChannelNeedPassword, "no password given");
    }
    if password == wanted {
        tries.wrong = 0;
        return Ok(());
    }
    let rules = &ctx.shared.data.plaza;
    tries.wrong_one(now, rules.tries, |lockouts| rules.lockout_s(lockouts));
    refuse(Status::SceneChannelWrongPassword, "a wrong password")
}

/// A visitor came into `owner`'s plaza: one visit more on its channel's count (`stored`, the
/// owner's, for the first one there), stored back on the owner.
pub fn count(ctx: &mut Ctx, owner: u32, stored: i64) {
    // An offline owner hears of it at their next login (game::likes::report).
    others::once(
        ctx,
        owner,
        "plaza-visit-report",
        |_| {},
        move |db| db.add_to_plaza_inbox(owner, 1, 0),
    );
    let key = (PLAZA, owner);
    let visits = ctx.world.plaza_visits(key).unwrap_or(stored) + 1;
    ctx.world.set_plaza_visits(key, visits);
    others::change(
        ctx,
        owner,
        "plaza-visit",
        move |ctx| store(ctx, visits),
        move |db| {
            db.transaction(|db| {
                if let Some(mut row) = db.scene_row(owner, PLAZA)? {
                    let mut data = pb::SceneData::decode(row.data.as_slice()).unwrap_or_default();
                    data.scene_garden_data
                        .get_or_insert_default()
                        .access_player_num = visits;
                    row.data = data.encode_to_vec();
                    db.put_scene(owner, &row)?;
                }
                Ok(())
            })
        },
    );
}

/// The plaza's visits in a scene data the player is shown: the channel's count if anyone
/// counted one there.
pub fn show(ctx: &Ctx, owner: u32, garden: &mut pb::SceneGardenData) {
    if let Some(visits) = ctx.world.plaza_visits((PLAZA, owner)) {
        garden.access_player_num = visits;
    }
}

fn store(ctx: &mut Ctx, visits: i64) {
    scene::update_data(ctx, PLAZA, |d| {
        d.scene_garden_data
            .get_or_insert_default()
            .access_player_num = visits;
    });
}
