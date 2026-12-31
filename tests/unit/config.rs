//! Settings read from bugfield.toml.

use bugfield::config::{BattleSettings, FragmentSettings, LogSettings, Settings};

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

/// [fragments]: every kind of play has its chance unless set; setting one keeps the others; the
/// shipped bugfield.toml holds the same numbers.
#[test]
fn fragments_for_play_have_their_chances_unless_set() {
    let due = FragmentSettings::default();
    assert_eq!(load("").unwrap().fragments, due);
    assert_eq!((due.stamina_percent, due.kill_percent), (75, 20));
    let f = load("[fragments]\nstamina_percent = 0\n")
        .unwrap()
        .fragments;
    let without = FragmentSettings {
        stamina_percent: 0,
        ..due.clone()
    };
    assert_eq!(f, without);
    let shipped = concat!(env!("CARGO_MANIFEST_DIR"), "/bugfield.toml");
    let shipped = bugfield::config::Settings::load(std::path::Path::new(shipped)).unwrap();
    assert_eq!(shipped.fragments, due);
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

/// Settings with an Android program `a` and this [beta_dispatch] body after its address.
fn with_beta(body: &str) -> anyhow::Result<Settings> {
    load(&format!(
        "android_program = \"a\"\n[beta_dispatch]\nlisten = \"127.0.0.1:18882\"\n{body}"
    ))
}

/// [beta_dispatch] is off unless set, the shipped file too.
#[test]
fn the_beta_dispatch_is_off_unless_set() {
    assert!(load("").unwrap().beta_dispatch.is_none());
    let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("bugfield.toml");
    assert!(Settings::load(&shipped).unwrap().beta_dispatch.is_none());
}

/// Its address and a content for either platform or both; [versions] content stays as it is.
#[test]
fn the_beta_dispatch_reads_its_address_and_contents() {
    for (body, pc, android) in [
        ("content = \"pb\"\n", Some("pb"), None),
        ("android_content = \"ab\"\n", None, Some("ab")),
        (
            "content = \"pb\"\nandroid_content = \"ab\"\n",
            Some("pb"),
            Some("ab"),
        ),
    ] {
        let s = with_beta(body).unwrap();
        let beta = s.beta_dispatch.unwrap();
        assert_eq!(beta.listen.to_string(), "127.0.0.1:18882", "{body}");
        assert_eq!(beta.content.as_deref(), pc, "{body}");
        assert_eq!(beta.android_content.as_deref(), android, "{body}");
        assert_eq!(s.content, "c", "{body}");
    }
}

/// A wrong [beta_dispatch] stops the server: a bad or missing address, no content at all, an
/// empty one, a name that is no setting, and Android content without an Android program.
#[test]
fn a_wrong_beta_dispatch_stops_the_server() {
    for wrong in [
        "[beta_dispatch]\nlisten = \"nowhere\"\ncontent = \"pb\"\n",
        "[beta_dispatch]\nlisten = \"127.0.0.1\"\ncontent = \"pb\"\n",
        "[beta_dispatch]\ncontent = \"pb\"\n",
    ] {
        assert!(
            load(&format!("android_program = \"a\"\n{wrong}")).is_err(),
            "{wrong}"
        );
    }
    for wrong in [
        "",
        "content = \"\"\n",
        "android_content = \"\"\n",
        "content = \" \"\nandroid_content = \"ab\"\n",
        "content = \"pb\"\nandroid_content = \" \"\n",
        "content = \"pb\"\npc_content = \"pb\"\n",
        "content = 1\n",
    ] {
        assert!(with_beta(wrong).is_err(), "{wrong:?}");
    }
    let no_android_program = "[beta_dispatch]\nlisten = \"127.0.0.1:18882\"\n";
    assert!(load(&format!("{no_android_program}android_content = \"ab\"\n")).is_err());
    let pc_only = load(&format!("{no_android_program}content = \"pb\"\n")).unwrap();
    assert_eq!(
        pc_only.beta_dispatch.unwrap().content.as_deref(),
        Some("pb")
    );
}

/// The beta version: each platform its own program with its beta content, the usual content
/// where it has none; Android is a client of os 1, every other or missing os is PC. The usual
/// dispatch's versions stay as they are.
#[test]
fn the_beta_version_takes_each_platforms_beta_content() {
    let pcs = ["0", "2", "", "01"];
    let both = with_beta("content = \"pb\"\nandroid_content = \"ab\"\n").unwrap();
    assert_eq!(both.beta_version_for("1"), "a_ab");
    let android_only = with_beta("android_content = \"ab\"\n").unwrap();
    assert_eq!(android_only.beta_version_for("1"), "a_ab");
    let pc_only = with_beta("content = \"pb\"\n").unwrap();
    assert_eq!(pc_only.beta_version_for("1"), "a_c");
    for os in pcs {
        assert_eq!(both.beta_version_for(os), "p_pb", "os {os:?}");
        assert_eq!(android_only.beta_version_for(os), "p_c", "os {os:?}");
        assert_eq!(pc_only.beta_version_for(os), "p_pb", "os {os:?}");
    }
    for s in [&both, &android_only, &pc_only] {
        assert_eq!(s.version_for("1"), "a_c");
        for os in pcs {
            assert_eq!(s.version_for(os), "p_c", "os {os:?}");
        }
    }
}

/// Without an Android program, an Android client is given the PC program, and so PC's beta
/// content.
#[test]
fn without_an_android_program_every_client_takes_pcs_beta_content() {
    let s = load("[beta_dispatch]\nlisten = \"127.0.0.1:18882\"\ncontent = \"pb\"\n").unwrap();
    for os in ["0", "1", "2", ""] {
        assert_eq!(s.beta_version_for(os), "p_pb", "os {os:?}");
    }
}

/// Without a [beta_dispatch], the beta version is the usual one for every platform.
#[test]
fn without_a_beta_dispatch_the_beta_version_is_the_usual_one() {
    for extra in ["", "android_program = \"a\"\n"] {
        let s = load(extra).unwrap();
        for os in ["0", "1", "2", ""] {
            assert_eq!(
                s.beta_version_for(os),
                s.version_for(os),
                "{extra:?} os {os:?}"
            );
        }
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

#[test]
fn no_show_of_our_own_unless_set() {
    assert_eq!(load("").unwrap().world.fireworks_show, None);
    let shipped = concat!(env!("CARGO_MANIFEST_DIR"), "/bugfield.toml");
    let shipped = bugfield::config::Settings::load(std::path::Path::new(shipped)).unwrap();
    assert_eq!(shipped.world.fireworks_show, None);
}

#[test]
fn a_show_of_our_own_reads_its_row_while_and_extra_parties() {
    let show = load("[world.fireworks_show]\nparty = 10007\nfrom = 1798732800\nuntil = 1798992000\nextra = [1798732800]\n")
        .unwrap()
        .world
        .fireworks_show
        .unwrap();
    assert_eq!(
        show,
        bugfield::config::FireworksShow {
            party: 10_007,
            from: 1_798_732_800,
            until: 1_798_992_000,
            extra: vec![1_798_732_800],
        }
    );
    let plain = load("[world.fireworks_show]\nparty = 10007\nfrom = 1\nuntil = 2\n").unwrap();
    assert_eq!(
        plain.world.fireworks_show.unwrap().extra,
        Vec::<i64>::new(),
        "no extra parties"
    );
}

#[test]
fn a_wrong_show_stops_the_server() {
    for body in [
        "party = 10007\nfrom = 1\n",
        "party = 10007\nfrom = 1\nuntil = 2\nwhen = 3\n",
        "party = \"10007\"\nfrom = 1\nuntil = 2\n",
    ] {
        assert!(
            load(&format!("[world.fireworks_show]\n{body}")).is_err(),
            "{body}"
        );
    }
}
