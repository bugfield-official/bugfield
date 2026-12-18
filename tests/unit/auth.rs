//! Launcher accounts: names, passwords and their hashes, attempt limits, the store's account
//! and device rows, and the owner's set-password.

use std::time::{Duration, Instant};

use bugfield::auth::rules::new_token;
use bugfield::auth::rules::{
    Limiter, NAME_LEN, PASSWORD_LEN, PRUNE_ABOVE, Refused, SetPasswordError, check_name,
    check_password, hash_password, set_password, verify_nothing, verify_password,
};
use bugfield::game::player::renew_logins_every_ms;
use bugfield::log::unix_now;
use bugfield::store::Db;
use bugfield::store::accounts::MAX_DEVICES;

#[test]
fn names_are_plain_ascii_of_three_to_twenty_four() {
    assert_eq!(NAME_LEN, 3..=24);
    for good in [
        "abc",
        "Kai",
        "a.b-c_d",
        "player9",
        &"a".repeat(24),
        "9lives",
        "1.5",
    ] {
        assert_eq!(check_name(good), Ok(()), "{good:?}");
    }
    for bad in [
        "",
        "ab",
        &"a".repeat(25),
        "_abc",
        ".abc",
        "-abc",
        "with space",
        "tab\there",
        "naïve",
        "名前です",
        "a/b",
        "a@b",
        "12345",
        "000",
    ] {
        assert_eq!(check_name(bad), Err(Refused::BadName), "{bad:?}");
    }
    assert_eq!(Refused::BadName.code(), "bad-name");
}

#[test]
fn passwords_count_characters_and_are_not_the_name() {
    assert_eq!(PASSWORD_LEN, 8..=128);
    assert_eq!(check_password("kai", "12345678"), Ok(()));
    assert_eq!(check_password("kai", "1234567"), Err(Refused::BadPassword));
    assert_eq!(check_password("kai", &"x".repeat(128)), Ok(()));
    assert_eq!(
        check_password("kai", &"x".repeat(129)),
        Err(Refused::BadPassword)
    );
    // Characters, not bytes: 8 characters (6 Cyrillic letters and 2 digits) are 14 bytes.
    assert_eq!(check_password("kai", "пароль12"), Ok(()));
    assert_eq!(check_password("kai", &"密".repeat(128)), Ok(()));
    assert_eq!(
        check_password("kai", &"密".repeat(129)),
        Err(Refused::BadPassword)
    );
    assert_eq!(
        check_password("longname", "LONGNAME"),
        Err(Refused::BadPassword)
    );
    assert_eq!(
        check_password("longname", "longname"),
        Err(Refused::BadPassword)
    );
    assert_eq!(check_password("longname", "longname1"), Ok(()));
    assert_eq!(Refused::BadPassword.code(), "bad-password");
}

#[test]
fn passwords_are_kept_as_argon2id_hashes_with_their_own_salt() {
    let hash = hash_password("correct horse");
    assert!(
        hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
        "{hash}"
    );
    assert!(!hash.contains("correct horse"));
    assert_ne!(
        hash,
        hash_password("correct horse"),
        "a fresh salt each time"
    );
    assert!(verify_password("correct horse", &hash));
    assert!(!verify_password("correct horsE", &hash));
    assert!(!verify_password("", &hash));
    for garbage in ["", "plain text", "$argon2id$v=19$broken"] {
        assert!(!verify_password("correct horse", garbage), "{garbage:?}");
    }
    verify_nothing("anything");
}

#[test]
fn a_limiter_holds_a_key_back_until_its_oldest_event_leaves_the_window() {
    let window = Duration::from_secs(600);
    let mut limiter = Limiter::new(3, window);
    let t0 = Instant::now();
    for i in 0..3 {
        assert!(limiter.allows("a", t0), "{i}");
        limiter.record("a", t0 + Duration::from_secs(i));
    }
    assert!(!limiter.allows("a", t0 + Duration::from_secs(10)));
    assert!(
        limiter.allows("b", t0 + Duration::from_secs(10)),
        "keys are apart"
    );
    // The first event leaves the window: one more is allowed, not three.
    let later = t0 + window;
    assert!(limiter.allows("a", later));
    limiter.record("a", later);
    assert!(!limiter.allows("a", later));
    limiter.clear("a");
    assert!(limiter.allows("a", later));
}

