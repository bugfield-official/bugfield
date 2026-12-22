//! The weather schedule: spells of rain, the same for everyone, and the forecast.

use bugfield::game::weather::{forecast, hour_at, now, of_scene, rainy};
use bugfield::gamedata::PLAZA;
use bugfield::proto::pb::WeatherType;

#[test]
fn rain_comes_in_spells_of_four_or_five_hours() {
    let hours: Vec<bool> = (0..12 * 1000).map(rainy).collect();
    let mut spells = Vec::new();
    let mut run = 0;
    for r in &hours {
        if *r {
            run += 1;
        } else if run > 0 {
            spells.push(run);
            run = 0;
        }
    }
    // A spell may touch the next block's: then it is 8-10 long, still whole spells.
    assert!(
        spells.iter().all(|s| matches!(s, 4 | 5 | 8 | 9 | 10)),
        "{spells:?}"
    );
    let wet_blocks = (0..1000)
        .filter(|b| (b * 12..b * 12 + 12).any(rainy))
        .count();
    assert!(
        (700..800).contains(&wet_blocks),
        "about 3 blocks in 4 rain: {wet_blocks}"
    );
}

#[test]
fn the_forecast_is_the_next_twelve_game_hours() {
    let now = 1_795_455_360;
    let f = forecast(1, false, now);
    let h = hour_at(now);
    assert_eq!(f.len(), 12);
    for (i, p) in f.iter().enumerate() {
        assert_eq!(p.int_value, (h + i as i64).rem_euclid(24));
        assert_eq!(p.string_value, if rainy(h + i as i64) { "1" } else { "0" });
    }
}

/// With rain in the plaza only, the plaza keeps its spells and every other scene stays sunny, in
/// the forecast too.  Without it all have the same.
#[test]
fn rain_can_be_the_plazas_alone() {
    let hours = (0..48).map(|h| 1_795_455_360 + h * 60);
    let mut rained = 0;
    for at in hours {
        let there = now(at);
        rained += i32::from(there == WeatherType::Rainy);
        assert_eq!(of_scene(PLAZA, true, at), there);
        assert_eq!(of_scene(1, true, at), WeatherType::Sunny);
        assert_eq!(of_scene(1, false, at), there);
        assert_eq!(of_scene(PLAZA, false, at), there);
        assert_eq!(forecast(PLAZA, true, at), forecast(1, false, at));
        let dry = forecast(1, true, at);
        assert_eq!(dry.len(), 12);
        assert!(dry.iter().all(|h| h.string_value == "0"));
    }
    assert!((1..48).contains(&rained), "both weathers came: {rained}");
}

/// The game clock: TOD_UPDATE pushes at these unix times carry these todTime values.
#[test]
fn the_game_clock_matches_the_pushed_times() {
    use bugfield::game::scene::game_seconds;
    for (unix_s, pushed) in [
        (1_795_753_189_i64, 57_072_i64),
        (1_795_753_250, 60_000),
        (1_795_753_860, 2_880),
        (1_795_754_287, 23_376),
    ] {
        let ours = game_seconds(unix_s).rem_euclid(86_400);
        // A push arrives up to half a real second after its time: 24 game seconds.
        assert!(
            (ours - pushed).abs() <= 24,
            "at {unix_s}: ours {ours}, pushed {pushed}"
        );
    }
}
