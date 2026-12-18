//! Who may come into a plaza and how many came (game::visits), with the client's requests
//! (SwitchGardenStatus {} closes, {isOpen} opens, {password "1234"} locks with a password;
//! visitors to a closed plaza get SCENE_CHANNEL_PRIVATE).

use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow, System};

use crate::common::{Client, befriend, enter_field, login, next_named, reply_named, server_with};

const DAY: i64 = 86_400;

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn switch(c: &mut Client, is_open: bool, password: &str) -> pb::SwitchGardenStatusRsp {
    let req = pb::SwitchGardenStatusReq {
        is_open,
        password: password.into(),
    };
    ask(c, &req).await
}

async fn info(c: &mut Client) -> pb::GardenBaseInfo {
    let r: pb::GetGardenInfoRsp = ask(c, &pb::GetGardenInfoReq {}).await;
    r.garden_info.unwrap()
}

/// Into `owner`'s plaza with a password (the plaza scene and the owner's UID as channel): the
/// reply's status.
async fn visit(c: &mut Client, owner: &PlayerRow, password: &str) -> i32 {
    let req = pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: owner.label,
        password: password.into(),
        ..Default::default()
    };
    ask::<_, pb::ChangeSceneChannelRsp>(c, &req).await.status
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn locked(db: &Db, owner: u32, password: &str, expire: i64) {
    let info = pb::GardenBaseInfo {
        password: password.into(),
        password_expire_time: expire,
        ..Default::default()
    };
    db.put_record(owner, System::Gardens, 0, 0, &info.encode_to_vec())
        .unwrap();
}

#[tokio::test]
async fn the_owner_closes_opens_and_locks_their_plaza() {
    let (srv, players) = server_with(&["owner"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(info(&mut c).await.is_open, "open to begin with");

    let closed = switch(&mut c, false, "").await;
    assert_eq!(closed.status, Status::Ok as i32);
    assert!(
        (closed.password_expire_time - now() - 3 * DAY).abs() < 10,
        "three days"
    );
    let i = info(&mut c).await;
    assert_eq!(
        (i.is_open, i.password_expire_time),
        (false, closed.password_expire_time)
    );

    let opened = switch(&mut c, true, "").await;
    assert_eq!((opened.status, opened.is_open), (Status::Ok as i32, true));
    assert!(info(&mut c).await.is_open);

    let with = switch(&mut c, false, "1234").await;
    assert_eq!(
        (with.status, with.password.as_str()),
        (Status::Ok as i32, "1234")
    );
    assert_eq!(info(&mut c).await.password, "1234");
    assert_eq!(
        switch(&mut c, false, "12").await.status,
        Status::IllegalLen as i32
    );
    assert_eq!(
        switch(&mut c, false, "12a4").await.status,
        Status::IllegalChar as i32
    );

    enter_field(&mut c).await;
    assert_eq!(
        switch(&mut c, true, "").await.status,
        Status::BadReq as i32,
        "from a field"
    );
}

#[tokio::test]
async fn a_closed_plaza_keeps_out_everyone_friends_too() {
    let (srv, players) = server_with(&["owner", "stranger", "friend"], |db, rows| {
        locked(db, rows[0].player_id, "", now() + DAY);
        befriend(db, rows[0].player_id, rows[2].player_id, 0);
    })
    .await;
    let owner = &players[0].0;
    for (row, password) in &players[1..] {
        let (mut c, _) = login(srv.gate, row, password).await;
        assert_eq!(
            visit(&mut c, owner, "").await,
            Status::SceneChannelPrivate as i32,
            "{} kept out",
            row.name
        );
    }
}

#[tokio::test]
async fn friends_skip_a_plaza_password() {
    let (srv, players) = server_with(&["owner", "friend"], |db, rows| {
        locked(db, rows[0].player_id, "1234", now() + DAY);
        befriend(db, rows[0].player_id, rows[1].player_id, 0);
    })
    .await;
    let (mut friend, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        visit(&mut friend, &players[0].0, "").await,
        Status::Ok as i32,
        "no password asked"
    );
}

/// The owner is offline: their lock comes from the database.
#[tokio::test]
async fn a_password_plaza_asks_for_it_and_locks_out_guessers() {
    let (srv, players) = server_with(&["owner", "guesser", "late"], |db, rows| {
        locked(db, rows[0].player_id, "1234", now() + DAY);
        locked(db, rows[2].player_id, "9999", now() - 1);
    })
    .await;
    let owner = &players[0].0;
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        visit(&mut c, owner, "").await,
        Status::SceneChannelNeedPassword as i32
    );
    for _ in 0..5 {
        assert_eq!(
            visit(&mut c, owner, "0000").await,
            Status::SceneChannelWrongPassword as i32
        );
    }
    assert_eq!(
        visit(&mut c, owner, "1234").await,
        Status::PlayerPasswordLocked as i32,
        "five wrong: locked out, the right one too"
    );
    // A lock that ran out: open again.
    assert_eq!(visit(&mut c, &players[2].0, "").await, Status::Ok as i32);

    let (mut late, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    assert_eq!(
        visit(&mut late, owner, "1234").await,
        Status::Ok as i32,
        "the right password"
    );
}

#[tokio::test]
async fn every_visit_counts_on_the_owner() {
    let (srv, players) = server_with(&["owner", "visitor"], |_, _| {}).await;
    let owner = &players[0].0;
    let (mut o, _) = login(srv.gate, owner, &players[0].1).await;
    let (mut v, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for n in 1..=2 {
        v.send(&pb::ChangeSceneChannelReq {
            scene_id: 9999,
            channel_label: owner.label,
            ..Default::default()
        })
        .await;
        let data = next_named(&mut v, "SceneDataNotice")
            .await
            .msg::<pb::SceneDataNotice>()
            .data
            .unwrap();
        assert_eq!(data.scene_garden_data.unwrap().access_player_num, n);
    }
    assert_eq!(info(&mut o).await.access_num, 2);
}
