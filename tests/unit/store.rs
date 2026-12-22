use bugfield::auth::rules::new_token;
use bugfield::store::{
    Db, FIRST_ACCOUNT, FIRST_LABEL, FIRST_PLAYER_ID, FoundGap, GapMember, OpenGap, PlayerRow,
    SCHEMA_VERSION, SceneRow, StoreHandle, UnitOfWork,
};

use crate::common::{insert_named_player, insert_player};

#[test]
fn migrations_apply_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.db");
    assert_eq!(
        Db::open(&path).unwrap().schema_version().unwrap(),
        SCHEMA_VERSION
    );
    assert_eq!(
        Db::open(&path).unwrap().schema_version().unwrap(),
        SCHEMA_VERSION,
        "reopening changes nothing"
    );
}

#[test]
fn a_failed_transaction_leaves_nothing() {
    let mut db = Db::open_in_memory().unwrap();
    let r: bugfield::store::Result<()> = db.transaction(|db| {
        db.create_account("a")?;
        Err(bugfield::store::Error::InvalidQuery)
    });
    assert!(r.is_err());
    assert!(db.account_by_name("a").unwrap().is_none());
}

#[test]
fn tokens_match_account_expire_and_revoke() {
    let mut db = Db::open_in_memory().unwrap();
    let uid = db.create_account("tester").unwrap();
    assert_eq!(uid, FIRST_ACCOUNT);
    let (a, b) = (new_token(), new_token());
    db.transaction(|db| db.issue_token(uid, 3600, &a)).unwrap();
    assert!(db.token_valid(uid, &a).unwrap());
    assert!(
        !db.token_valid(uid + 1, &a).unwrap(),
        "another account's token"
    );
    assert!(!db.token_valid(uid, "").unwrap());
    db.transaction(|db| db.issue_token(uid, 3600, &b)).unwrap();
    assert!(
        !db.token_valid(uid, &a).unwrap(),
        "a newer login revokes the old token"
    );
    db.expire_tokens(uid).unwrap();
    assert!(!db.token_valid(uid, &b).unwrap(), "expired");
}

#[test]
fn player_round_trip_and_updates() {
    let db = Db::open_in_memory().unwrap();
    let p = insert_player(&db);
    assert_eq!(
        (p.player_id, p.label),
        (FIRST_PLAYER_ID as u32, FIRST_LABEL as u32)
    );
    assert_eq!(db.player(p.player_id).unwrap().unwrap(), p);
    db.set_team(p.player_id, [1, 2, 0]).unwrap();
    db.set_location(p.player_id, 1, 40).unwrap();
    let q = db.player_by_label(p.label).unwrap().unwrap();
    assert_eq!((q.team, q.scene_id, q.channel_id), ([1, 2, 0], 1, 40));
    assert_eq!(
        db.directory().unwrap(),
        vec![(p.player_id, p.label, p.name.clone())]
    );
}

/// Restored players keep the UIDs of the old game, all below the first new one: the numbers
/// between stay free for the others.
#[test]
fn new_players_numbers_never_start_among_the_old_games() {
    let db = Db::open_in_memory().unwrap();
    let first = (FIRST_PLAYER_ID as u32, FIRST_LABEL as u32);
    assert_eq!(db.new_player_ids().unwrap(), first);
    let restored = |account: &str, player_id: u32, label: u32| {
        let uid = db.create_account(account).unwrap();
        db.insert_player(&PlayerRow {
            player_id,
            account_uid: uid,
            label,
            name: account.into(),
            ..insert_like()
        })
        .unwrap();
    };
    restored("old", first.0, 1_616_000);
    assert_eq!(db.new_player_ids().unwrap(), (first.0 + 1, first.1));
    restored("low", 5, first.1 - 1);
    assert_eq!(db.new_player_ids().unwrap(), (first.0 + 1, first.1));
    let new = insert_named_player(&db, "new");
    assert_eq!((new.player_id, new.label), (first.0 + 1, first.1));
    restored("older", first.0 + 2, 1_700_000);
    assert_eq!(db.new_player_ids().unwrap(), (first.0 + 3, first.1 + 1));
}

