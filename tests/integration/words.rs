//! The word filter over a real connection (game::words): what is said is masked for everyone,
//! names are refused, and a change of the list counts without a restart. The words are made up.

use std::path::Path;
use std::time::Duration;

use bugfield::config::Settings;
use bugfield::game::mail::OUTBOX_EVERY_S;
use bugfield::proto::pb::ChatChannelType as Kind;
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow};

use crate::common::{
    CHAR, Client, TestServer, auto_join, enter_field, game_data, give, give_pet, login, login_main,
    next_named, reply_named, server_on_settings, settings,
};

const PUP: u32 = 200_001_205;
const BALLOONS: (u32, u32) = (1001, 100_101);

/// The players, on a server whose list is `<var>/words.txt`.
async fn server_with_list(
    var: &Path,
    names: &[&str],
    prepare: impl FnOnce(&Db, &[PlayerRow]),
) -> (TestServer, Vec<(PlayerRow, String)>) {
    let settings = Settings {
        var: var.into(),
        ..settings()
    };
    server_on_settings(Db::open_in_memory().unwrap(), names, settings, prepare).await
}

fn write(var: &Path, list: &str) {
    std::fs::write(var.join("words.txt"), list).unwrap();
}

/// Until the server has looked at the list again; longer than the pace of chat too.
async fn looked_again() {
    tokio::time::sleep(Duration::from_millis(OUTBOX_EVERY_S * 1000 + 700)).await;
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

/// Says it; what the sender reads.
async fn say(c: &mut Client, kind: Kind, to: u32, text: &str) -> String {
    let req = pb::SendChatMsgReq {
        r#type: kind as i32,
        player_id: to,
        text: text.into(),
        expression: 0,
    };
    let rsp: pb::SendChatMsgRsp = ask(c, &req).await;
    assert_eq!(rsp.status, Status::Ok as i32, "{text}");
    rsp.text
}

async fn heard(c: &mut Client) -> String {
    let notice: pb::ChatMsgNotice = next_named(c, "ChatMsgNotice").await.msg();
    notice.msg.unwrap().text
}

#[tokio::test]
async fn a_listed_word_is_masked_for_everyone_in_every_channel() {
    let var = tempfile::tempdir().unwrap();
    write(var.path(), "blorp\n");
    let (srv, players) = server_with_list(var.path(), &["a", "b", "late"], |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut a).await;
    enter_field(&mut b).await;
    looked_again().await;
    let to = players[1].0.player_id;
    for (kind, to) in [
        (Kind::ChatChannelDefault, 0),
        (Kind::ChatChannelChatRoom, 0),
        (Kind::ChatChannelPrivate, to),
    ] {
        let said = say(&mut a, kind, to, "a Blorp, no blorps").await;
        assert_eq!(said, "a **, no blorps", "{kind:?}, to its sender");
        assert_eq!(heard(&mut b).await, "a **, no blorps", "{kind:?}");
    }

    // The records keep what was read: the channel's for who comes later, the conversation's.
    let (mut late, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    auto_join(&mut late, true).await;
    let to_field = pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    };
    late.send(&to_field).await;
    let kept = loop {
        let n: pb::ChatMsgRecordInitNotice =
            next_named(&mut late, "ChatMsgRecordInitNotice").await.msg();
        if n.r#type == Kind::ChatChannelDefault as i32 && !n.msg.is_empty() {
            break n.msg;
        }
    };
    assert_eq!(kept[0].text, "a **, no blorps");
    let with = pb::PrivateChatMsgRecordReq {
        target_player_id: players[0].0.player_id,
    };
    let talk: pb::PrivateChatMsgRecordRsp = ask(&mut b, &with).await;
    assert_eq!(talk.msg_record[0].text, "a **, no blorps");
}

#[tokio::test]
async fn names_and_statuses_with_a_listed_word_are_refused_and_change_nothing() {
    let var = tempfile::tempdir().unwrap();
    write(var.path(), "blorp\n");
    let (srv, players) = server_with_list(var.path(), &["a"], |_, _| {}).await;
    let (row, token) = &players[0];
    let (mut a, _) = login(srv.gate, row, token).await;
    looked_again().await;
    let named = |name: &str| pb::ChangeNickNameReq {
        nick_name: name.into(),
        ..Default::default()
    };
    let rsp: pb::ChangeNickNameRsp = ask(&mut a, &named("Mr Blorp")).await;
    assert_eq!(rsp.status, Status::BadWord as i32);
    let status = |sign: &str| pb::ChangeSignReq { sign: sign.into() };
    let rsp: pb::ChangeSignRsp = ask(&mut a, &status("blorp me")).await;
    assert_eq!(rsp.status, Status::BadWord as i32);
    let rsp: pb::ChangeSignRsp = ask(&mut a, &status("many blorps")).await;
    assert_eq!(
        (rsp.status, rsp.sign.as_str()),
        (Status::Ok as i32, "many blorps")
    );

    drop(a);
    let (_, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(
        (main.player_name.as_str(), main.sign.as_str()),
        ("a", "many blorps")
    );
}

#[tokio::test]
async fn a_pets_and_a_partys_name_with_a_listed_word_are_refused() {
    let var = tempfile::tempdir().unwrap();
    write(var.path(), "blorp\n");
    let hall = (game_data().items).unlock_item(pb::EUnlockFunctionType::TeamGamePlayer);
    let (srv, players) = server_with_list(var.path(), &["a"], |db, rows| {
        give(db, rows[0].player_id, hall.unwrap(), 1);
        give_pet(db, rows[0].player_id, PUP, 3, "Custard");
    })
    .await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    looked_again().await;
    let pet = |name: &str| pb::PetRenameReq {
        pet_instance_id: 3,
        name: name.into(),
    };
    let rsp: pb::PetRenameRsp = ask(&mut a, &pet("Blorp")).await;
    assert_eq!(rsp.status, Status::BadWord as i32);
    let rsp: pb::PetRenameRsp = ask(&mut a, &pet("Blorpy")).await;
    assert_eq!(rsp.status, Status::Ok as i32);
    let party = |name: &str| pb::MpTeamCreateReq {
        team_name: name.into(),
        mode_id: BALLOONS.0,
        sub_mode_id: BALLOONS.1,
        character_id: CHAR,
    };
    let rsp: pb::MpTeamCreateRsp = ask(&mut a, &party("team blorp")).await;
    assert_eq!(rsp.status, Status::BadWord as i32);
    let rsp: pb::MpTeamCreateRsp = ask(&mut a, &party("team")).await;
    assert_eq!(rsp.status, Status::Ok as i32);
}

#[tokio::test]
async fn a_change_of_the_list_counts_without_a_restart() {
    let var = tempfile::tempdir().unwrap();
    let (srv, players) = server_with_list(var.path(), &["a"], |_, _| {}).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut a).await;
    let field = Kind::ChatChannelDefault;
    assert_eq!(
        say(&mut a, field, 0, "blorp zork").await,
        "blorp zork",
        "no list"
    );
    for (list, read) in [("blorp", "** zork"), ("# none\nzork", "blorp **")] {
        write(var.path(), list);
        looked_again().await;
        assert_eq!(say(&mut a, field, 0, "blorp zork").await, read, "{list:?}");
    }
    std::fs::remove_file(var.path().join("words.txt")).unwrap();
    looked_again().await;
    assert_eq!(
        say(&mut a, field, 0, "blorp, zork").await,
        "blorp, zork",
        "the list is gone"
    );
}
