//! The game's own config tables the server rules come from (data/cfg/*.json, the client's
//! tables exported as JSON). Only tables a rule uses are loaded.

pub mod abilities;
pub mod abyss;
pub mod achieve_book;
pub mod actions;
pub mod activity_quests;
pub mod areas;
pub mod atlas;
pub mod attachments;
pub mod battle;
pub mod battle_pass;
pub mod bless_trees;
pub mod buffs;
pub mod campfires;
pub mod carousel;
pub mod challenges;
pub mod character_achievements;
pub mod characters;
pub mod chat;
pub mod chests;
pub mod collections;
pub mod dungeons;
pub mod dye;
pub mod equipment;
pub mod field_keys;
pub mod fireworks;
pub mod fishing;
pub mod gacha;
pub mod game_hall;
pub mod gates;
pub mod gathering;
pub mod gift_bags;
pub mod handbook;
pub mod intimacy;
pub mod investigations;
pub mod items;
pub mod life;
pub mod mails;
pub mod monsters;
pub mod month_card;
pub mod music;
pub mod new_player;
pub mod pets;
pub mod photos;
pub mod plaza;
pub mod posters;
pub mod potions;
pub mod pots;
pub mod profile;
pub mod quests;
pub mod quick_obtain;
pub mod regular_events;
pub mod scene_progress;
pub mod scenic;
pub mod shop;
pub mod side_jobs;
pub mod sign_in;
pub mod spawns;
pub mod turntables;
pub mod upgrades;
pub mod weapon_locks;
pub mod wishing;
pub mod world_levels;

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

/// The tutorial field (SceneGuide), where a new player starts.
pub const TUTORIAL: u32 = 100;
/// The player's home plaza (Home_Day_001).
pub const PLAZA: u32 = 9999;
/// EWeaponSystemType listed by GetWeapon/GetArmor: Chopping, Strike, Shooting, Magic.
pub const BATTLE_SYSTEMS: [u32; 4] = [1, 2, 3, 4];
/// EWeaponSystemType of the life tools (axe, rod, net, ...).
pub const GATHER_SYSTEM: u32 = 6;
/// Gold, the currency most things cost.
pub const GOLD: u32 = 101;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneKind {
    Other,
    Field,
    Dungeon,
    EventMap,
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub id: u32,
    pub kind: SceneKind,
    /// Where a player entering without a spot of their own stands; in a dungeon level, where its
    /// team's leader stands (spawns.rs).
    pub spawn: Option<spawns::Spot>,
    /// Where a player's first entry into it puts them, if not at `spawn`.
    pub first_arrival: Option<spawns::Spot>,
}

