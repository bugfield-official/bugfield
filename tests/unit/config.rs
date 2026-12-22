//! Settings read from bugfield.toml.

use bugfield::config::{BattleSettings, LogSettings, Settings};

/// A won fight's EXP by player level: the two points (level 8: 225, level 50: 1012), a level
/// between them interpolated, one outside the nearest point's.
#[test]
fn battle_exp_follows_the_player_level() {
    let battle = BattleSettings::default();
    let at = |level| battle.team_exp(level);
    assert_eq!((at(1), at(8), at(50), at(60)), (225, 225, 1012, 1012));
    assert_eq!(at(29), 619, "halfway: 225 + 787 / 2, rounded");
}

fn load(extra: &str) -> anyhow::Result<bugfield::config::Settings> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bugfield.toml");
    let text = format!(
        "[paths]\ndata = \"data\"\nvar = \"var\"\n[versions]\nprogram = \"p\"\ncontent = \"c\"\n{extra}"
    );
    std::fs::write(&path, text).unwrap();
    bugfield::config::Settings::load(&path)
}

#[test]
fn the_account_service_is_off_unless_set() {
    assert!(load("").unwrap().account.is_none());
}

/// [pets]: a chance is a percentage and some grade must come; what is not set keeps its usual
/// value, and a name that is no setting is an error.
#[test]
fn the_odds_of_pets_are_checked() {
    let pets = load("[pets]\nbasic = [0, 100]\n").unwrap().pets;
    assert_eq!((pets.basic, pets.standard), ((0.0, 100.0), (25.0, 70.0)));
    assert_eq!(pets.grades.iter().sum::<u32>(), 100);
    let one = load("[pets]\ngrades = [0, 0, 0, 0, 0, 1]\n").unwrap().pets;
    assert_eq!(one.grades[5], 1);
    for wrong in [
        "basic = [-1, 40]",
        "standard = [10, 101]",
        "in_season = [nan, 40]",
        "off_season = [10]",
        "grades = [0, 0, 0, 0, 0, 0]",
        "grades = [1, 1]",
        "grade = [1, 1, 1, 1, 1, 1]",
    ] {
        assert!(load(&format!("[pets]\n{wrong}\n")).is_err(), "{wrong}");
    }
}

/// [gaps]: a chance is a percentage and every perfect investigation pays; what is not set keeps
/// its usual value.
#[test]
fn the_odds_of_gaps_are_checked() {
    let gaps = load("[gaps]\nfound_percent = 100\n").unwrap().gaps;
    assert_eq!((gaps.found_percent, gaps.perfect), (100.0, [50, 100, 150]));
    assert_eq!((gaps.key_percent, gaps.ticket_percent), (20.0, 10.0));
    for wrong in [
        "found_percent = 101",
        "key_percent = -1",
        "ticket_percent = nan",
        "perfect = [50, 0, 150]",
        "perfect = [50, 100]",
        "perfekt = [50, 100, 150]",
    ] {
        assert!(load(&format!("[gaps]\n{wrong}\n")).is_err(), "{wrong}");
    }
}

/// [photos]: 2 GB in the server's own folder unless set; a bucket needs its place, name and key
/// (found beside the settings); a name that is no setting is an error.
#[test]
fn the_photo_wall_has_a_size_and_a_place() {
    let usual = load("").unwrap().photos;
    assert_eq!((usual.max_mb, usual.reads_per_minute), (2000, 600));
    assert!(usual.bucket.is_none());
    assert_eq!(load("[photos]\nmax_mb = 5\n").unwrap().photos.max_mb, 5);
    assert!(load("[photos]\nmax = 5\n").is_err());
    let bucket = "[photos.bucket]\nendpoint = \"https://host\"\nname = \"wall\"\n";
    assert!(load(bucket).is_err(), "no key");
    let own = load(&format!("{bucket}key = \"photos.key\"\n"))
        .unwrap()
        .photos;
    let key = own.bucket.unwrap().key;
    assert!(key.is_absolute() || key.parent().is_some(), "{key:?}");
    assert!(key.ends_with("photos.key"));
    assert_eq!(own.max_mb, 2000);
}

