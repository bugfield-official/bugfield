//! Game Coins: the starting coins, one back at every 3-hour mark below the cap, buying more.

use bugfield::log::unix_now;
use bugfield::proto::{Status, pb};

use super::*;
use crate::common::{give, held, settings};

const COIN: u32 = 117;
const STARSTONE: u32 = 102;
const RHOMBITE: u32 = 108;
const EVERY_S: i64 = 3 * 3600;

/// 3-hour marks of server time between two times.
fn marks(from: i64, to: i64) -> i64 {
    let tz = i64::from(settings().time_zone);
    (to + tz).div_euclid(EVERY_S) - (from + tz).div_euclid(EVERY_S)
}

#[test]
fn the_tables_give_six_coins_a_three_hour_clock_and_a_price() {
    let c = crate::common::game_data().game_hall.coins.clone().unwrap();
    assert_eq!((c.item, c.start, c.max, c.every_s), (COIN, 6, 6, EVERY_S));
    assert_eq!(c.price, Some((STARSTONE, 5)));
}

/// A player never looked at gets the starting six, once.
#[tokio::test]
async fn new_players_start_with_six_coins() {
    let mut h = hall(&["new"], false).await;
    h.offline(0).await;
    let frames = h.relogin(0).await;
    assert_eq!(held(&frames, COIN), 6);
    h.offline(0).await;
    assert_eq!(held(&h.relogin(0).await, COIN), 6, "not again");
}

/// Below the cap, one coin back at every 3-hour mark since they were last looked at, up to the
/// cap; none within the same mark; at the cap, none.
#[tokio::test]
async fn coins_come_back_on_the_three_hour_clock() {
    let now = unix_now();
    let cases = [
        (2, now - 7 * 3600),
        (1, now - 4 * 86_400),
        (3, now),
        (6, now - 86_400),
    ];
    let names: Vec<String> = (0..cases.len()).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let mut h = hall_with(&names, false, |db, p| {
        for (row, (coins, at)) in p.iter().zip(cases) {
            give(db, row.player_id, COIN, coins);
            db.put_counter(row.player_id, "game_coin_at", at).unwrap();
        }
    })
    .await;
    for (i, (coins, at)) in cases.into_iter().enumerate() {
        h.offline(i).await;
        let frames = h.relogin(i).await;
        let want = (coins + marks(at, unix_now())).min(6).max(coins);
        assert_eq!(
            held(&frames, COIN),
            want,
            "{coins} coins, looked at {}s ago",
            now - at
        );
    }
}

/// Buying: 5 Starstones a coin (Rhombites make up missing Starstones), up to the cap; none, past
/// the cap or without the price refused.
#[tokio::test]
async fn buying_coins() {
    let mut h = hall_with(&["buyer"], false, |db, p| {
        let pid = p[0].player_id;
        give(db, pid, COIN, 2);
        db.put_counter(pid, "game_coin_at", unix_now()).unwrap();
        give(db, pid, STARSTONE, 12);
        give(db, pid, RHOMBITE, 3);
    })
    .await;
    let buy = |buy_count| pb::BuyGameCoinReq { buy_count };
    let got = h.act(0, &buy(2)).await;
    let r: pb::BuyGameCoinRsp = reply(&got);
    assert_eq!(r.status, Status::Ok as i32);
    let gained: Vec<u32> = (r.item_details.iter())
        .filter_map(|d| d.main_item.as_ref().map(|m| m.item_id))
        .collect();
    assert_eq!(gained, [COIN]);
    assert_eq!((bag(&got, COIN), bag(&got, STARSTONE)), (Some(4), Some(2)));
    let got = h.act(0, &buy(1)).await;
    assert_eq!(reply::<pb::BuyGameCoinRsp>(&got).status, Status::Ok as i32);
    assert_eq!(
        (bag(&got, COIN), bag(&got, STARSTONE), bag(&got, RHOMBITE)),
        (Some(5), Some(0), Some(0)),
        "2 Starstones and 3 Rhombites"
    );
    assert_eq!(
        h.status::<_, pb::BuyGameCoinRsp>(0, &buy(2)).await,
        Status::BadReq as i32,
        "past the cap"
    );
    assert_eq!(
        h.status::<_, pb::BuyGameCoinRsp>(0, &buy(0)).await,
        Status::BadReq as i32
    );
    assert_eq!(
        h.status::<_, pb::BuyGameCoinRsp>(0, &buy(1)).await,
        Status::ItemNotEnough as i32,
        "no Starstones or Rhombites left"
    );
}
