use bugfield::game::shop::price;

use crate::common::game_data;

#[test]
fn a_purchase_reads_from_the_table() {
    let shops = &game_data().shops;
    // ShopBuyRsp shop 600, grid 219, pool 678, poolIndex 1: item 191 for 4 of currency 112.
    let grid = shops.shops[&600]
        .grids
        .iter()
        .find(|g| g.id == 219)
        .unwrap();
    assert_eq!((grid.pool_id, grid.max, grid.refresh), (678, Some(50), 4));
    let item = &shops.pools[&678][0];
    assert_eq!(
        (item.index, item.item_id, item.currency, item.price),
        (1, 191, Some(112), 4)
    );
    assert_eq!(price(item, None, 0, 3), 12);
    // Real money: the starstone top-up grids have a store product and no currency.
    let topup = &shops.shops[&100].grids[0];
    assert!(topup.real_money);
}

#[test]
fn rising_prices_go_by_purchase_number() {
    let shops = &game_data().shops;
    let steps = &shops.increasing[&19001];
    assert_eq!(steps.as_slice(), [4, 6], "from the second purchase on");
    let item = shops
        .pools
        .values()
        .flatten()
        .find(|i| i.increasing == Some(19001))
        .expect("an item with rising prices 19001");
    assert_eq!(item.price, 2, "the first");
    for (bought, n, cost) in [
        (0, 1, 2),
        (0, 2, 2 + 4),
        (0, 4, 2 + 4 + 6 + 6),
        (1, 1, 4),
        (1, 2, 4 + 6),
        (2, 1, 6),
        (1000, 1, 6), // Past the end: the last price
        (1000, 3, 18),
        (u32::MAX, 1, 6),
    ] {
        assert_eq!(
            price(item, Some(steps), bought, n),
            cost,
            "{n} after {bought}"
        );
    }
    assert_eq!(
        price(item, Some(&[]), 5, 2),
        4,
        "no steps: always the first price"
    );
}