#[derive(Debug, Default)]
pub struct GameData {
    pub items: items::Items,
    pub actions: actions::Actions,
    pub life: life::Life,
    pub gathering: gathering::Gathering,
    /// The fireworks parties and their reminders (game::fireworks).
    pub fireworks: fireworks::Fireworks,
    pub fishing: fishing::Fishing,
    pub atlas: atlas::Atlas,
    pub quests: quests::Quests,
    /// Gift bag item id -> what opening it gives.
    pub gift_bags: HashMap<u32, gift_bags::GiftBag>,
    pub quick_obtain: quick_obtain::QuickObtain,
    pub abyss: abyss::Abyss,
    pub abilities: abilities::Abilities,
    pub area_missions: areas::AreaMissions,
    pub scenic: scenic::ScenicSpots,
    /// How fast and how repetitively a player may chat, per channel type.
    pub chat: chat::ChatRules,
    /// The handbook's places and the dungeon entrances each field shows.
    pub handbook: handbook::Handbook,
    /// The fields and entrances that quests open.
    pub gates: gates::Gates,
    /// The keys of the Resource Fields.
    pub field_keys: field_keys::FieldKeys,
    /// The Imprint Catalog entry of each poster.
    pub posters: posters::Posters,
    pub new_player: new_player::NewPlayer,
    /// Profile pictures and the status line.
    pub profile: profile::Profile,
    /// The friend tags and card backgrounds, and the intimacy each takes.
    pub intimacy: intimacy::Intimacy,
    pub music: music::Music,
    pub plaza: plaza::Plaza,
    pub campfires: campfires::Campfires,
    pub challenges: challenges::Challenges,
    pub turntables: turntables::Turntables,
    /// Strengthening and dismantling weapons and armor (game::strengthen, game::dismantle).
    pub upgrades: upgrades::Upgrades,
    /// Weapon attachments: their install costs and the quests giving them (game::attachments).
    pub attachments: attachments::Attachments,
    /// The Agentia potions' global buffs (game::items).
    pub potions: potions::Potions,
    /// The Game Hall's modes and rules (game::game_hall).
    pub game_hall: game_hall::GameHall,
    pub month_card: month_card::MonthCard,
    /// The sign-in events (game::sign_in).
    pub sign_ins: sign_in::SignIns,
    /// The regular events, such as Daily Dessert (game::regular_events).
    pub regular_events: regular_events::RegularEvents,
    /// The event quests (game::activity_quests).
    pub activity_quests: activity_quests::ActivityQuests,
    /// Every event the game's banner may show, in its order, with names (game::carousel).
    pub carousel: carousel::Carousel,
    /// The monthly battle passes (game::battle_pass).
    pub battle_passes: battle_pass::BattlePasses,
    /// Each character's achievements, medallions and rewards (game::character_achievements).
    pub character_achievements: character_achievements::CharacterAchievements,
    /// The wishing trees' boxes (game::bless_trees).
    pub bless_trees: bless_trees::BlessTrees,
    pub chests: chests::Chests,
    pub equipment: equipment::Equipment,
    /// Collection item id -> its collection type and reward.
    pub collectables: HashMap<u32, collections::Collectable>,
    /// Each map's pots and leaves (game::pots).
    pub pots: pots::Pots,
    /// Collection level/exp per type and scene (Level.json).
    pub collection_levels: collections::Levels,
    /// What each scene's exploration counts (Scene.json SceneProgress).
    pub scene_progress: scene_progress::SceneProgress,
    pub shops: shop::Shops,
    /// Field encounter id -> cooldown in seconds.
    pub encounters: HashMap<u32, u32>,
    pub scenes: HashMap<u32, Scene>,
    pub areas: HashMap<u32, Vec<u32>>,
    pub weapon_system: HashMap<u32, u32>,
    pub armor_system: HashMap<u32, u32>,
    pub dungeons: HashMap<u32, dungeons::Dungeon>,
    /// The chests that may stand inside an Aberrant Field, by kind.
    pub dungeon_chests: dungeons::DungeonChests,
    /// Monster id -> EMonsterTag.
    pub monsters: monsters::Monsters,
    /// Weapons that random rolls leave out until the player has had their family.
    pub weapon_locks: weapon_locks::WeaponLocks,
    /// The goals that open each world level.
    pub world_levels: world_levels::WorldLevels,
    pub gacha: gacha::Gacha,
    pub dye: dye::Dye,
    /// What can be caught, with which tower, and what a release gives (game::pets).
    pub pets: pets::Pets,
    pub investigations: investigations::Investigations,
    pub achieve_book: achieve_book::AchieveBook,
    /// The Photo Wall's limits and prices (game::photos).
    pub photos: photos::PhotoRules,
    pub wishing: wishing::Wishing,
    pub side_jobs: side_jobs::SideJobs,
    pub foods: buffs::Foods,
    pub characters: HashMap<u32, characters::CharacterCfg>,
    /// Outfit item id -> its slot, gender and owner.
    pub fashion: HashMap<u32, characters::Fashion>,
    /// The game's own mails (game::mail::send_template, game::daily_mails).
    pub mails: mails::Mails,
    /// How many mails a mailbox keeps (Mail_CollectMax_Count).
    pub mail_keep_max: usize,
}

