//! Fireworks over the plazas (gamedata::fireworks: two parties every evening).
//!
//!   GmNotice{globalNotice {textType Fireworks, context: the party's hour in every language}} to
//!     everyone online when a reminder is due: the client puts the hour into its own text.
//!   FireworksStartNotice{fireworksInfo {fireworksId, fireworksDurationTime,
//!     fireworksStartTime}} to everyone online when a party begins. Who enters a plaza while it
//!     goes on finds it in SceneData.fireworksInfo and joins where it is; the client shows it
//!     in plazas only.
//! A server that starts during a party tells nobody it began. [world] fireworks turns them off;
//! fireworks_ahead_s moves their clock ahead, to see one at another time of the day;
//! [world.fireworks_show] puts a show of our own over a while and adds parties of its own
//! (`party_at`, `extra_begun`, `extra_going_on`).

use super::{Game, notice};
use crate::config::{FireworksShow, WorldSettings};
use crate::gamedata::GameData;
use crate::gamedata::fireworks::{DURATION, PARTY};
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, RollNoticeType};

/// Reminds of a party or starts one, when it is time; called every second or so.
pub fn due(game: &mut Game, now: i64) {
    let settings = &game.world.settings;
    let ahead = settings.fireworks_ahead_s;
    let since = game.fireworks_seen.replace(now).unwrap_or(now);
    if !settings.fireworks {
        return;
    }
    let parties = &game.shared.data.fireworks;
    let show = settings.fireworks_show.as_ref();
    let reminder = parties.reminder(since + ahead, now + ahead);
    let begun = (parties.begun(since + ahead, now + ahead))
        .or_else(|| extra_begun(show, since + ahead, now + ahead))
        .map(|start| (start, party_at(show, start)));
    if let Some(hour) = reminder {
        let told = game.tell_online(&notice::rolling(
            &hour.to_string(),
            RollNoticeType::Fireworks,
        ));
        log!(
            game.shared.log,
            "fireworks-reminder",
            hour = hour,
            sent_to = told
        );
    }
    if let Some((start, party)) = begun {
        let told = game.tell_online(&pb::FireworksStartNotice {
            status: Status::Ok as i32,
            fireworks_info: Some(info(party, start - ahead)),
        });
        log!(
            game.shared.log,
            "fireworks-start",
            party = party,
            sent_to = told
        );
    }
}

/// The party a plaza shows someone who enters it at `now`.
pub fn going_on(data: &GameData, settings: &WorldSettings, now: i64) -> Option<pb::FireworksInfo> {
    let ahead = settings.fireworks_ahead_s;
    let show = settings.fireworks_show.as_ref();
    let start = (data.fireworks.going_on(now + ahead)).max(extra_going_on(show, now + ahead))?;
    settings
        .fireworks
        .then(|| info(party_at(show, start), start - ahead))
}

/// The FireworksParty row a party that starts at `start` shows: the show's own while it runs
/// and at its extra times, else the game's.
pub fn party_at(show: Option<&FireworksShow>, start: i64) -> u32 {
    show.filter(|s| (s.from..s.until).contains(&start) || s.extra.contains(&start))
        .map_or(PARTY, |s| s.party)
}

/// The show's extra party that began after `since` and by `now`.
pub fn extra_begun(show: Option<&FireworksShow>, since: i64, now: i64) -> Option<i64> {
    let extra = show.map_or(&[][..], |s| &s.extra[..]);
    (extra.iter().copied()).find(|&start| since < start && start <= now)
}

/// The start of the show's extra party going on at `now`, if one is.
pub fn extra_going_on(show: Option<&FireworksShow>, now: i64) -> Option<i64> {
    let extra = show.map_or(&[][..], |s| &s.extra[..]);
    (extra.iter().copied())
        .filter(|start| (*start..start + DURATION).contains(&now))
        .max()
}

fn info(party: u32, start: i64) -> pb::FireworksInfo {
    pb::FireworksInfo {
        fireworks_id: party,
        fireworks_duration_time: DURATION as u32,
        fireworks_start_time: start,
    }
}
