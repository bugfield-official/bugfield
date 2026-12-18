-- Recruitment pity, per pity group: the Beginners' and Regular banners share one counter and
-- every limited banner shares another.
--   ssr_left  pulls left until the guaranteed SSR Salvager (GachaInfo.guarantee); 70 at start
--   sr_since  pulls since the last SR Salvager (the 10th without one is an SR Salvager)
CREATE TABLE gacha_pity (
    player_id INTEGER NOT NULL REFERENCES players(player_id),
    grp INTEGER NOT NULL,
    ssr_left INTEGER NOT NULL,
    sr_since INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (player_id, grp));
-- gacha_records.kind is now the banner kind (NewUIGachaType): one history per kind, shared by
-- every limited banner.  Rows keyed by the banner are dropped.
DELETE FROM gacha_records;