#[derive(Deserialize)]
struct Table<T> {
    datas: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SceneCfg {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_scene_type: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AreaCfg {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    area_data_group: Vec<AreaRef>,
}

#[derive(Deserialize)]
struct AreaRef {
    #[serde(rename = "AreaID")]
    area_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SystemCfg {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_weapon_system_type: u32,
}

/// The ISO weekday (1 = Monday) at unix time `now` in the time zone `tz` (seconds east of UTC).
pub fn weekday(now: i64, tz: i64) -> u32 {
    let days = (now + tz).div_euclid(86400);
    ((days + 3).rem_euclid(7) + 1) as u32 // 1970-01-01 was a Thursday
}

pub(crate) fn rows<T: DeserializeOwned>(dir: &Path, file: &str, table: &str) -> Result<Vec<T>> {
    let path = dir.join(file);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("{} (game data in data/cfg, see README)", path.display()))?;
    // Only the table asked for is decoded, straight into its rows; the file's other tables
    // stay unparsed text (a whole file as a serde_json::Value tree took several times its size,
    // once per table read, and the allocator kept it).
    let mut all: HashMap<String, &RawValue> =
        serde_json::from_str(&text).with_context(|| path.display().to_string())?;
    let t = all
        .remove(table)
        .with_context(|| format!("{}: no table {table}", path.display()))?;
    Ok(serde_json::from_str::<Table<T>>(t.get())
        .with_context(|| format!("{}: {table}", path.display()))?
        .datas)
}

impl GameData {
    /// Load the tables from `dir`; `tz` is the server time zone (seconds east of UTC), which the
    /// tables' dates are in.
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let mut spawns = spawns::scene_spawns(dir)?;
        let mut firsts = spawns::first_arrivals(dir)?;
        let scenes = rows::<SceneCfg>(dir, "Scene.json", "Scene")?
            .into_iter()
            .map(|r| {
                let kind = match r.new_scene_type {
                    1 => SceneKind::Field,
                    2 => SceneKind::Dungeon,
                    3 => SceneKind::EventMap,
                    _ => SceneKind::Other,
                };
                let spawn = spawns.remove(&r.id);
                let first_arrival = firsts.remove(&r.id);
                (
                    r.id,
                    Scene {
                        id: r.id,
                        kind,
                        spawn,
                        first_arrival,
                    },
                )
            })
            .collect();
        let areas = rows::<AreaCfg>(dir, "Area.json", "AreaData")?
            .into_iter()
            .map(|r| {
                (
                    r.id,
                    r.area_data_group.into_iter().map(|a| a.area_id).collect(),
                )
            })
            .collect();
        let systems = |file: &str, table: &str| -> Result<HashMap<u32, u32>> {
            Ok(rows::<SystemCfg>(dir, file, table)?
                .into_iter()
                .map(|r| (r.id, r.new_weapon_system_type))
                .collect())
        };
        let dungeons = dungeons::load(dir, tz)?;
        let items = items::Items::load(dir)?;
        let learn_window = items
            .global_numbers("ExpressionLearningTimer")
            .and_then(|v| v.first().copied());
        let paired_window = items
            .global_numbers("MultiplayerExpressionTimeout")
            .and_then(|v| v.first().copied());
        let profile = profile::Profile::load(dir, &items)?;
        let quests = quests::Quests::load(dir, tz)?;
        let wishing = wishing::Wishing::load(dir, &quests)?;
        let side_jobs = side_jobs::SideJobs::load(&quests, &items)?;
        let attachments = attachments::Attachments::load(dir, &items, &quests, GOLD)?;
        let world_levels = world_levels::WorldLevels::load(dir, &quests)?;
        let collectables = collections::load(dir)?;
        Ok(Self {
            actions: actions::Actions::load(dir, learn_window, paired_window)?,
            life: life::Life::load(dir, tz)?,
            gathering: gathering::Gathering::load(dir)?,
            fireworks: fireworks::Fireworks::load(&items)?,
            fishing: fishing::Fishing::load(dir)?,
            atlas: atlas::Atlas::load(dir)?,
            gates: gates::Gates::load(dir, &quests)?,
            quests,
            gift_bags: gift_bags::load(dir)?,
            quick_obtain: quick_obtain::QuickObtain::load(dir)?,
            abyss: abyss::Abyss::load(dir, tz)?,
            abilities: abilities::Abilities::load(dir)?,
            area_missions: areas::AreaMissions::load(dir)?,
            scenic: scenic::ScenicSpots::load(dir)?,
            chat: chat::ChatRules::load(dir)?,
            handbook: handbook::Handbook::load(dir)?,
            posters: posters::Posters::load(dir)?,
            new_player: new_player::NewPlayer {
                head: profile.free_head(),
                ..new_player::NewPlayer::from_config(&items)
            },
            profile,
            intimacy: intimacy::Intimacy::load(dir, &items)?,
            music: music::Music::load(dir)?,
            plaza: plaza::Plaza::load(dir, &items)?,
            campfires: campfires::Campfires::load(&items),
            challenges: challenges::Challenges::load(dir, &items)?,
            turntables: turntables::Turntables::load(dir, tz, &items)?,
            upgrades: upgrades::Upgrades::load(dir, &items)?,
            attachments,
            potions: potions::Potions::load(&items)?,
            game_hall: game_hall::GameHall::load(dir, &items)?,
            month_card: month_card::MonthCard::load(&items)?,
            sign_ins: sign_in::SignIns::load(dir, tz)?,
            regular_events: regular_events::RegularEvents::load(dir, tz, &items)?,
            activity_quests: activity_quests::ActivityQuests::load(dir, tz)?,
            carousel: carousel::Carousel::load(dir, tz)?,
            battle_passes: battle_pass::BattlePasses::load(dir, tz, &items)?,
            character_achievements: character_achievements::CharacterAchievements::load(dir)?,
            bless_trees: bless_trees::BlessTrees::load(dir, tz)?,
            gacha: gacha::Gacha::load(dir, tz, &items)?,
            dye: dye::Dye::load(dir, &items)?,
            pets: pets::Pets::load(dir)?,
            investigations: investigations::Investigations::load(dir, &items)?,
            achieve_book: achieve_book::AchieveBook::load(dir, &items)?,
            photos: photos::PhotoRules::load(&items),
            wishing,
            side_jobs,
            foods: buffs::Foods::load(dir)?,
            chests: chests::Chests::load(dir)?,
            equipment: equipment::Equipment::load(dir)?,
            pots: pots::load(&collectables),
            collectables,
            collection_levels: collections::Levels::load(dir)?,
            scene_progress: scene_progress::load(dir)?,
            mails: mails::Mails::load(dir, &items)?,
            mail_keep_max: items.global_number("Mail_CollectMax_Count").unwrap_or(30) as usize,
            items,
            shops: shop::Shops::load(dir, tz)?,
            encounters: battle::load(dir)?,
            scenes,
            areas,
            weapon_system: systems("Weapon.json", "Weapon")?,
            armor_system: systems("Armor.json", "Armor")?,
            field_keys: field_keys::FieldKeys::load(dir, &dungeons)?,
            dungeons,
            dungeon_chests: dungeons::DungeonChests::load(dir)?,
            monsters: monsters::Monsters::load(dir)?,
            weapon_locks: weapon_locks::WeaponLocks::load(dir)?,
            world_levels,
            characters: characters::load(dir)?,
            fashion: characters::fashion(dir)?,
        })
    }

    /// Scenes a player can be in through ChangeSceneChannel: fields, event maps and the plaza.
    /// Dungeons are entered with DungeonEnter.
    pub fn enterable(&self, scene_id: u32) -> bool {
        scene_id == PLAZA
            || matches!(self.scenes.get(&scene_id), Some(s) if matches!(s.kind, SceneKind::Field | SceneKind::EventMap))
    }

    /// Where a player entering `scene_id` without a spot of their own stands: on their first
    /// entry its first arrival if it has one, else its spawn point.
    pub fn scene_spawn(&self, scene_id: u32, first: bool) -> Option<spawns::Spot> {
        let s = self.scenes.get(&scene_id)?;
        first.then_some(s.first_arrival).flatten().or(s.spawn)
    }

    /// Where each slot of a team entering dungeon level `level` stands (leader, then the two
    /// supports), if the level has a spawn point.
    pub fn team_spawn(&self, level: u32) -> Option<[spawns::Spot; 3]> {
        let s = self.scenes.get(&level)?;
        matches!(s.kind, SceneKind::Dungeon)
            .then_some(s.spawn)
            .flatten()
            .map(spawns::team_spawn)
    }

    pub fn is_battle_system(system: u32) -> bool {
        BATTLE_SYSTEMS.contains(&system)
    }
}

/// How many players a scene channel takes (GlobalConfig): matchmaking fills a channel to
/// `fill`, a player may pick a channel by number while it has fewer than `buffer`, and follow
/// another player (their plaza, their channel) while it has fewer than `max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub fill: usize,
    pub buffer: usize,
    pub max: usize,
}

