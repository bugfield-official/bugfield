-- players.last_login: when the player was last online (left the game), unix ms
-- (PlayerBriefInfo.lastLoginTime).  It held the last login in seconds, which the client read as
-- 1970: take the last logout (counter last_logout, unix s) where there is one, else that login.
UPDATE players SET last_login = COALESCE(
    (SELECT value * 1000 FROM counters c WHERE c.player_id = players.player_id AND c.name = 'last_logout'),
    last_login * 1000
) WHERE last_login IS NOT NULL OR EXISTS (
    SELECT 1 FROM counters c WHERE c.player_id = players.player_id AND c.name = 'last_logout'
);
