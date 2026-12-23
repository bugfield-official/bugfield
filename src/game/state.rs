//! A player's state in memory while they are online, loaded once at login.
//!
//! Every change goes through a method here, which updates memory and records the matching
//! database write in the request's `UnitOfWork`; memory and the database cannot drift apart.

use std::collections::{BTreeMap, HashMap};

use prost::Message;

use crate::proto::pb::{self, EBagItemTag, item_info::Item as Kind};
use crate::store::{
    EncounterRow, ItemRow, PityRow, PlayerData, PlayerRow, SceneRow, ShopGridRow, System,
    UnitOfWork, Vec3,
};

/// One system's records: (kind, id) -> the protocol message's bytes.
pub type Records = BTreeMap<(i64, i64), Vec<u8>>;

#[derive(Debug, Clone)]
pub struct Item {
    pub row_id: i64,
    pub item_id: u32,
    pub tag: i32,
    pub instance_id: u32,
    pub num: i64,
    /// The item as the client sees it (baseItem.num is the stack size).
    pub info: pb::ItemInfo,
}

impl Item {
    pub fn kind(&self) -> Option<&Kind> {
        self.info.item.as_ref()
    }
}

#[derive(Debug)]
pub struct PlayerState {
    pub row: PlayerRow,
    /// PlayerMainDataRsp fields no rule uses yet (profile column).
    pub profile: pb::PlayerMainDataRsp,
    pub characters: Vec<pb::Character>,
    pub items: Vec<Item>,
    by_instance: HashMap<(i32, u32), usize>,
    by_item: HashMap<u32, Vec<usize>>,
    by_row: HashMap<i64, usize>,
    pub scenes: BTreeMap<u32, SceneRow>,
    pub dungeons: HashMap<u32, pb::DungeonData>,
    /// (shop id, grid id) -> the player's state for that grid.
    pub shop_grids: HashMap<(u32, u32), ShopGridRow>,
    /// Encounter id -> the player's state for that field encounter.
    pub encounters: HashMap<u32, EncounterRow>,
    /// The per-system records (see store::System).
    records: HashMap<System, Records>,
    /// The client's saved settings and flags.
    pub archive: HashMap<String, String>,
    /// Recruitment pity group -> its counters.
    pub gacha_pity: HashMap<i32, PityRow>,
    /// Learnable actions this player just used: action id -> until when (unix seconds) the
    /// players watching may learn it. Memory only: an offer lasts seconds.
    pub study_offers: HashMap<u32, i64>,
    /// The Crumble Block they stood on last (game::watch_step), as long as they are online.
    pub crumble_block: super::watch_step::Stood,
    /// The instrument held and the tune played (game::music). Memory only.
    pub instrument: Option<super::music::Instrument>,
    /// Per player who wrote while this one was away, their newest message (for the login notice).
    pub unread_private: Vec<pb::ChatMsgData>,
    /// Visits and likes in their plaza while they were away, until the login reports them.
    pub plaza_inbox: Option<(i64, i64)>,
    /// Small numbers rules keep by name (store counters).
    counters: HashMap<String, i64>,
}

