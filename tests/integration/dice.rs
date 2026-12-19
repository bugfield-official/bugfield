//! Dice (game::dice) with the client's requests: a throw {diceId, position, pips} and the die
//! taken away {diceId, position}; what a throw costs, and who won among dice lying together.

use bugfield::proto::pb::throw_dice_result::DiceWonResult::{self, Draw, Loss, Win};
use bugfield::proto::{Status, pb};

use crate::common::{
    Client, TestServer, enter_field, give, login, next_named, reply_named, server_with, try_named,
};

/// The item a throw uses up.
const DICE: u32 = 2020;
const OK: i32 = Status::Ok as i32;
/// Where the first die lies; the others are so many centimetres beside it.
const X: i32 = 1459;

/// The players of a server in the same field channel, each with `dice` dice.
async fn in_field<const N: usize>(
    names: [&str; N],
    dice: i64,
) -> (TestServer, [Client; N], [u32; N]) {
    let (srv, players) = server_with(&names, |db, rows| {
        for p in rows {
            give(db, p.player_id, DICE, dice);
        }
    })
    .await;
    let mut clients = Vec::new();
    for (p, token) in &players {
        let (mut c, _) = login(srv.gate, p, token).await;
        enter_field(&mut c).await;
        clients.push(c);
    }
    let ids = std::array::from_fn(|i| players[i].0.player_id);
    let Ok(clients) = clients.try_into() else {
        unreachable!("one client a player")
    };
    (srv, clients, ids)
}

async fn ask(c: &mut Client, req: pb::ThrowDiceReq) -> i32 {
    c.send(&req).await;
    let rsp = reply_named(c, "ThrowDiceRsp").await;
    rsp.msg::<pb::ThrowDiceRsp>().status
}

fn die(dice_id: u32, beside: i32, pips: u32) -> pb::ThrowDiceReq {
    pb::ThrowDiceReq {
        dice_id,
        position: Some(pb::Vector3 {
            x: X + beside,
            y: 10_125,
            z: 707,
            ..Default::default()
        }),
        pips,
    }
}

/// The dice a player is told lie together: (player, pips, result).
async fn result(c: &mut Client) -> Vec<(u32, u32, DiceWonResult)> {
    let notice = next_named(c, "ThrowDiceResultNotice").await;
    let zones = notice.msg::<pb::ThrowDiceResultNotice>().zone_result_lst;
    assert_eq!(zones.len(), 1);
    (zones[0].result_lst.iter())
        .map(|d| (d.player_id, d.pips, d.won_result.try_into().unwrap()))
        .collect()
}

async fn no_result(c: &mut Client) -> bool {
    try_named(c, "ThrowDiceResultNotice", 200).await.is_none()
}

#[tokio::test]
async fn a_throw_uses_up_a_die_and_taking_it_away_none() {
    let (_srv, [mut a], _) = in_field(["a"], 2).await;
    assert_eq!(ask(&mut a, die(1, 0, 5)).await, OK);
    let pack = next_named(&mut a, "PackNotice").await;
    let left = pack.msg::<pb::PackNotice>().items[0].main_item.clone();
    let Some(pb::item_info::Item::BaseItem(left)) = left.unwrap().item else {
        panic!("not a counted item")
    };
    assert_eq!((left.item_id, left.num), (DICE, 1));

    assert_eq!(ask(&mut a, die(1, 0, 0)).await, OK, "taken away");
    assert_eq!(ask(&mut a, die(1, 0, 0)).await, OK, "once more");
    assert_eq!(ask(&mut a, pb::ThrowDiceReq::default()).await, OK, "empty");
    assert_eq!(ask(&mut a, die(2, 0, 6)).await, OK, "the second");
    assert_eq!(
        ask(&mut a, die(3, 0, 1)).await,
        Status::ItemNotEnough as i32
    );
}

#[tokio::test]
async fn refused_throws_cost_nothing() {
    let (_srv, [mut a, mut b], _) = in_field(["a", "b"], 1).await;
    assert_eq!(ask(&mut a, die(1, 0, 7)).await, Status::BadReq as i32);
    let nowhere = pb::ThrowDiceReq {
        position: None,
        ..die(1, 0, 3)
    };
    assert_eq!(ask(&mut a, nowhere).await, Status::BadReq as i32);
    // No die of theirs lies there.
    assert_eq!(ask(&mut b, die(2, 0, 3)).await, OK);
    assert!(no_result(&mut b).await);
    assert_eq!(ask(&mut a, die(1, 0, 3)).await, OK, "the only one");
}

