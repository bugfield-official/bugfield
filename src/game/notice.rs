//! Notices for everyone online: the client's scrolling notice (GmNotice) with an operator's text,
//! e.g. a warning before maintenance.
//!
//! Operator tools queue a notice in the database (a row in notice_outbox, migration 23). The
//! server takes the queue with the mail outbox, every mail::OUTBOX_EVERY_S, and sends each
//! notice once to every player online at that moment (gm_notice: the text in every language
//! slot, RollNoticeType_None). Players who log in later do not get it. The row keeps when it was
//! taken and how many players got it.
//!
//! A notice is meant for its moment: one queued more than STALE_S before it is taken (the server
//! was down) is not sent (sent_to 0). An empty one is not sent either; a long one is cut to
//! MAX_CHARS.
//!
//! Sent notices are kept a year (KEEP_S), then forgotten: prune() runs at the server's first
//! round and then every PRUNE_EVERY_S (a restart starts the count again). Mail outbox rows are
//! kept.
//!
//! GmNotice also announces fireworks (game::fireworks).

use super::Game;
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::QueuedNotice;

/// A notice older than this when taken is not sent (seconds).
pub const STALE_S: i64 = 300;
/// The longest notice sent (characters).
pub const MAX_CHARS: usize = 500;
/// How long a sent notice's row is kept (seconds): a year.
pub const KEEP_S: i64 = 365 * 86_400;
/// How often old notices are looked for (seconds): a day.
pub const PRUNE_EVERY_S: u64 = 86_400;

/// Forget notices sent more than KEEP_S ago.
pub fn prune(game: &mut Game) {
    let store = game.shared.store.clone();
    let before = unix_now() - KEEP_S;
    game.defer(
        async move { store.call(move |db| db.prune_notices(before)).await },
        move |game, r| match r {
            Ok(0) => {}
            Ok(n) => log!(game.shared.log, "notices-pruned", rows = n, before = before),
            Err(e) => log!(game.shared.log, "notice-outbox-error", why = e.to_string()),
        },
    );
}

/// Take the queued notices and send them.
pub fn take_outbox(game: &mut Game) {
    let store = game.shared.store.clone();
    game.defer(
        async move { store.call(|db| db.take_notices(unix_now())).await },
        |game, r| match r {
            Ok(queued) => {
                for n in queued {
                    send(game, n);
                }
            }
            Err(e) => log!(game.shared.log, "notice-outbox-error", why = e.to_string()),
        },
    );
}

fn send(game: &mut Game, n: QueuedNotice) {
    let text: String = n.text.trim().chars().take(MAX_CHARS).collect();
    let age = unix_now() - n.queued;
    let sent_to = if text.is_empty() {
        log!(game.shared.log, "gm-notice-empty", id = n.id);
        0
    } else if age > STALE_S {
        log!(
            game.shared.log,
            "gm-notice-stale",
            id = n.id,
            age_s = age,
            text = text
        );
        0
    } else {
        let to = game.tell_online(&gm_notice(&text));
        log!(
            game.shared.log,
            "gm-notice",
            id = n.id,
            sent_to = to,
            text = text
        );
        to
    };
    let store = game.shared.store.clone();
    game.defer(
        async move { store.call(move |db| db.notice_sent(n.id, sent_to)).await },
        |game, r| {
            if let Err(e) = r {
                log!(game.shared.log, "notice-outbox-error", why = e.to_string());
            }
        },
    );
}

/// The client's language slots a notice is written for, 0-5, each with the same text.
pub const LANGUAGES: std::ops::RangeInclusive<u32> = 0..=5;

/// A free-text GmNotice as the client reads it (PlayerNoticeSystem.OnRollNoticeListCallback):
/// it reads only global_notice, each entry's context at the player's language slot, and shows
/// that text (UITipsManager.ShowNotice) when text_type is None (Fireworks: the slot is the
/// hour, put into its Firework_Info_Tips text). `notice` is not read: [""].
pub fn gm_notice(text: &str) -> pb::GmNotice {
    rolling(text, pb::RollNoticeType::None)
}

/// A scrolling notice of a kind, with the same `text` in every language slot.
pub fn rolling(text: &str, kind: pb::RollNoticeType) -> pb::GmNotice {
    pb::GmNotice {
        status: Status::Ok as i32,
        notice: vec![String::new()],
        global_notice: vec![pb::LanguageContext {
            context: LANGUAGES.map(|l| (l, text.to_string())).collect(),
            text_type: kind as i32,
        }],
    }
}
