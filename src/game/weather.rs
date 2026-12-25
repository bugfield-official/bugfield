//! Weather: sunny or rainy, the same for every player, by game hour.
//!
//! Rain comes in spells of 4 or 5 game hours, one or two a game day: each block of 12 game hours
//! rains once with a chance of 3 in 4, for 4 or 5 hours from a start inside the block, picked
//! from the block's number so every player and every restart agree.
//!
//!   GenericSceneBReq{generic_msg_id 4 WeatherForecast} -> params: the current game hour, then
//!     for it and the 11 after, int_value = the hour (0-23), string_value "1" rain / "0" not.
//!   SceneWeatherChangeNotice{weatherType} to everyone when it starts or stops raining; the
//!   weather is in SceneData.weatherType on entering a scene.
//!
//! With [world] rain_in_plaza_only the plazas alone have it and every other scene stays sunny: for
//! a client whose rain is drawn as something that belongs to the plaza, as snow for Christmas.  always_rain: to see it at any time.

use crate::config::WorldSettings;
use crate::proto::Status;
use crate::proto::pb::{self, WeatherType};

use super::scene::game_seconds;
use crate::gamedata::PLAZA;

const HOUR: i64 = 3600;
const BLOCK_HOURS: i64 = 12;
const FORECAST_HOURS: i64 = 12;

/// splitmix64: a well-mixed number from a block number.
pub(super) fn mix(n: i64) -> u64 {
    let mut z = (n as u64).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Whether it rains in absolute game hour `h` (hours since the game clock's start).
pub fn rainy(h: i64) -> bool {
    let block = h.div_euclid(BLOCK_HOURS);
    let r = mix(block);
    if r.is_multiple_of(4) {
        return false; // A dry block
    }
    let len = 4 + ((r >> 8) % 2) as i64;
    let start = ((r >> 16) % (BLOCK_HOURS - len + 1) as u64) as i64;
    let at = h.rem_euclid(BLOCK_HOURS);
    (start..start + len).contains(&at)
}

/// The absolute game hour at unix time `now`.
pub fn hour_at(now_s: i64) -> i64 {
    game_seconds(now_s).div_euclid(HOUR)
}

/// Whether it rains in a scene in absolute game hour `h`.
fn wet(settings: &WorldSettings, scene_id: u32, h: i64) -> bool {
    (scene_id == PLAZA || !settings.rain_in_plaza_only) && (settings.always_rain || rainy(h))
}

/// The weather of a scene.
pub fn of_scene(settings: &WorldSettings, scene_id: u32, now_s: i64) -> WeatherType {
    if wet(settings, scene_id, hour_at(now_s)) {
        WeatherType::Rainy
    } else {
        WeatherType::Sunny
    }
}

/// The weather where it rains at all.
pub fn now(settings: &WorldSettings, now_s: i64) -> WeatherType {
    of_scene(settings, PLAZA, now_s)
}

/// This game hour and the 11 after, for a scene.
pub fn forecast(settings: &WorldSettings, scene_id: u32, now_s: i64) -> Vec<pb::CommonParam> {
    let h = hour_at(now_s);
    (h..h + FORECAST_HOURS)
        .map(|x| pb::CommonParam {
            int_value: x.rem_euclid(24),
            string_value: if wet(settings, scene_id, x) { "1" } else { "0" }.into(),
            ..Default::default()
        })
        .collect()
}

pub fn change_notice(w: WeatherType) -> pb::SceneWeatherChangeNotice {
    pb::SceneWeatherChangeNotice {
        status: Status::Ok as i32,
        weather_type: w as i32,
    }
}