#[tokio::test]
async fn the_most_pips_win_among_dice_lying_together() {
    let (srv, [mut a, mut b, mut c, mut watcher], [ia, ib, ic, _]) =
        in_field(["a", "b", "c", "watcher"], 9).await;
    assert_eq!(ask(&mut a, die(1, 0, 3)).await, OK);
    assert!(no_result(&mut a).await, "alone");

    assert_eq!(ask(&mut b, die(2, 100, 5)).await, OK);
    for player in [&mut a, &mut b] {
        assert_eq!(result(player).await, [(ia, 3, Loss), (ib, 5, Win)]);
    }
    assert_eq!(ask(&mut c, die(3, 200, 5)).await, OK);
    for player in [&mut a, &mut b, &mut c] {
        assert_eq!(
            result(player).await,
            [(ia, 3, Loss), (ib, 5, Draw), (ic, 5, Draw)]
        );
    }
    // Another throw replaces the player's die.
    assert_eq!(ask(&mut a, die(4, 0, 6)).await, OK);
    for player in [&mut a, &mut b, &mut c] {
        assert_eq!(
            result(player).await,
            [(ia, 6, Win), (ib, 5, Loss), (ic, 5, Loss)]
        );
    }
    assert!(no_result(&mut watcher).await, "no die of theirs");
    drop(srv);
}

#[tokio::test]
async fn a_result_names_each_die_and_player() {
    let (_srv, [mut a, mut b], [ia, ib]) = in_field(["first", "second"], 1).await;
    assert_eq!(ask(&mut a, die(11, 0, 4)).await, OK);
    assert_eq!(ask(&mut b, die(22, 0, 4)).await, OK);
    let notice = next_named(&mut a, "ThrowDiceResultNotice").await;
    let shown = notice.msg::<pb::ThrowDiceResultNotice>();
    assert_eq!(shown.status, OK);
    let of = |dice_id, name: &str, player_id| pb::ThrowDiceResult {
        dice_id,
        pips: 4,
        player_name: name.into(),
        won_result: Draw as i32,
        player_id,
    };
    assert_eq!(
        shown.zone_result_lst[0].result_lst,
        [of(11, "first", ia), of(22, "second", ib)]
    );
}

#[tokio::test]
async fn dice_count_within_ten_metres() {
    let (_srv, [mut a, mut b], [ia, ib]) = in_field(["a", "b"], 9).await;
    assert_eq!(ask(&mut a, die(1, 0, 2)).await, OK);
    assert_eq!(ask(&mut b, die(2, 1001, 4)).await, OK);
    assert!(no_result(&mut b).await, "a centimetre too far");
    assert_eq!(ask(&mut b, die(3, 1000, 4)).await, OK);
    assert_eq!(result(&mut b).await, [(ia, 2, Loss), (ib, 4, Win)]);
}

#[tokio::test]
async fn a_die_taken_away_or_left_behind_counts_no_more() {
    let (_srv, [mut a, mut b], [ia, ib]) = in_field(["a", "b"], 9).await;
    assert_eq!(ask(&mut a, die(1, 0, 2)).await, OK);
    // Word of an earlier die leaves the one lying there.
    assert_eq!(ask(&mut a, die(99, 0, 0)).await, OK);
    assert_eq!(ask(&mut b, die(2, 0, 4)).await, OK);
    assert_eq!(result(&mut b).await, [(ia, 2, Loss), (ib, 4, Win)]);

    assert_eq!(ask(&mut a, die(1, 0, 0)).await, OK);
    assert_eq!(ask(&mut b, die(3, 0, 4)).await, OK);
    assert!(no_result(&mut b).await, "taken away");

    assert_eq!(ask(&mut a, die(4, 0, 2)).await, OK);
    assert_eq!(result(&mut b).await.len(), 2);
    a.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        ..Default::default()
    })
    .await;
    next_named(&mut a, "SceneDataNotice").await;
    assert_eq!(ask(&mut b, die(5, 0, 4)).await, OK);
    assert!(no_result(&mut b).await, "gone with its player");
}
