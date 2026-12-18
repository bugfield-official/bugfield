//! Starting the server program: which settings it reads.

use std::path::Path;
use std::process::{Command, Output};

/// The program started in `folder` to bring the database up to date, then exit.
fn migrate(folder: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bugfield-server"))
        .current_dir(folder)
        .args(args)
        .arg("--migrate")
        .output()
        .unwrap()
}

/// Settings whose runtime files go to `var` beside them.
fn settings_in(folder: &Path, name: &str, var: &str) {
    let text = format!(
        "[paths]\ndata = \"data\"\nvar = \"{var}\"\n[versions]\nprogram = \"p\"\ncontent = \"c\"\n"
    );
    std::fs::write(folder.join(name), text).unwrap();
}

#[test]
fn the_settings_are_the_folders_unless_named() {
    let dir = tempfile::tempdir().unwrap();
    settings_in(dir.path(), "bugfield.toml", "usual");
    settings_in(dir.path(), "other.toml", "named");
    assert!(migrate(dir.path(), &[]).status.success());
    assert!(dir.path().join("usual/bugfield.db").exists());
    assert!(!dir.path().join("named").exists());
    let named = migrate(dir.path(), &["--config", "other.toml"]);
    assert!(named.status.success());
    assert!(dir.path().join("named/bugfield.db").exists());
}

#[test]
fn your_own_settings_come_before_the_shipped_ones() {
    let dir = tempfile::tempdir().unwrap();
    settings_in(dir.path(), "bugfield.toml", "shipped");
    settings_in(dir.path(), "bugfield.prod.toml", "own");
    settings_in(dir.path(), "other.toml", "named");
    assert!(migrate(dir.path(), &[]).status.success());
    assert!(dir.path().join("own/bugfield.db").exists());
    assert!(!dir.path().join("shipped").exists());
    let named = migrate(dir.path(), &["--config", "other.toml"]);
    assert!(named.status.success());
    assert!(dir.path().join("named/bugfield.db").exists());
}

#[cfg(unix)]
#[test]
fn own_settings_that_do_not_open_stop_it() {
    let dir = tempfile::tempdir().unwrap();
    settings_in(dir.path(), "bugfield.toml", "shipped");
    let own = dir.path().join("bugfield.prod.toml");
    let stops = || {
        let out = migrate(dir.path(), &[]);
        assert!(!out.status.success());
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains("bugfield.prod.toml"), "{said}");
        assert!(!dir.path().join("shipped").exists());
    };
    std::os::unix::fs::symlink("gone.toml", &own).unwrap();
    stops();
    std::fs::remove_file(&own).unwrap();
    std::fs::write(&own, "[paths").unwrap();
    stops();
}

#[test]
fn without_settings_it_stops_and_says_which_file_it_wants() {
    let dir = tempfile::tempdir().unwrap();
    for args in [&[][..], &["--config", "missing.toml"]] {
        let out = migrate(dir.path(), args);
        assert!(!out.status.success());
        let wanted = args.last().unwrap_or(&"bugfield.toml");
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains(wanted), "{said}");
    }
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "nothing made"
    );
}