/// The game's channel rules (GlobalConfig): normal scenes (Channel*PlayerNum), the stage scene
/// (SpecialSceneID, StageSceneChannel*PlayerNum, open on StageSceneOpenDay between
/// StageSceneOpenTime hours, server time), and the highest public channel number
/// (MaxPublicChannelId). The client never reads these: the server enforces them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelRules {
    pub normal: Limits,
    pub stage: Limits,
    pub stage_scene: u32,
    /// ISO weekdays (1 = Monday) the stage opens.
    pub stage_days: Vec<u32>,
    /// Opening hours [from, to) in server time.
    pub stage_hours: (u32, u32),
    pub max_public: u32,
}

impl Default for ChannelRules {
    fn default() -> Self {
        Self {
            normal: Limits {
                fill: 30,
                buffer: 50,
                max: 70,
            },
            stage: Limits {
                fill: 100,
                buffer: 120,
                max: 150,
            },
            stage_scene: 1000,
            stage_days: (1..=7).collect(),
            stage_hours: (19, 24),
            max_public: 10000,
        }
    }
}

impl ChannelRules {
    pub fn limits(&self, scene_id: u32) -> Limits {
        if scene_id == self.stage_scene {
            self.stage
        } else {
            self.normal
        }
    }

    /// Whether the stage is open at unix time `now` (server time zone `tz`).
    pub fn stage_open(&self, now: i64, tz: i64) -> bool {
        let hour = ((now + tz).rem_euclid(86400) / 3600) as u32;
        self.stage_days.contains(&weekday(now, tz))
            && (self.stage_hours.0..self.stage_hours.1).contains(&hour)
    }
}