#[test]
fn taking_an_event_back_leaves_the_keys_others() {
    let mut limiter = Limiter::new(2, Duration::from_secs(600));
    let t0 = Instant::now();
    let t1 = t0 + Duration::from_secs(1);
    let now = t0 + Duration::from_secs(2);
    limiter.record("a", t0);
    limiter.record("a", t1);
    assert!(!limiter.allows("a", now));
    limiter.take_back("a", t1);
    assert!(limiter.allows("a", now), "one event left");
    limiter.take_back("a", t1);
    limiter.record("a", now);
    assert!(
        !limiter.allows("a", now),
        "nothing at t1 any more: nothing more taken"
    );
    limiter.take_back("a", t0);
    limiter.take_back("a", now);
    assert_eq!(limiter.keys(), 0, "a key with no events left is dropped");
    limiter.take_back("never seen", t0);
    assert_eq!(limiter.keys(), 0);
}

#[test]
fn pruning_waits_for_twice_the_keys_it_left() {
    let window = Duration::from_secs(60);
    let mut limiter = Limiter::new(1, window);
    let t0 = Instant::now();
    for i in 0..=PRUNE_ABOVE {
        limiter.record(&format!("live{i}"), t0);
    }
    // Past the limit: a pruning, but every key is still within the window.
    limiter.record("one more", t0);
    assert_eq!(limiter.keys(), PRUNE_ABOVE + 2);
    // The old keys leave the window, yet no pruning until the keys pass twice what the last
    // pruning left.
    let later = t0 + window;
    for i in 0..PRUNE_ABOVE {
        limiter.record(&format!("new{i}"), later);
    }
    assert_eq!(limiter.keys(), 2 * PRUNE_ABOVE + 2, "no pruning yet");
    limiter.record("x", later);
    limiter.record("y", later);
    assert_eq!(
        limiter.keys(),
        PRUNE_ABOVE + 2,
        "the old ones went at last; the new ones, x and y stay"
    );
}

#[test]
fn a_limiter_drops_keys_with_nothing_left_in_the_window() {
    let window = Duration::from_secs(60);
    let mut limiter = Limiter::new(1, window);
    let t0 = Instant::now();
    for i in 0..10_001 {
        limiter.record(&format!("old{i}"), t0);
    }
    assert_eq!(limiter.keys(), 10_001);
    limiter.record("new", t0 + window);
    assert_eq!(limiter.keys(), 1, "only the fresh key stays");
}

fn db() -> Db {
    Db::open_in_memory().unwrap()
}

#[test]
fn names_are_unique_in_any_letter_case() {
    let mut db = db();
    let uid = db
        .transaction(|db| db.create_account_with_password("Kai", "h1"))
        .unwrap()
        .unwrap();
    for other in ["kai", "KAI", "Kai"] {
        assert_eq!(
            db.transaction(|db| db.create_account_with_password(other, "h2"))
                .unwrap(),
            None,
            "{other}"
        );
    }
    let found = db.credentials_by_name("kAI").unwrap().unwrap();
    assert_eq!((found.uid, found.name.as_str()), (uid, "Kai"));
    assert_eq!(found.password_hash.as_deref(), Some("h1"));
    assert_eq!(db.credentials_by_name("nobody").unwrap(), None);
}

#[test]
fn accounts_made_before_passwords_have_none() {
    let db = db();
    db.create_account("old").unwrap();
    let found = db.credentials_by_name("old").unwrap().unwrap();
    assert_eq!(found.password_hash, None);
}

/// An account's stored hash by its number: the one set last, none before a password is set,
/// none for a number no account has.
#[test]
fn the_password_hash_is_found_by_account_number() {
    let mut db = db();
    let old = db.create_account("old").unwrap();
    let kai = db
        .transaction(|db| db.create_account_with_password("kai", "h1"))
        .unwrap()
        .unwrap();
    assert_eq!(db.password_hash(old).unwrap(), None);
    assert_eq!(db.password_hash(kai).unwrap().as_deref(), Some("h1"));
    assert_eq!(db.password_hash(kai + 100).unwrap(), None);
    db.transaction(|db| db.set_password_hash(kai, "h2"))
        .unwrap();
    assert_eq!(db.password_hash(kai).unwrap().as_deref(), Some("h2"));
    assert_eq!(db.password_hash(old).unwrap(), None, "the other account");
}

#[test]
fn devices_last_their_time_renew_on_use_and_end_on_logout() {
    let mut db = db();
    let uid = db.create_account("kai").unwrap();
    let token = new_token();
    db.transaction(|db| db.issue_device(uid, 3600, &token))
        .unwrap();
    let account = db.use_device(&token, 3600).unwrap().unwrap();
    assert_eq!((account.uid, account.name.as_str()), (uid, "kai"));
    assert_eq!(
        db.use_device(&new_token(), 3600).unwrap(),
        None,
        "unknown token"
    );
    assert_eq!(db.use_device("", 3600).unwrap(), None);
    assert!(db.revoke_device(&token).unwrap());
    assert!(!db.revoke_device(&token).unwrap(), "already gone");
    assert_eq!(db.use_device(&token, 3600).unwrap(), None);
    // An expired device does not work.
    let stale = new_token();
    db.transaction(|db| db.issue_device(uid, -1, &stale))
        .unwrap();
    assert_eq!(db.use_device(&stale, 3600).unwrap(), None);
}

