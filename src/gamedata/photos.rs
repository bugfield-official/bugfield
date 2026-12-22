//! The Photo Wall's rules (GlobalConfig PhotoWall_*).

use super::items::Items;

#[derive(Debug, Default)]
pub struct PhotoRules {
    /// The most characters of a title and of a tag.
    pub title_max: usize,
    pub tag_max: usize,
    /// The most photos a player has up, and uploads a day.
    pub held: u32,
    pub daily: u32,
    /// The most favourites.
    pub favorites: u32,
    /// The most photos a list shows.
    pub listed: u32,
    /// What changing a photo's title or tags costs, and copying a dye from one (item, amount).
    pub rename_price: Option<(u32, i64)>,
    pub copy_price: Option<(u32, i64)>,
}

impl PhotoRules {
    pub fn load(items: &Items) -> Self {
        let number = |key, usual: u32| {
            let n = items.global_number(key);
            n.and_then(|n| n.try_into().ok()).unwrap_or(usual)
        };
        let price = |key| {
            let v = items.global_numbers(key)?;
            Some((u32::try_from(*v.first()?).ok()?, *v.get(1)?))
        };
        Self {
            title_max: number("PhotoWall_Title_Length", 60) as usize,
            tag_max: number("PhotoWall_Label_Length", 24) as usize,
            held: number("PhotoWall_Share_Num", 10),
            daily: number("PhotoWall_Daily_Limit", 20),
            favorites: number("PhotoWall_Collect_MaxNum", 300),
            listed: number("PhotoWall_Rank_MaxNum", 100),
            rename_price: price("PhotoWall_ChangeTitle_Currency"),
            copy_price: price("PhotoWall_CopyDye_Currency"),
        }
    }
}