impl GameData {
    /// The channel rules from GlobalConfig (each value falls back to the shipped one).
    pub fn channel_rules(&self) -> ChannelRules {
        let d = ChannelRules::default();
        let g = |k: &str| self.items.global_numbers(k);
        let one = |k: &str, or: usize| {
            g(k).and_then(|v| v.first().copied())
                .map_or(or, |v| v as usize)
        };
        let limits = |p: &str, or: Limits| Limits {
            fill: one(&format!("{p}DefaultPlayerNum"), or.fill),
            buffer: one(&format!("{p}BufferPlayerNum"), or.buffer),
            max: one(&format!("{p}MaxPlayerNum"), or.max),
        };
        ChannelRules {
            normal: limits("Channel", d.normal),
            stage: limits("StageSceneChannel", d.stage),
            stage_scene: one("SpecialSceneID", d.stage_scene as usize) as u32,
            stage_days: g("StageSceneOpenDay")
                .map(|v| v.into_iter().map(|x| x as u32).collect())
                .unwrap_or(d.stage_days),
            stage_hours: g("StageSceneOpenTime")
                .filter(|v| v.len() == 2)
                .map_or(d.stage_hours, |v| (v[0] as u32, v[1] as u32)),
            max_public: one("MaxPublicChannelId", d.max_public as usize) as u32,
        }
    }
}