/// One game login per account, whichever launcher started it: logging any of its launchers
/// out ends it. An unknown device ends nobody's.
#[test]
fn logging_a_launcher_out_ends_the_accounts_game_login() {
    let mut db = db();
    let uid = db.create_account("kai").unwrap();
    let other = db.create_account("ren").unwrap();
    let (device, game, theirs) = (new_token(), new_token(), new_token());
    db.transaction(|db| {
        db.issue_device(uid, 3600, &device)?;
        db.issue_token(uid, 3600, &game)?;
        db.issue_token(other, 3600, &theirs)
    })
    .unwrap();
    assert!(db.token_valid(uid, &game).unwrap());

    assert!(!db.transaction(|db| db.revoke_device(&new_token())).unwrap());
    assert!(
        db.token_valid(uid, &game).unwrap(),
        "an unknown device ends nothing"
    );

    assert!(db.transaction(|db| db.revoke_device(&device)).unwrap());
    assert!(!db.token_valid(uid, &game).unwrap());
    assert!(
        db.token_valid(other, &theirs).unwrap(),
        "another account's stays"
    );
}

/// A new password logs every launcher out and ends the game login; other accounts keep theirs.
#[test]
fn a_new_password_ends_the_game_login_and_every_launcher() {
    let mut db = db();
    let uid = db.create_account("kai").unwrap();
    let other = db.create_account("ren").unwrap();
    let (device, game, theirs) = (new_token(), new_token(), new_token());
    db.transaction(|db| {
        db.issue_device(uid, 3600, &device)?;
        db.issue_token(uid, 3600, &game)?;
        db.issue_token(other, 3600, &theirs)
    })
    .unwrap();
    set_password(&mut db, "KAI", "a new long secret").unwrap();
    assert!(!db.token_valid(uid, &game).unwrap());
    assert_eq!(db.use_device(&device, 3600).unwrap(), None);
    assert!(db.token_valid(other, &theirs).unwrap());
}

/// Renewing moves a current game login's end to `ttl` from now, for each account named.
#[test]
fn renewing_keeps_current_game_logins_from_now() {
    let mut db = db();
    let (kai, ren, mio) = (
        db.create_account("kai").unwrap(),
        db.create_account("ren").unwrap(),
        db.create_account("mio").unwrap(),
    );
    let (game, theirs, others) = (new_token(), new_token(), new_token());
    db.transaction(|db| {
        db.issue_token(kai, 60, &game)?;
        db.issue_token(ren, 60, &theirs)?;
        db.issue_token(mio, 60, &others)
    })
    .unwrap();
    let mio_ends = db.token_expires(mio).unwrap();

    let renewed = db
        .transaction(|db| db.renew_tokens(&[kai, ren], 7200))
        .unwrap();
    assert_eq!(renewed, 2);
    let now = unix_now();
    for uid in [kai, ren] {
        let ends = db.token_expires(uid).unwrap().unwrap();
        assert!((now + 7199..=now + 7200).contains(&ends), "{uid}: {ends}");
    }
    assert!(db.token_valid(kai, &game).unwrap(), "the same token, kept");
    assert_eq!(
        db.token_expires(mio).unwrap(),
        mio_ends,
        "accounts not named stay"
    );
}

/// Renewing never shortens a login, and an account without one is skipped.
#[test]
fn renewing_never_shortens_a_login() {
    let mut db = db();
    let kai = db.create_account("kai").unwrap();
    let nobody = db.create_account("ren").unwrap();
    db.transaction(|db| db.issue_token(kai, 3600, &new_token()))
        .unwrap();
    let ends = db.token_expires(kai).unwrap();
    assert_eq!(db.renew_tokens(&[kai], 60).unwrap(), 1);
    assert_eq!(db.token_expires(kai).unwrap(), ends);
    assert_eq!(db.renew_tokens(&[nobody, 99], 3600).unwrap(), 0);
    assert_eq!(db.token_expires(nobody).unwrap(), None);
    assert_eq!(db.renew_tokens(&[], 3600).unwrap(), 0);
}

