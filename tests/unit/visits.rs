//! Plaza password tries (game::visits): lockouts, and forgetting visitors who stopped trying.

use bugfield::game::visits::{PasswordTries, TRIES_KEPT_S, Tries, prune_tries};

const MAX: u32 = 5;

fn lockout(n: usize) -> i64 {
    [60, 300][n.min(1)]
}

#[test]
fn the_fifth_wrong_password_in_a_row_locks_out_longer_each_time() {
    let mut t = Tries::default();
    for s in 0..4 {
        t.wrong_one(100 + s, MAX, lockout);
        assert!(t.until() <= 100 + s, "try {s}: not locked out");
    }
    t.wrong_one(104, MAX, lockout);
    assert_eq!(t.until(), 164, "the first lockout");
    for s in 0..5 {
        t.wrong_one(200 + s, MAX, lockout);
    }
    assert_eq!(t.until(), 504, "the second waits longer");
}

#[test]
fn tries_are_forgotten_a_while_after_the_last_and_its_lockout() {
    let mut tries = PasswordTries::new();
    let mut once = Tries::default();
    once.wrong_one(1000, MAX, lockout);
    let mut locked = Tries::default();
    for s in 0..5 {
        locked.wrong_one(1000 + s, MAX, lockout); // Locked out until 1064
    }
    tries.insert((1, 9), once);
    tries.insert((2, 9), locked);

    prune_tries(&mut tries, 1000 + TRIES_KEPT_S - 1);
    assert_eq!(tries.len(), 2, "both within the time kept");
    prune_tries(&mut tries, 1000 + TRIES_KEPT_S);
    assert_eq!(
        tries.keys().collect::<Vec<_>>(),
        [&(2, 9)],
        "the lockout keeps it"
    );
    prune_tries(&mut tries, 1064 + TRIES_KEPT_S);
    assert!(tries.is_empty());
}
