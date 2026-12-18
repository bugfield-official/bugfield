//! Sitting: the sitter's reply and the same message to everyone else in the channel; one seat a
//! player, one player a seat; newcomers are told who sits where; leaving frees the seat.

use bugfield::proto::{Status, pb};

use crate::common::{Client, auto_join, enter_field, login, next_named, reply_named, server};

const CHAIR: i64 = 12; // A field chair (seat 0)

async fn sit(c: &mut Client, chair_id: i64, seat_id: i32, is_sit: bool) -> pb::SceneSitChairRsp {
    c.send(&pb::SceneSitChairReq {
        chair_id,
        seat_id,
        is_sit,
    })
    .await;
    reply_named(c, "SceneSitChairRsp").await.msg()
}

#[tokio::test]
async fn one_player_a_seat_and_everyone_sees_it() {
    let (srv, players) = server(&["a", "b", "c"]).await;
    let ids: Vec<u32> = players.iter().map(|(p, _)| p.player_id).collect();
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut a).await;
    enter_field(&mut b).await;

    let sat = sit(&mut a, CHAIR, 0, true).await;
    assert_eq!((sat.status, sat.player_id), (Status::Ok as i32, ids[0]));
    let seen = next_named(&mut b, "SceneSitChairRsp")
        .await
        .msg::<pb::SceneSitChairRsp>();
    assert_eq!(
        (seen.player_id, seen.chair_id, seen.is_sit),
        (ids[0], CHAIR, true)
    );

    assert_eq!(
        sit(&mut b, CHAIR, 0, true).await.status,
        Status::ChairSeatTaken as i32
    );
    assert_eq!(
        sit(&mut a, CHAIR, 0, true).await.status,
        Status::ChairLoop as i32
    );
    assert_eq!(
        sit(&mut a, CHAIR, 1, true).await.status,
        Status::PlayerSitOtherChair as i32
    );

    // A newcomer is told who sits where.
    let (mut c, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    auto_join(&mut c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let chairs = next_named(&mut c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap()
        .chair_info_list;
    assert_eq!(
        chairs
            .iter()
            .map(|ch| (ch.chair_id, ch.player_id))
            .collect::<Vec<_>>(),
        [(CHAIR, ids[0])]
    );

    // Standing up (sent twice, as the client does) frees the seat.
    assert_eq!(sit(&mut a, CHAIR, 0, false).await.status, Status::Ok as i32);
    assert_eq!(sit(&mut a, CHAIR, 0, false).await.status, Status::Ok as i32);
    assert_eq!(sit(&mut b, CHAIR, 0, true).await.status, Status::Ok as i32);

    // Leaving the channel frees it too.
    drop(b);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(sit(&mut c, CHAIR, 0, true).await.status, Status::Ok as i32);
}