#[tokio::test]
async fn a_store_whose_job_panics_is_seen_to_end() {
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let soon = std::time::Duration::from_millis(200);
    assert!(tokio::time::timeout(soon, store.ended()).await.is_err());
    assert!(store.call::<()>(|_| panic!("a job")).await.is_err());
    let late = std::time::Duration::from_secs(5);
    tokio::time::timeout(late, store.ended()).await.unwrap();
    assert!(store.call(|_| Ok(())).await.is_err(), "nothing runs after");
}

/// A player's row as a new one has it.
fn insert_like() -> PlayerRow {
    insert_player(&Db::open_in_memory().unwrap())
}

#[test]
fn player_data_loads_in_stored_order() {
    let db = Db::open_in_memory().unwrap();
    let p = insert_player(&db);
    db.put_character(p.player_id, 2, b"b").unwrap();
    db.put_character(p.player_id, 1, b"a").unwrap();
    db.put_character(p.player_id, 2, b"B").unwrap();
    db.add_item(p.player_id, 10, 2, b"w", 74, 1).unwrap();
    db.put_scene(
        p.player_id,
        &SceneRow {
            scene_id: 1,
            process: 0,
            pos: None,
            rot: None,
            data: vec![],
            source: "config".into(),
        },
    )
    .unwrap();
    db.set_scene_position(p.player_id, 1, (1, 2, 3), (0, 9, 0))
        .unwrap();
    db.put_dungeon(p.player_id, 120107, b"d").unwrap();
    let d = db.load_player_data(p.player_id).unwrap();
    assert_eq!(d.characters, vec![(2, b"B".to_vec()), (1, b"a".to_vec())]);
    assert_eq!((d.items[0].instance_id, d.items[0].tag), (74, 2));
    assert_eq!(
        (d.scenes[0].pos, d.scenes[0].rot),
        (Some((1, 2, 3)), Some((0, 9, 0)))
    );
    assert_eq!(d.dungeons, vec![(120107, b"d".to_vec())]);
    assert_eq!(
        db.scene_row(p.player_id, 1).unwrap().unwrap().pos,
        Some((1, 2, 3))
    );
}

/// Deleting item rows takes only the player's own: another player's row of the same id range
/// stays, and an id twice or one never there is no error.
#[test]
fn deleting_items_takes_only_the_players_own() {
    let db = Db::open_in_memory().unwrap();
    let (a, b) = (insert_named_player(&db, "a"), insert_named_player(&db, "b"));
    let a1 = db.add_item(a.player_id, 10, 2, b"w", 1, 1).unwrap();
    let a2 = db.add_item(a.player_id, 11, 2, b"x", 2, 1).unwrap();
    let b1 = db.add_item(b.player_id, 10, 2, b"y", 1, 1).unwrap();
    db.delete_items(a.player_id, &[a1, a1, b1, 999_999])
        .unwrap();
    let left = |pid| -> Vec<i64> {
        let d = db.load_player_data(pid).unwrap();
        d.items.iter().map(|i| i.id).collect()
    };
    assert_eq!(left(a.player_id), [a2]);
    assert_eq!(left(b.player_id), [b1], "not the other player's");
}

