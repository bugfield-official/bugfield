//! The generic requests: four messages that carry many small requests by GenericMsgId.
//!
//! Every id the client knows is either one its code sends or listed as never sent, and the
//! server answers exactly the ones game::generic lists as answered (the dashboard shows the
//! rest as missing).

use std::collections::HashSet;

use bugfield::game::generic::{ANSWERED, CLIENT_SENDS, Kind, Message, NEVER_SENT, route};
use bugfield::proto::pb::GenericMsgId as Id;
use bugfield::proto::{Status, pb};

use crate::common::{Client, login, reply_named, server_with};

/// Every GenericMsgId the client knows, None aside.
fn client_ids() -> Vec<Id> {
    (1..)
        .map_while(|n| Id::try_from(n).ok())
        .collect::<Vec<_>>()
}

/// Sends a generic request carrying nothing; returns the reply's status.
async fn status(c: &mut Client, message: Message, generic_msg_id: u32) -> i32 {
    match message {
        Message::SceneA => {
            c.send(&pb::GenericSceneAReq {
                generic_msg_id,
                ..Default::default()
            })
            .await;
            reply_named(c, "GenericSceneARsp")
                .await
                .msg::<pb::GenericSceneARsp>()
                .status
        }
        Message::SceneB => {
            c.send(&pb::GenericSceneBReq {
                generic_msg_id,
                ..Default::default()
            })
            .await;
            reply_named(c, "GenericSceneBRsp")
                .await
                .msg::<pb::GenericSceneBRsp>()
                .status
        }
        Message::GameA => {
            c.send(&pb::GenericGameAReq {
                generic_msg_id,
                ..Default::default()
            })
            .await;
            reply_named(c, "GenericGameARsp")
                .await
                .msg::<pb::GenericGameARsp>()
                .status
        }
        Message::GameB => {
            c.send(&pb::GenericGameBReq {
                generic_msg_id,
                ..Default::default()
            })
            .await;
            reply_named(c, "GenericGameBRsp")
                .await
                .msg::<pb::GenericGameBRsp>()
                .status
        }
    }
}

#[test]
fn every_id_the_client_knows_is_sent_by_it_or_listed_as_never_sent() {
    let ids = client_ids();
    assert_eq!(ids.len(), 9, "the client's GenericMsgId, None aside");
    let sent: HashSet<Id> = CLIENT_SENDS.iter().map(|&(_, id)| id).collect();
    for id in ids {
        assert!(
            sent.contains(&id) ^ NEVER_SENT.contains(&id),
            "{id:?}: sent by the client or never sent, exactly one"
        );
    }
}

#[test]
fn the_lists_have_no_repeats_and_answer_only_what_the_client_sends() {
    for list in [CLIENT_SENDS, ANSWERED] {
        let unique: HashSet<Kind> = list.iter().copied().collect();
        assert_eq!(unique.len(), list.len(), "a request listed twice");
    }
    for k in ANSWERED {
        assert!(
            CLIENT_SENDS.contains(k),
            "{} answered, but the client never sends it",
            route(*k)
        );
    }
    assert_eq!(
        route((Message::GameA, Id::DungeonMulti)),
        "GenericGameAReq/DungeonMulti"
    );
}

/// Every message is sent with every id (and one past the last): MODULE_CLOSE comes back for
/// exactly what ANSWERED leaves out. What is answered may still refuse a request carrying
/// nothing, but never as not built.
#[tokio::test]
async fn the_server_answers_exactly_the_generic_requests_listed() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let past = client_ids().len() as u32 + 1;
    for message in Message::ALL {
        for n in 1..=past {
            let got = status(&mut c, message, n).await;
            let answered = Id::try_from(n as i32).is_ok_and(|id| ANSWERED.contains(&(message, id)));
            assert_eq!(
                got == Status::ModuleClose as i32,
                !answered,
                "{} {n}: status {got}",
                message.name()
            );
        }
    }
}