/// A login that ended stays ended: renewing brings back neither an expired token nor one a
/// logout, a new password or a newer start ended.
#[test]
fn renewing_brings_back_no_ended_login() {
    let mut db = db();
    let kai = db.create_account("kai").unwrap();

    let expired = new_token();
    db.transaction(|db| db.issue_token(kai, 0, &expired))
        .unwrap();
    assert_eq!(db.renew_tokens(&[kai], 3600).unwrap(), 0);
    assert!(!db.token_valid(kai, &expired).unwrap(), "expired");

    let (device, logged_out) = (new_token(), new_token());
    db.transaction(|db| {
        db.issue_device(kai, 3600, &device)?;
        db.issue_token(kai, 3600, &logged_out)
    })
    .unwrap();
    assert!(db.transaction(|db| db.revoke_device(&device)).unwrap());
    assert_eq!(db.renew_tokens(&[kai], 3600).unwrap(), 0);
    assert!(!db.token_valid(kai, &logged_out).unwrap(), "logged out");

    let before_password = new_token();
    db.transaction(|db| db.issue_token(kai, 3600, &before_password))
        .unwrap();
    set_password(&mut db, "kai", "a new long secret").unwrap();
    assert_eq!(db.renew_tokens(&[kai], 3600).unwrap(), 0);
    assert!(
        !db.token_valid(kai, &before_password).unwrap(),
        "new password"
    );

    let (older, newer) = (new_token(), new_token());
    db.transaction(|db| db.issue_token(kai, 3600, &older))
        .unwrap();
    db.transaction(|db| db.issue_token(kai, 3600, &newer))
        .unwrap();
    assert_eq!(db.renew_tokens(&[kai], 7200).unwrap(), 1);
    assert!(
        !db.token_valid(kai, &older).unwrap(),
        "replaced by a newer start"
    );
    assert!(db.token_valid(kai, &newer).unwrap());
}

/// Online players' logins are renewed every quarter of a login's life, each second at most
/// and each minute at least.
#[test]
fn logins_are_renewed_well_within_their_life() {
    assert_eq!(renew_logins_every_ms(43_200), 60_000, "12 h: each minute");
    assert_eq!(renew_logins_every_ms(240), 60_000);
    assert_eq!(renew_logins_every_ms(239), 59_750);
    assert_eq!(renew_logins_every_ms(8), 2000);
    assert_eq!(renew_logins_every_ms(4), 1000);
    assert_eq!(renew_logins_every_ms(2), 1000, "each second at most");
    assert_eq!(renew_logins_every_ms(0), 1000);
    assert_eq!(renew_logins_every_ms(-5), 1000);
    assert_eq!(renew_logins_every_ms(i64::MAX), 60_000);
}

#[test]
fn an_account_keeps_only_its_newest_devices() {
    let mut db = db();
    let uid = db.create_account("kai").unwrap();
    let other = db.create_account("ren").unwrap();
    let other_token = new_token();
    db.transaction(|db| db.issue_device(other, 3600, &other_token))
        .unwrap();
    let tokens: Vec<String> = (0..MAX_DEVICES + 2).map(|_| new_token()).collect();
    for t in &tokens {
        db.transaction(|db| db.issue_device(uid, 3600, t)).unwrap();
    }
    assert_eq!(db.device_count(uid).unwrap(), MAX_DEVICES);
    assert_eq!(db.use_device(&tokens[0], 3600).unwrap(), None, "oldest out");
    assert_eq!(db.use_device(&tokens[1], 3600).unwrap(), None);
    assert!(db.use_device(&tokens[2], 3600).unwrap().is_some());
    assert!(
        db.use_device(tokens.last().unwrap(), 3600)
            .unwrap()
            .is_some()
    );
    assert!(
        db.use_device(&other_token, 3600).unwrap().is_some(),
        "other accounts keep theirs"
    );
}

#[test]
fn the_owner_sets_a_password_and_logs_its_launchers_out() {
    let mut db = db();
    let uid = db.create_account("Kai").unwrap();
    let device = new_token();
    db.transaction(|db| db.issue_device(uid, 3600, &device))
        .unwrap();
    assert_eq!(
        set_password(&mut db, " kai ", "a long secret").unwrap(),
        "Kai"
    );
    let stored = db
        .credentials_by_name("Kai")
        .unwrap()
        .unwrap()
        .password_hash
        .unwrap();
    assert!(verify_password("a long secret", &stored));
    assert_eq!(db.use_device(&device, 3600).unwrap(), None, "logged out");

    assert!(matches!(
        set_password(&mut db, "nobody", "a long secret"),
        Err(SetPasswordError::NoSuchAccount(_))
    ));
    for bad in ["short", "kai", "KAI"] {
        assert!(
            matches!(
                set_password(&mut db, "kai", bad),
                Err(SetPasswordError::BadPassword)
            ),
            "{bad}"
        );
    }
    let unchanged = db
        .credentials_by_name("kai")
        .unwrap()
        .unwrap()
        .password_hash
        .unwrap();
    assert_eq!(unchanged, stored, "a refused password changes nothing");
}
