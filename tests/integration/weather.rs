//! The weather forecast through the generic request, and generic ids not built.

use bugfield::proto::{Status, pb};

use crate::common::{login, next_named, server};

#[tokio::test]
async fn the_forecast_answers_and_other_generic_ids_are_closed() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (id, status, n) in [(4, Status::Ok, 12), (99, Status::ModuleClose, 0)] {
        c.send(&pb::GenericSceneBReq {
            generic_msg_id: id,
            ..Default::default()
        })
        .await;
        let r = next_named(&mut c, "GenericSceneBRsp")
            .await
            .msg::<pb::GenericSceneBRsp>();
        assert_eq!(
            (r.status, r.params.len()),
            (status as i32, n),
            "generic id {id}"
        );
    }
}

/// Generic game requests with no handler stay MODULE_CLOSE (the id is in the refusal's log).
#[tokio::test]
async fn generic_game_ids_not_built_are_closed() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let closed = Status::ModuleClose as i32;
    c.send(&pb::GenericGameAReq {
        generic_msg_id: 6,
        ..Default::default()
    })
    .await;
    let a = next_named(&mut c, "GenericGameARsp").await;
    assert_eq!(
        a.msg::<pb::GenericGameARsp>().status,
        closed,
        "A: emotion moon scene"
    );
    c.send(&pb::GenericGameBReq {
        generic_msg_id: 6,
        ..Default::default()
    })
    .await;
    let b = next_named(&mut c, "GenericGameBRsp").await;
    assert_eq!(b.msg::<pb::GenericGameBRsp>().status, closed, "B");
}
