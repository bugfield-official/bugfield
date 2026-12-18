-- The starting look as items: the first badge (5000, bag tag Badge) and the first wallpaper
-- (8000, bag tag WallPaper), which every character / profile starts with.  Live's new alt held
-- badge 5000.  New players get both at the start (game::new_player); this gives them to the
-- players from before, so choosing them again passes the ownership checks.  data is the item's
-- ItemInfo{item_id, item_tag, base_item{item_id, num 1}}, as inventory::stack_info writes it.
INSERT INTO items (player_id, item_id, tag, instance_id, num, data)
SELECT p.player_id, 5000, 33, 0, 1, X'08882710212A050888271001' FROM players p
WHERE NOT EXISTS (SELECT 1 FROM items i WHERE i.player_id = p.player_id AND i.item_id = 5000);
INSERT INTO items (player_id, item_id, tag, instance_id, num, data)
SELECT p.player_id, 8000, 39, 0, 1, X'08C03E10272A0508C03E1001' FROM players p
WHERE NOT EXISTS (SELECT 1 FROM items i WHERE i.player_id = p.player_id AND i.item_id = 8000);