/// [fragments]: Stamina spends pay every time and fishing casts 17 in 100 unless set; setting
/// one key keeps the other's default; the shipped bugfield.toml holds the same numbers.
#[test]
fn fragments_for_play_have_their_chances_unless_set() {
    let f = load("").unwrap().fragments;
    assert_eq!((f.stamina_percent, f.fishing_percent), (100, 17));
    let f = load("[fragments]\nstamina_percent = 0\n")
        .unwrap()
        .fragments;
    assert_eq!((f.stamina_percent, f.fishing_percent), (0, 17));
    let f = load("[fragments]\nfishing_percent = 100\n")
        .unwrap()
        .fragments;
    assert_eq!((f.stamina_percent, f.fishing_percent), (100, 100));
    let shipped = concat!(env!("CARGO_MANIFEST_DIR"), "/bugfield.toml");
    let f = bugfield::config::Settings::load(std::path::Path::new(shipped))
        .unwrap()
        .fragments;
    assert_eq!((f.stamina_percent, f.fishing_percent), (100, 17));
}

#[test]
fn the_token_lifetime_is_12_hours_unless_set() {
    assert_eq!(load("[auth]\ntoken_ttl = 600\n").unwrap().token_ttl, 600);
    assert_eq!(load("").unwrap().token_ttl, 12 * 3600);
}

#[test]
fn the_account_service_reads_its_address_files_and_device_days() {
    let s = load(
        "[account]\nlisten = \"0.0.0.0:18443\"\ncert = \"tls/cert.pem\"\nkey = \"tls/key.pem\"\n",
    )
    .unwrap();
    let a = s.account.unwrap();
    assert_eq!(a.listen.to_string(), "0.0.0.0:18443");
    assert_eq!(a.public_port, 18443, "the listened port unless told");
    assert_eq!(
        a.cert,
        s.data.parent().unwrap().join("tls/cert.pem"),
        "beside the file"
    );
    assert_eq!(a.device_ttl, 30 * 86_400);
    let s = load(
        "[account]\nlisten = \"127.0.0.1:8443\"\npublic_port = 443\ncert = \"c\"\nkey = \"k\"\ndevice_days = 7\n",
    )
    .unwrap();
    let a = s.account.unwrap();
    assert_eq!((a.public_port, a.device_ttl), (443, 7 * 86_400));
}

#[test]
fn a_wrong_account_section_stops_the_server() {
    for wrong in [
        "[account]\nlisten = \"nowhere\"\ncert = \"c\"\nkey = \"k\"\n",
        "[account]\nlisten = \"0.0.0.0:1\"\ncert = \"c\"\n",
        "[account]\nlisten = \"0.0.0.0:1\"\ncert = \"c\"\nkey = \"k\"\ndevice_days = 0\n",
        "[account]\nlisten = \"0.0.0.0:1\"\ncert = \"c\"\nkey = \"k\"\nplain_http = true\n",
    ] {
        assert!(load(wrong).is_err(), "{wrong}");
    }
}

/// `android_program` is optional; set, Android (os 1) is told it and everyone else the PC
/// program, always with the shared content.
#[test]
fn each_platform_has_its_own_program() {
    let plain = load("").unwrap();
    assert_eq!(plain.android_program, None);
    for os in ["0", "1", "2", ""] {
        assert_eq!(
            plain.version_for(os),
            "p_c",
            "no Android program, os {os:?}"
        );
    }
    let both = load("android_program = \"a\"\n").unwrap();
    assert_eq!(both.android_program.as_deref(), Some("a"));
    assert_eq!(both.version_for("1"), "a_c");
    for os in ["0", "2", "", "01"] {
        assert_eq!(both.version_for(os), "p_c", "os {os:?}");
    }
}

#[test]
fn the_log_leaves_request_lines_out_and_keeps_seven_files_of_200_mb_unless_set() {
    let usual = LogSettings {
        requests: false,
        max_mb: 200,
        keep: 7,
    };
    assert_eq!(load("").unwrap().log, usual);
    let set = load("[log]\nrequests = true\nmax_mb = 5\nkeep = 1").unwrap();
    let want = LogSettings {
        requests: true,
        max_mb: 5,
        keep: 1,
    };
    assert_eq!(set.log, want);
    // One key alone leaves the others as they are.
    let dev = load("[log]\nrequests = true").unwrap().log;
    assert_eq!((dev.requests, dev.max_mb, dev.keep), (true, 200, 7));
    // The shipped file spells out the defaults.
    let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("bugfield.toml");
    assert_eq!(Settings::load(&shipped).unwrap().log, usual);
}

#[test]
fn a_wrong_log_section_stops_the_server() {
    for wrong in [
        "max_mb = 0",
        "keep = 0",
        "max_mb = -1",
        "keep = -1",
        "requests = \"no\"",
        "request = false",
    ] {
        assert!(load(&format!("[log]\n{wrong}")).is_err(), "{wrong}");
    }
}
