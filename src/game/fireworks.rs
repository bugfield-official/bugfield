//! Fireworks over the plazas (gamedata::fireworks: two parties every evening).
//!
//!   GmNotice{globalNotice {textType Fireworks, context: the party's hour in every language}} to
//!     everyone online when a reminder is due: the client puts the hour into its own text.
//!   FireworksStartNotice{fireworksInfo {fireworksId, fireworksDurationTime,
//!     fireworksStartTime}} to everyone online when a party begins. Who enters a plaza while it
//!     goes on finds it in SceneData.fireworksInfo and joins where it is; the client shows it
//!     in plazas only.
//! A server that starts during a party tells nobody it began. [world] fireworks turns them off;
//! fireworks_ahead_s moves their clock ahead, to see one at another time of the day.

use super::{Game, notice};
use crate::config::WorldSettings;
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
    let reminder = parties.reminder(since + ahead, now + ahead);
    let begun = parties.begun(since + ahead, now + ahead);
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
    if let Some(start) = begun {
        let told = game.tell_online(&pb::FireworksStartNotice {
            status: Status::Ok as i32,
            fireworks_info: Some(info(start - ahead)),
        });
        log!(game.shared.log, "fireworks-start", sent_to = told);
    }
}

/// The party a plaza shows someone who enters it at `now`.
pub fn going_on(data: &GameData, settings: &WorldSettings, now: i64) -> Option<pb::FireworksInfo> {
    let ahead = settings.fireworks_ahead_s;
    let start = data.fireworks.going_on(now + ahead)?;
    settings.fireworks.then(|| info(start - ahead))
}

fn info(start: i64) -> pb::FireworksInfo {
    pb::FireworksInfo {
        fireworks_id: PARTY,
        fireworks_duration_time: DURATION as u32,
        fireworks_start_time: start,
    }
}
