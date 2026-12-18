use bugfield::proto::{Status, pb};

use crate::common::{login, server};

#[tokio::test]
async fn a_request_without_a_handler_is_told_the_module_is_closed() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // Any request that no system answers yet.
    // TODO: Change this request once sign-in events are built.
    c.send(&pb::ActivityKoiUseItemReq::default()).await;
    let f = c.recv_one().await;
    assert_eq!(f.head.packet_id, Some(c.pkt));
    assert_eq!(
        f.msg::<pb::ActivityKoiUseItemRsp>().status,
        Status::ModuleClose as i32
    );
}