impl PlayerState {
    pub fn load(row: PlayerRow, data: PlayerData) -> Result<Self, prost::DecodeError> {
        let profile = pb::PlayerMainDataRsp::decode(row.profile.as_slice())?;
        let characters = data
            .characters
            .iter()
            .map(|(_, b)| pb::Character::decode(b.as_slice()))
            .collect::<Result<_, _>>()?;
        let mut items = Vec::with_capacity(data.items.len());
        for r in data.items {
            let mut info = pb::ItemInfo::decode(r.data.as_slice())?;
            if let Some(Kind::BaseItem(b)) = info.item.as_mut() {
                b.num = r.num;
            }
            items.push(Item {
                row_id: r.id,
                item_id: r.item_id,
                tag: r.tag,
                instance_id: r.instance_id,
                num: r.num,
                info,
            });
        }
        let dungeons = data
            .dungeons
            .iter()
            .map(|(id, b)| Ok((*id, pb::DungeonData::decode(b.as_slice())?)))
            .collect::<Result<_, prost::DecodeError>>()?;
        let mut s = Self {
            row,
            profile,
            characters,
            items,
            by_instance: HashMap::new(),
            by_item: HashMap::new(),
            by_row: HashMap::new(),
            scenes: data.scenes.into_iter().map(|s| (s.scene_id, s)).collect(),
            dungeons,
            shop_grids: data
                .shop_grids
                .into_iter()
                .map(|g| ((g.shop_id, g.grid_id), g))
                .collect(),
            encounters: data
                .encounters
                .into_iter()
                .map(|e| (e.encounter_id, e))
                .collect(),
            records: data
                .records
                .into_iter()
                .map(|(s, rows)| (s, rows.into_iter().map(|(k, i, d)| ((k, i), d)).collect()))
                .collect(),
            archive: data.archive.into_iter().collect(),
            gacha_pity: data.gacha_pity.into_iter().map(|p| (p.grp, p)).collect(),
            study_offers: HashMap::new(),
            crumble_block: Default::default(),
            instrument: None,
            counters: data.counters.iter().cloned().collect(),
            plaza_inbox: data.plaza_inbox,
            unread_private: data
                .private_unread
                .iter()
                .filter_map(|b| pb::ChatMsgData::decode(b.as_slice()).ok())
                .collect(),
        };
        s.reindex();
        Ok(s)
    }

    fn reindex(&mut self) {
        self.by_instance.clear();
        self.by_item.clear();
        self.by_row.clear();
        for i in 0..self.items.len() {
            self.index(i);
        }
    }

    fn index(&mut self, i: usize) {
        let it = &self.items[i];
        if it.instance_id != 0 {
            self.by_instance.insert((it.tag, it.instance_id), i);
        }
        self.by_item.entry(it.item_id).or_default().push(i);
        self.by_row.insert(it.row_id, i);
    }

    // --- bag changes (game::inventory decides; these keep memory and the database equal) --

    pub fn item_by_row(&self, row_id: i64) -> Option<&Item> {
        self.by_row.get(&row_id).map(|&i| &self.items[i])
    }

    /// The stack of a stackable item (one row per item).
    pub fn stack(&self, item_id: u32) -> Option<&Item> {
        self.items_of(item_id).find(|it| it.instance_id == 0)
    }

    /// How many of an item the player has: a stack's size, or the number of instances.
    pub fn count(&self, item_id: u32) -> i64 {
        self.items_of(item_id)
            .map(|it| if it.instance_id == 0 { it.num } else { 1 })
            .sum()
    }

    /// Set a stack to `num`, creating it (row `new_row()`) if the player has none; returns its
    /// row id.
    pub fn set_stack(
        &mut self,
        item_id: u32,
        tag: i32,
        num: i64,
        new_row: impl FnOnce() -> i64,
        uow: &mut UnitOfWork,
    ) -> i64 {
        let at = self.stack(item_id).map(|it| it.row_id);
        let i = match at {
            Some(row) => self.by_row[&row],
            None => {
                self.items.push(Item {
                    row_id: new_row(),
                    item_id,
                    tag,
                    instance_id: 0,
                    num: 0,
                    info: pb::ItemInfo {
                        item_id,
                        item_tag: tag,
                        item: Some(Kind::BaseItem(pb::BaseItem { item_id, num: 0 })),
                        ..Default::default()
                    },
                });
                let i = self.items.len() - 1;
                self.index(i);
                i
            }
        };
        let it = &mut self.items[i];
        it.num = num;
        if let Some(Kind::BaseItem(b)) = it.info.item.as_mut() {
            b.num = num;
        }
        self.persist_item(i, uow);
        self.items[i].row_id
    }

    /// Replace an item's data (an outfit's dye schemes, ...); false for a row the player lacks.
    pub fn set_item_info(&mut self, row_id: i64, info: pb::ItemInfo, uow: &mut UnitOfWork) -> bool {
        let Some(&i) = self.by_row.get(&row_id) else {
            return false;
        };
        self.items[i].info = info;
        self.persist_item(i, uow);
        true
    }

    /// Add a new item row (an outfit, an instance).
    pub fn add_item(&mut self, it: Item, uow: &mut UnitOfWork) -> i64 {
        self.items.push(it);
        let i = self.items.len() - 1;
        self.index(i);
        self.persist_item(i, uow);
        self.items[i].row_id
    }

