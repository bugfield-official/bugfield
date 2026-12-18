//! Named rows. Blobs that hold a protocol message are decoded by the game layer.

pub type Vec3 = (i32, i32, i32);

#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub uid: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerRow {
    pub player_id: u32,
    pub account_uid: i64,
    pub label: u32,
    pub name: String,
    pub level: u32,
    pub exp: u32,
    pub head: u32,
    pub sign: String,
    pub created: i64,
    pub last_login: Option<i64>,
    pub team: [u32; 3],
    pub scene_id: u32,
    pub channel_id: u32,
    pub temp_pack_max: Option<u32>,
    /// PlayerMainDataRsp fields no rule uses yet.
    pub profile: Vec<u8>,
    /// When the keychain (supply box) is ready again, unix seconds.
    pub supply_box_next: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemRow {
    pub id: i64,
    pub item_id: u32,
    pub tag: i32,
    pub instance_id: u32,
    /// Stack size (baseItem.num is taken from here).
    pub num: i64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneRow {
    pub scene_id: u32,
    pub process: u32,
    pub pos: Option<Vec3>,
    pub rot: Option<Vec3>,
    pub data: Vec<u8>,
    /// 'capture' or 'config'.
    pub source: String,
}

/// Everything a player's session works on, loaded once at login.
#[derive(Debug, Clone, Default)]
pub struct PlayerData {
    pub characters: Vec<(u32, Vec<u8>)>,
    pub items: Vec<ItemRow>,
    pub scenes: Vec<SceneRow>,
    pub dungeons: Vec<(u32, Vec<u8>)>,
    pub shop_grids: Vec<ShopGridRow>,
    pub encounters: Vec<EncounterRow>,
    pub records: Vec<(super::System, Vec<super::RecordRow>)>,
    pub archive: Vec<(String, String)>,
    pub gacha_pity: Vec<super::PityRow>,
    /// Per sender of unread private messages, the newest (ChatMsgData).
    pub private_unread: Vec<Vec<u8>>,
    pub counters: Vec<(String, i64)>,
    /// Visits and likes in their plaza while they were offline (game::likes::report).
    pub plaza_inbox: Option<(i64, i64)>,
}

/// A player's state for one shop grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShopGridRow {
    pub shop_id: u32,
    pub grid_id: u32,
    pub pool_id: u32,
    /// The Index of the pool item on offer.
    pub pool_index: u32,
    pub buy_times: u32,
    /// Unix seconds of the last purchase (0 = never).
    pub bought_at: i64,
    /// When the offer (pool_index) was picked, in unix seconds.
    pub picked_at: i64,
}

/// A player's field encounter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncounterRow {
    pub encounter_id: u32,
    /// BattleState
    pub state: i32,
    /// Unix seconds of the last clear (0 = never).
    pub finished_at: i64,
}
