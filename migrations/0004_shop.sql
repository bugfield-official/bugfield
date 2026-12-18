-- A player's state per shop grid (protocol ShopGrid): the pool item on offer (pool_index, the
-- item's Index in the pool, picked at picked_at) and how many were bought since the refresh
-- period of bought_at began.
CREATE TABLE shop_grids (
    player_id INTEGER NOT NULL REFERENCES players(player_id),
    shop_id INTEGER NOT NULL, grid_id INTEGER NOT NULL,
    pool_id INTEGER NOT NULL, pool_index INTEGER NOT NULL,
    buy_times INTEGER NOT NULL DEFAULT 0,
    bought_at INTEGER NOT NULL DEFAULT 0,      -- unix seconds of the last purchase (0 = never)
    picked_at INTEGER NOT NULL DEFAULT 0,      -- unix seconds the offer was picked
    PRIMARY KEY (player_id, shop_id, grid_id));