    /// Take item rows out of the bag (a dismantled piece); rows the player lacks are ignored.
    /// Returns the items taken.
    pub fn remove_items(&mut self, row_ids: &[i64], uow: &mut UnitOfWork) -> Vec<Item> {
        let gone: std::collections::HashSet<i64> = (row_ids.iter())
            .filter(|r| self.by_row.contains_key(r))
            .copied()
            .collect();
        if gone.is_empty() {
            return vec![];
        }
        let (taken, kept): (Vec<Item>, Vec<Item>) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|it| gone.contains(&it.row_id));
        self.items = kept;
        self.reindex();
        let (pid, rows) = (self.id(), gone.into_iter().collect::<Vec<_>>());
        uow.push(move |db| db.delete_items(pid, &rows));
        taken
    }

    fn persist_item(&self, i: usize, uow: &mut UnitOfWork) {
        let it = &self.items[i];
        let row = ItemRow {
            id: it.row_id,
            item_id: it.item_id,
            tag: it.tag,
            instance_id: it.instance_id,
            num: it.num,
            data: it.info.encode_to_vec(),
        };
        let pid = self.id();
        uow.push(move |db| db.put_item(pid, &row));
    }

    /// When the player left the game, unix ms (players.last_login; friend::card shows it).
    pub fn set_last_online(&mut self, ms: i64, uow: &mut UnitOfWork) {
        self.row.last_login = Some(ms);
        let pid = self.id();
        uow.push(move |db| db.set_last_online(pid, ms));
    }

    pub fn set_level_exp(&mut self, level: u32, exp: u32, uow: &mut UnitOfWork) {
        (self.row.level, self.row.exp) = (level, exp);
        let pid = self.id();
        uow.push(move |db| db.set_level_exp(pid, level, exp));
    }

    pub fn set_temp_pack_max(&mut self, slots: u32, uow: &mut UnitOfWork) {
        self.row.temp_pack_max = Some(slots);
        let pid = self.id();
        uow.push(move |db| db.set_temp_pack_max(pid, slots));
    }

    pub fn set_supply_box_next(&mut self, at: i64, uow: &mut UnitOfWork) {
        self.row.supply_box_next = at;
        let pid = self.id();
        uow.push(move |db| db.set_supply_box_next(pid, at));
    }

    pub fn put_encounter(&mut self, e: EncounterRow, uow: &mut UnitOfWork) {
        self.encounters.insert(e.encounter_id, e);
        let pid = self.id();
        uow.push(move |db| db.put_encounter(pid, &e));
    }

    pub fn put_shop_grid(&mut self, g: ShopGridRow, uow: &mut UnitOfWork) {
        self.shop_grids.insert((g.shop_id, g.grid_id), g);
        let pid = self.id();
        uow.push(move |db| db.put_shop_grid(pid, &g));
    }

    pub fn id(&self) -> u32 {
        self.row.player_id
    }

    /// The team's character ids, leader first, without empty slots.
    pub fn team(&self) -> Vec<u32> {
        self.row.team.iter().copied().filter(|c| *c != 0).collect()
    }

    // --- characters ---------------------------------------------------------------------

    /// The team's leader (the first slot, never empty).
    pub fn leader(&self) -> Option<&pb::Character> {
        self.character(self.row.team[0])
    }

    pub fn character(&self, char_id: u32) -> Option<&pb::Character> {
        self.characters.iter().find(|c| c.character_id == char_id)
    }

    pub fn owns_character(&self, char_id: u32) -> bool {
        self.character(char_id).is_some()
    }

    pub fn put_character(&mut self, ch: pb::Character, uow: &mut UnitOfWork) {
        let (pid, cid, data) = (self.id(), ch.character_id, ch.encode_to_vec());
        match self.characters.iter_mut().find(|c| c.character_id == cid) {
            Some(c) => *c = ch,
            None => self.characters.push(ch),
        }
        uow.push(move |db| db.put_character(pid, cid, &data));
    }

    pub fn set_team(&mut self, team: [u32; 3], uow: &mut UnitOfWork) {
        self.row.team = team;
        let pid = self.id();
        uow.push(move |db| db.set_team(pid, team));
    }

    pub fn set_name(&mut self, name: &str, uow: &mut UnitOfWork) {
        self.row.name = name.to_string();
        let (pid, name) = (self.id(), name.to_string());
        uow.push(move |db| db.set_name(pid, &name));
    }

    pub fn set_head(&mut self, head: u32, uow: &mut UnitOfWork) {
        self.row.head = head;
        let pid = self.id();
        uow.push(move |db| db.set_head(pid, head));
    }

    pub fn set_sign(&mut self, sign: &str, uow: &mut UnitOfWork) {
        self.row.sign = sign.to_string();
        let (pid, sign) = (self.id(), sign.to_string());
        uow.push(move |db| db.set_sign(pid, &sign));
    }

    /// Store `profile` (the main-data fields kept as one message).
    pub fn save_profile(&mut self, uow: &mut UnitOfWork) {
        let (pid, bytes) = (self.id(), self.profile.encode_to_vec());
        uow.push(move |db| db.set_profile(pid, &bytes));
    }

    pub fn set_location(&mut self, scene_id: u32, channel_id: u32, uow: &mut UnitOfWork) {
        self.row.scene_id = scene_id;
        self.row.channel_id = channel_id;
        let pid = self.id();
        uow.push(move |db| db.set_location(pid, scene_id, channel_id));
    }

    // --- items --------------------------------------------------------------------------

    pub fn instance(&self, tag: EBagItemTag, instance_id: u32) -> Option<&Item> {
        self.by_instance
            .get(&(tag as i32, instance_id))
            .map(|&i| &self.items[i])
    }

    pub fn items_of(&self, item_id: u32) -> impl Iterator<Item = &Item> {
        self.by_item
            .get(&item_id)
            .into_iter()
            .flatten()
            .map(|&i| &self.items[i])
    }

    pub fn items_tagged(&self, tag: EBagItemTag) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(move |it| it.tag == tag as i32)
    }

    // --- scenes and dungeons ------------------------------------------------------------

    pub fn scene(&self, scene_id: u32) -> Option<&SceneRow> {
        self.scenes.get(&scene_id)
    }

    /// How many items the player found in each of a scene's collections: type
    /// (ECollectionType) -> count.
    pub fn found_in(&self, scene_id: u32) -> HashMap<u32, usize> {
        self.scenes
            .get(&scene_id)
            .and_then(|s| pb::SceneData::decode(s.data.as_slice()).ok())
            .map(|d| {
                (d.collections.iter())
                    .map(|c| (c.r#type, c.item_map.len()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// How many crystals the player found, in every scene.
    pub fn crystals_found(&self) -> usize {
        (self.scenes.keys())
            .filter_map(|&s| {
                self.found_in(s)
                    .get(&(pb::ECollectionType::CollectCrystal as u32))
                    .copied()
            })
            .sum()
    }

    /// The scene whose collections hold this item, and the item's reward status there.
    pub fn collected_in(&self, item_id: u32) -> Option<(u32, i32)> {
        self.scenes.values().find_map(|s| {
            let d = pb::SceneData::decode(s.data.as_slice()).ok()?;
            d.collections
                .iter()
                .find_map(|c| c.item_map.get(&item_id))
                .map(|r| (s.scene_id, r.status))
        })
    }

    /// Store a scene's state (its position and process are kept).
    pub fn put_scene(&mut self, mut s: SceneRow, uow: &mut UnitOfWork) {
        if let Some(old) = self.scenes.get(&s.scene_id) {
            (s.pos, s.rot, s.process) = (old.pos, old.rot, old.process);
        }
        let (pid, stored) = (self.id(), s.clone());
        self.scenes.insert(s.scene_id, s);
        uow.push(move |db| db.put_scene(pid, &stored));
    }

    pub fn set_scene_position(
        &mut self,
        scene_id: u32,
        pos: Vec3,
        rot: Vec3,
        uow: &mut UnitOfWork,
    ) {
        if let Some(s) = self.scenes.get_mut(&scene_id) {
            s.pos = Some(pos);
            s.rot = Some(rot);
            let pid = self.id();
            uow.push(move |db| db.set_scene_position(pid, scene_id, pos, rot));
        }
    }

    /// The player's record for a dungeon; a fresh one if never entered.
    pub fn dungeon(&self, dungeon_id: u32) -> pb::DungeonData {
        self.dungeons
            .get(&dungeon_id)
            .cloned()
            .unwrap_or(pb::DungeonData {
                dungeon_id,
                ..Default::default()
            })
    }

    // --- per-system records ---------------------------------------------------------------

    /// One list of a system, decoded, in id order (records that fail to decode are skipped:
    /// the importer and the handlers write only this type).
    pub fn records<M: Message + Default>(&self, system: System, kind: i64) -> Vec<M> {
        self.record_range(system, kind)
            .filter_map(|(_, b)| M::decode(b.as_slice()).ok())
            .collect()
    }

    /// One record of a system, decoded.
    pub fn record<M: Message + Default>(&self, system: System, kind: i64, id: i64) -> Option<M> {
        self.records
            .get(&system)?
            .get(&(kind, id))
            .and_then(|b| M::decode(b.as_slice()).ok())
    }

    /// The ids of one list of a system, in order.
    pub fn record_ids(&self, system: System, kind: i64) -> Vec<i64> {
        self.record_range(system, kind).map(|(id, _)| id).collect()
    }

    fn record_range(&self, system: System, kind: i64) -> impl Iterator<Item = (i64, &Vec<u8>)> {
        self.records
            .get(&system)
            .into_iter()
            .flat_map(move |r| r.range((kind, i64::MIN)..=(kind, i64::MAX)))
            .map(|((_, id), b)| (*id, b))
    }

    pub fn put_record<M: Message>(
        &mut self,
        system: System,
        kind: i64,
        id: i64,
        msg: &M,
        uow: &mut UnitOfWork,
    ) {
        let data = msg.encode_to_vec();
        self.records
            .entry(system)
            .or_default()
            .insert((kind, id), data.clone());
        let pid = self.id();
        uow.push(move |db| db.put_record(pid, system, kind, id, &data));
    }

    pub fn delete_record(&mut self, system: System, kind: i64, id: i64, uow: &mut UnitOfWork) {
        if let Some(r) = self.records.get_mut(&system) {
            r.remove(&(kind, id));
        }
        let pid = self.id();
        uow.push(move |db| db.delete_record(pid, system, kind, id));
    }

    pub fn put_gacha_pity(&mut self, p: PityRow, uow: &mut UnitOfWork) {
        self.gacha_pity.insert(p.grp, p);
        let pid = self.id();
        uow.push(move |db| db.put_gacha_pity(pid, &p));
    }

    /// The next free instance id of a bag tag (weapons, posters, ...): one above the highest.
    pub fn next_instance(&self, tag: EBagItemTag) -> u32 {
        self.items_tagged(tag)
            .map(|it| it.instance_id)
            .max()
            .unwrap_or(0)
            + 1
    }

    /// The next id in one list of a system (one above the highest).
    pub fn next_record_id(&self, system: System, kind: i64) -> i64 {
        self.record_ids(system, kind).last().copied().unwrap_or(0) + 1
    }

    pub fn set_archive(&mut self, key: String, value: String, uow: &mut UnitOfWork) {
        self.archive.insert(key.clone(), value.clone());
        let pid = self.id();
        uow.push(move |db| db.put_archive(pid, &key, &value));
    }

    pub fn put_dungeon(&mut self, d: pb::DungeonData, uow: &mut UnitOfWork) {
        let (pid, id, data) = (self.id(), d.dungeon_id, d.encode_to_vec());
        self.dungeons.insert(id, d);
        uow.push(move |db| db.put_dungeon(pid, id, &data));
    }
}

impl PlayerState {
    /// A counter's value (0 if never set).
    pub fn counter(&self, name: &str) -> i64 {
        self.counter_or(name, 0)
    }

    /// A counter's value, `default` if never set.
    pub fn counter_or(&self, name: &str, default: i64) -> i64 {
        self.counters.get(name).copied().unwrap_or(default)
    }

    pub fn set_counter(&mut self, name: &'static str, value: i64, uow: &mut UnitOfWork) {
        self.counters.insert(name.to_owned(), value);
        let pid = self.id();
        uow.push(move |db| db.put_counter(pid, name, value));
    }
}
