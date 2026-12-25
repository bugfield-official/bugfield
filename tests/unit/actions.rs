//! What unlocks emote actions and chat stickers, as the game's tables have it
//! (gamedata::actions).

use std::collections::HashSet;

use crate::common::game_data;

#[test]
fn a_sticker_belongs_to_its_item() {
    let data = game_data();
    let stickers = &data.actions.stickers;
    assert_eq!(stickers.len(), 232);
    // Most carry their item's number; one has its own.
    for (item, sticker) in [(641_051, 641_051), (611_041, 611_041), (700_117, 117)] {
        assert_eq!(stickers.get(&item), Some(&sticker), "{item}");
    }
    let unlocked: HashSet<u32> = stickers.values().copied().collect();
    assert_eq!(unlocked.len(), stickers.len(), "an item for each");
    // The rest are anyone's.
    let free = &data.actions.free_stickers;
    assert_eq!(free.len(), 63);
    assert!(free.contains(&101) && free.is_disjoint(&unlocked));
    // No item unlocks a sticker and an action alike.
    assert!(
        stickers
            .keys()
            .all(|i| !data.actions.by_item.contains_key(i))
    );
}