#[tokio::test]
async fn writes_land_before_later_reads() {
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let mut uow = UnitOfWork::default();
    uow.push(|db| db.create_account("a").map(|_| ()));
    store.commit(uow, |e| panic!("{e}"));
    assert!(
        store
            .call(|db| db.account_by_name("a"))
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_failing_unit_writes_nothing() {
    let store = StoreHandle::start(Db::open_in_memory().unwrap());
    let mut uow = UnitOfWork::default();
    uow.push(|db| db.create_account("a").map(|_| ()));
    uow.push(|db| db.create_account("a").map(|_| ())); // Duplicate name: fails
    let (tx, rx) = tokio::sync::oneshot::channel();
    store.commit(uow, move |e| {
        let _ = tx.send(e.to_string());
    });
    assert!(rx.await.unwrap().contains("UNIQUE"));
    assert!(
        store
            .call(|db| db.account_by_name("a"))
            .await
            .unwrap()
            .is_none()
    );
}

/// Notices: taken in order with the given time; pruning forgets only rows taken strictly
/// before the cut-off and never a waiting one.
#[test]
fn notices_are_taken_once_and_pruned_by_when_they_were_sent() {
    let db = Db::open_in_memory().unwrap();
    db.queue_notice("a", 900).unwrap();
    db.queue_notice("b", 950).unwrap();
    let taken: Vec<String> = (db.take_notices(1000).unwrap().into_iter())
        .map(|n| n.text)
        .collect();
    assert_eq!(taken, ["a", "b"], "oldest first");
    assert!(db.take_notices(1001).unwrap().is_empty(), "taken once");
    db.queue_notice("c", 1500).unwrap();
    db.take_notices(2000).unwrap();
    db.queue_notice("waiting", 0).unwrap();
    let texts = |db: &Db| -> Vec<String> {
        db.notice_history()
            .unwrap()
            .into_iter()
            .map(|r| r.text)
            .collect()
    };

    assert_eq!(
        db.prune_notices(1000).unwrap(),
        0,
        "taken at the cut-off: kept"
    );
    assert_eq!(db.prune_notices(1001).unwrap(), 2);
    assert_eq!(texts(&db), ["c", "waiting"]);
    assert_eq!(db.prune_notices(i64::MAX).unwrap(), 1);
    assert_eq!(texts(&db), ["waiting"], "a waiting notice is never pruned");
}

/// A conversation shows its newest PRIVATE_SHOWN (101) messages, oldest first.
#[test]
fn a_conversation_shows_its_newest_101_messages() {
    use bugfield::store::chat::PRIVATE_SHOWN;
    assert_eq!(PRIVATE_SHOWN, 101);
    let db = Db::open_in_memory().unwrap();
    let (a, b) = (insert_player(&db), insert_named_player(&db, "b"));
    for t in 0..=i64::from(PRIVATE_SHOWN) {
        let (from, to) = if t % 2 == 0 {
            (a.player_id, b.player_id)
        } else {
            (b.player_id, a.player_id)
        };
        db.add_private(from, to, t, &t.to_le_bytes()).unwrap();
    }
    let shown = db.private_between(a.player_id, b.player_id).unwrap();
    assert_eq!(shown.len(), PRIVATE_SHOWN as usize);
    let first = i64::from_le_bytes(shown[0].clone().try_into().unwrap());
    let last = i64::from_le_bytes(shown[shown.len() - 1].clone().try_into().unwrap());
    assert_eq!(
        (first, last),
        (1, i64::from(PRIVATE_SHOWN)),
        "the oldest went"
    );
    assert_eq!(
        db.private_between(b.player_id, a.player_id).unwrap(),
        shown,
        "either way round"
    );
}

/// Gaps: one found a player, the newest; an open one with its members, the owner first; both go
/// when asked, and a gap takes its members along.
#[test]
fn gaps_and_their_members_are_kept() {
    let db = Db::open_in_memory().unwrap();
    let [a, b, c] = ["a", "b", "c"].map(|n| insert_named_player(&db, n).player_id);
    let found = |gap| FoundGap {
        player_id: a,
        gap,
        until: 7,
    };
    db.put_found_gap(found(101)).unwrap();
    db.put_found_gap(found(102)).unwrap();
    assert_eq!(db.found_gaps().unwrap(), [found(102)]);
    db.remove_found_gap(a).unwrap();
    assert_eq!(db.found_gaps().unwrap(), []);

    let member = |player_id, joined| GapMember {
        player_id,
        joined,
        rewarded: false,
    };
    let mut gap = OpenGap {
        owner: b,
        opened: 5,
        gap: 103,
        finish: 100,
        members: vec![member(b, 5)],
    };
    db.put_open_gap(&gap).unwrap();
    gap.finish = 90;
    gap.members.push(member(c, 6));
    gap.members.push(member(a, 7));
    gap.members[1].rewarded = true;
    db.put_open_gap(&gap).unwrap();
    let mut other = gap.clone();
    other.opened = 6;
    db.put_open_gap(&other).unwrap();
    assert_eq!(db.open_gaps().unwrap(), [gap, other.clone()]);
    db.remove_open_gap(b, 5).unwrap();
    assert_eq!(db.open_gaps().unwrap(), [other]);
    db.remove_open_gap(b, 6).unwrap();
    db.remove_open_gap(b, 6).unwrap();
    assert_eq!(db.open_gaps().unwrap(), []);
}
