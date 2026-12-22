//! The weather schedule: spells of rain, the same for everyone, and the forecast.

use bugfield::config::WorldSettings;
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
    let f = forecast(&WorldSettings::default(), 1, now);
    let h = hour_at(now);
    assert_eq!(f.len(), 12);
    for (i, p) in f.iter().enumerate() {
        assert_eq!(p.int_value, (h + i as i64).rem_euclid(24));
        assert_eq!(p.string_value, if rainy(h + i as i64) { "1" } else { "0" });
    }
}

/// Rain in the plaza only: the plaza keeps its spells and every other scene stays sunny, in the
/// forecast too.  Rain without a break, there or everywhere.
#[test]
fn where_and_when_it_rains_can_be_set() {
    let settings = |rain_in_plaza_only, always_rain| WorldSettings {
        rain_in_plaza_only,
        always_rain,
        ..Default::default()
    };
    let usual = settings(false, false);
    let mut rained = 0;
    for at in (0..48).map(|h| 1_795_455_360 + h * 60) {
        let there = now(&usual, at);
        rained += i32::from(there == WeatherType::Rainy);
        for (set, plaza, field) in [
            (usual.clone(), there, there),
            (settings(true, false), there, WeatherType::Sunny),
            (settings(true, true), WeatherType::Rainy, WeatherType::Sunny),
            (
                settings(false, true),
                WeatherType::Rainy,
                WeatherType::Rainy,
            ),
        ] {
            assert_eq!(of_scene(&set, PLAZA, at), plaza, "{set:?}");
            assert_eq!(now(&set, at), plaza);
            assert_eq!(of_scene(&set, 1, at), field, "{set:?}");
            let first = |scene| forecast(&set, scene, at)[0].string_value.clone();
            let sign = |w| if w == WeatherType::Rainy { "1" } else { "0" };
            assert_eq!(
                (first(PLAZA), first(1)),
                (sign(plaza).into(), sign(field).into())
            );
        }
        let dry = forecast(&settings(true, true), 1, at);
        assert!(dry.len() == 12 && dry.iter().all(|h| h.string_value == "0"));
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
