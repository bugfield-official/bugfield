//! Quests (Quest table), their conditions (Achieve table rows the quests use) and the story
//! (Story table: chapters of stories, each story starting one quest group).
//!
//! A quest group's quests are done in id order. A story starts with its QuestID (the first
//! quest of a group) once the story before it is done and the player's level is high enough;
//! the client asks for it (AcceptQuestReq).
//!
//! A quest's conditions come in sets (ConditionSetGroup.QuestConditionSet): it is done once
//! every condition of any one set is met, as the client reckons (ConditionSetGroup.QuestState
//! is a set's own as soon as one set is done). Quest 100053 offers two: an "(Optional)" field
//! mission, or using a mechanism. Each condition has its resource (ResourceID, by position);
//! a resource of type 1 is a field flag (QuestResource: QuestResourceID, SceneID) that the
//! server opens while the condition is in progress (game::quests::open_flags).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;
use super::shop::parse_time;

/// EAchieveCondition values the server counts (the rest do not progress yet).
pub mod kind {
    pub const KILL_MONSTER: u32 = 1;
    /// [item]: how many gained.
    pub const GET_ITEM: u32 = 2;
    /// [scene]: a field chest (Supply Crate) opened there.
    pub const OPEN_BOX: u32 = 3;
    pub const COOKING_SUCCESS: u32 = 22;
    pub const FISHING_SUCCESS: u32 = 26;
    pub const HANDICRAFT_PROCESS: u32 = 49;
    pub const MAKE_PROCESS: u32 = 50;
    pub const SPIN_PROCESS: u32 = 51;
    /// A chat expression (sticker or emoji) sent.
    pub const EMOTION: u32 = 74;
    pub const USE_VITALITY: u32 = 80;
    pub const USE_ENERGY: u32 = 81;
    pub const USE_GOLD: u32 = 85;
    pub const KILL_MONSTER_NUM: u32 = 86;
    /// [scene]: a side quest there finished.
    pub const SIDE_QUEST_IN: u32 = 104;
    /// Any field chest opened.
    pub const OPEN_ANY_BOX: u32 = 119;
    pub const WEARING_FASHION: u32 = 127;
    pub const PLACING_FURNITURE: u32 = 129;
    /// An interaction item used (an Expression of type InterAction).
    pub const USE_INTERACTIVE_ITEM: u32 = 165;
    /// Another player's plaza liked.
    pub const GARDEN_LIKE: u32 = 176;
    pub const ADD_FRIEND: u32 = 177;
    pub const COOKING_NUM_OF: u32 = 20;
    pub const FISHING_CATCHES_OF: u32 = 28;
    /// A dish that failed (CookingFailNum0).
    pub const COOKING_FAILED: u32 = 23;
    /// Equipment dismantled, each piece (Decompose0).
    pub const DISMANTLE: u32 = 124;
    /// A character fell in battle (CharacterDeath).
    pub const CHARACTER_FELL: u32 = 131;
    /// [character]: its level breaks (a state; CharacterLvBreak).
    pub const BREAKS_OF: u32 = 90;
    pub const HANDICRAFT_NUM_OF: u32 = 55;
    pub const MAKE_NUM_OF: u32 = 56;
    pub const SPIN_NUM_OF: u32 = 57;
    pub const GLOVES_GAINS: u32 = 67;
    pub const AXE_GAINS: u32 = 68;
    pub const HAMMER_GAINS: u32 = 69;
    pub const NET_GAINS: u32 = 70;
    pub const BOTTLE_GAINS: u32 = 71;
    pub const PICK_GAINS: u32 = 72;
    pub const FINISH_MISSION: u32 = 4;
    /// [scene]: a field encounter won there.
    pub const FINISH_ENCOUNTER: u32 = 5;
    pub const DUNGEON_PASS: u32 = 6;
    pub const TALK: u32 = 9;
    pub const ABYSS_STAR: u32 = 58;
    pub const ABYSS_STAGE_CLEAR: u32 = 59;
    pub const ABYSS_TIME: u32 = 60;
    pub const PLAYER_LV: u32 = 36;
    pub const QUEST_TALK: u32 = 37;
    pub const GACHA: u32 = 38;
    pub const GO_SOME_SCENE: u32 = 39;
    pub const MECHANISM: u32 = 40;
    pub const AREA_UNLOCK_NUM: u32 = 43;
    pub const ITEM_NUM: u32 = 44;
    pub const FINISH_THE_ENCOUNTER: u32 = 45;
    pub const EAT_FOOD: u32 = 75;
    pub const FASHION_STAIN_NUM: u32 = 164;
    pub const COOKING_NUM: u32 = 168;
    /// [scene]: the share of it explored, in ten-thousandths (game::explore::ratio).
    pub const SCENE_EXPLORE: u32 = 113;
    /// Handicraft, furniture making and weaving done (as their ...Process kinds).
    pub const HANDICRAFT_SUCCESS: u32 = 46;
    pub const MAKE_SUCCESS: u32 = 47;
    pub const SPIN_SUCCESS: u32 = 48;
    /// Gathering done with the kind's tool (a gather, not what it gave).
    pub const GLOVES_GATHER: u32 = 61;
    pub const AXE_GATHER: u32 = 62;
    pub const HAMMER_GATHER: u32 = 63;
    pub const NET_GATHER: u32 = 64;
    pub const BOTTLE_GATHER: u32 = 65;
    pub const PICK_GATHER: u32 = 66;
    /// Beachcombing: a gather of the seaside's nodes, those of the pick's type.
    pub const CATCH_THE_SEA: u32 = 76;
    /// A game day logged in on.
    pub const LOGIN_DAYS: u32 = 82;
    /// A Side Job (EQuestType DailyQuest) claimed.
    pub const SIDE_JOBS: u32 = 84;
    /// A daily wishing task (EQuestType RandomEventQuest) finished.
    pub const WISH_TASKS: u32 = 179;
    /// [level]: characters at it or above (a state).
    pub const CHARACTER_LEVELS: u32 = 79;
    /// Gathering done in the field (any tool).
    pub const EXPLORE_GATHER: u32 = 83;
    /// Any field encounter won.
    pub const ANY_ENCOUNTER: u32 = 115;
    /// Any dungeon cleared.
    pub const FINISH_DUNGEON: u32 = 116;
    /// A resource dungeon cleared (EMissionType ResourceDungeon).
    pub const FINISH_RESOURCE_DUNGEON: u32 = 117;
    /// Any world puzzle won.
    pub const ANY_PUZZLE: u32 = 118;
    /// [star]: characters promoted to it or above (a state).
    pub const CHARACTER_STARS: u32 = 120;
    /// An armor piece put on.
    pub const WEARING_EQUIP: u32 = 122;
    /// An Astral Atlas box bought (a star key unlocked).
    pub const ATLAS_BOX: u32 = 125;
    /// [action]: that emote action used.
    pub const ACTION: u32 = 126;
    /// The team's captain changed.
    pub const SWITCH_CAPTAIN: u32 = 128;
    /// A character's level cap broken.
    pub const CHARACTER_BREAK: u32 = 134;
    /// Characters in the team (a state).
    pub const TEAM_SIZE: u32 = 135;
    /// [quest]: that quest finished (a state).
    pub const COMPLETE_QUEST: u32 = 136;
    /// A crystal ability levelled up.
    pub const ABILITY_UP: u32 = 138;
    /// An area terminal activated (an area unlocked).
    pub const AREA_ACTIVATED: u32 = 139;
    /// An area terminal upgraded.
    pub const AREA_UPGRADED: u32 = 140;
    /// A teleport point found (collection CollectPortal).
    pub const TELEPORT_POINT: u32 = 141;
    /// A scenic spot discovered.
    pub const SCENIC_SPOT: u32 = 142;
    /// The player card's look changed (wallpaper, badge, avatar frame, pendant).
    pub const CARD_LOOK: u32 = 143;
    /// [EPlayerAppearanceType]: a character's look of that type changed (2: the umbrella).
    pub const APPEARANCE_TYPE: u32 = 144;
    /// Equipment strengthened, weapon or armor ("Enhance Equipment"; EAchieveCondition
    /// StrengEquip0).
    pub const STRENGTHEN_EQUIP: u32 = 123;
    /// A character's weapon changed.
    pub const CHANGE_WEAPON: u32 = 145;
    /// Stamina (vitality) restored: a potion or a purchase.
    pub const RESTORE_VITALITY: u32 = 146;
    /// Energy restored: a potion or a purchase.
    pub const RESTORE_ENERGY: u32 = 147;
    /// Armor pieces dismantled (DisassembleArmorNum).
    pub const DISMANTLE_ARMOR: u32 = 148;
    /// An armor piece strengthened ("Ascend Armor"; StarUpArmorNum).
    pub const STRENGTHEN_ARMOR: u32 = 149;
    /// Weapons dismantled (DisassembleWeaponNum).
    pub const DISMANTLE_WEAPON: u32 = 150;
    /// A weapon strengthened ("Ascend Weapon"; StarUpWeaponNum).
    pub const STRENGTHEN_WEAPON: u32 = 151;
    /// [currency]: a shop purchase paid with it.
    pub const BUY_WITH: u32 = 153;
    /// A commission's (EQuestType DelegateQuest) reward claimed.
    pub const COMMISSION_REWARD: u32 = 154;
    /// A poster (footage) put on.
    pub const WEAR_POSTER: u32 = 155;
    /// Switched to another channel of the same field.
    pub const CHANGE_CHANNEL: u32 = 156;
    /// An ordinary character skill levelled up.
    pub const SKILL_UP: u32 = 157;
    /// A character's ultimate levelled up.
    pub const ULTIMATE_UP: u32 = 158;
    /// A life skill levelled up.
    pub const LIFE_SKILL_UP: u32 = 159;
    /// A poster's stars raised (PosterStarUPNum).
    pub const POSTER_STAR_UP: u32 = 160;
    /// A side quest finished.
    pub const SIDE_QUEST_DONE: u32 = 162;
}

/// One condition (an Achieve row): what counts, for what, how many times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub id: u32,
    /// EAchieveCondition
    pub kind: u32,
    pub params: Vec<u32>,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestCfg {
    pub id: u32,
    pub group: u32,
    /// EQuestType (NewType; 0 for the few without one).
    pub kind: i32,
    /// Rewarded and finished the moment its conditions are met (else the player claims it).
    pub immediate: bool,
    pub reward: Option<u32>,
    /// Given the first time only, with `reward`.
    pub first_reward: Option<u32>,
    /// How many times it can be done.
    pub limit: u32,
    /// The field it is done in: its conditions' first resource with one (QuestResource SceneID).
    pub scene: Option<u32>,
    /// Every set's conditions, in order (as the quest lists them).
    pub conditions: Vec<u32>,
    pub sets: Vec<ConditionSet>,
}

/// One way to do a quest: all of these conditions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConditionSet {
    pub conditions: Vec<u32>,
    /// Condition -> the field flag its resource opens: (scene, flag).
    pub flags: Vec<(u32, Flag)>,
}

/// A field flag a quest opens (a mission's spawn, a marker): QuestResource type 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Flag {
    pub scene: u32,
    pub id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Story {
    pub id: u32,
    /// 0 for a story no chapter lists.
    pub chapter: u32,
    /// What its chapter asks to be explored: a scene and the percent of it.
    pub explored: Option<(u32, u32)>,
    pub pre: Option<u32>,
    pub level: u32,
    /// Not before this unix time.
    pub from: Option<i64>,
    /// The first quest of the story's group.
    pub quest: u32,
    /// The reward for finishing it, claimed by the story id (Story.Reward).
    pub reward: Option<u32>,
}

#[derive(Debug, Default)]
pub struct Quests {
    pub quests: HashMap<u32, QuestCfg>,
    /// Group -> its quests in order.
    pub groups: HashMap<u32, Vec<u32>>,
    pub conditions: HashMap<u32, Condition>,
    pub stories: HashMap<u32, Story>,
    /// Quest group -> the story it plays.
    pub story_of_group: HashMap<u32, u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct QuestRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    quest_group: u32,
    #[serde(default)]
    limit_num: u32,
    #[serde(default)]
    is_immed_reward: bool,
    reward: Option<u32>,
    first_reward: Option<u32>,
    #[serde(rename = "ConditionSetGroupID", default)]
    condition_set_group_id: u32,
    #[serde(default)]
    new_type: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SetGroupRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    quest_condition_set: Vec<SetRow>,
}

#[derive(Deserialize)]
struct SetRow {
    #[serde(rename = "AchieveConditionID", default)]
    ids: Vec<u32>,
    #[serde(rename = "ResourceID", default)]
    resources: Vec<u32>,
}

#[derive(Deserialize)]
struct ResourceRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "QuestResourceItems", default)]
    items: Vec<ResourceItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ResourceItem {
    #[serde(default)]
    new_quest_resource_type: u32,
    #[serde(rename = "QuestResourceID", default)]
    quest_resource_id: u32,
    #[serde(rename = "SceneID", default)]
    scene_id: u32,
}

/// QuestResource type of a field flag.
const FLAG_RESOURCE: u32 = 1;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AchieveRow {
    #[serde(rename = "ID", default)]
    id: u32,
    #[serde(default)]
    param: Vec<u32>,
    #[serde(default)]
    count_param: u32,
    #[serde(default)]
    new_achieve_condition: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ChapterRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    story_list: Vec<u32>,
    /// A scene and the percent of it; none for the first chapter.
    #[serde(default)]
    map_completion_unlock: Vec<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StoryRow {
    #[serde(rename = "ID")]
    id: u32,
    pre_story_unlock: Option<u32>,
    #[serde(default)]
    lv_unlock: u32,
    time_unlock: Option<String>,
    #[serde(rename = "QuestID", default)]
    quest_id: u32,
    reward: Option<u32>,
}

impl Quests {
    /// `tz`: the server time zone (seconds east of UTC) the tables' dates are in.
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let resources = rows::<ResourceRow>(dir, "Quest.json", "QuestResource")?;
        let scene_of: HashMap<u32, u32> = (resources.iter())
            .filter_map(|r| Some((r.id, r.items.iter().map(|i| i.scene_id).find(|&s| s != 0)?)))
            .collect();
        let flags: HashMap<u32, Vec<Flag>> = resources
            .into_iter()
            .map(|r| {
                let flags = r
                    .items
                    .into_iter()
                    .filter(|i| i.new_quest_resource_type == FLAG_RESOURCE)
                    .map(|i| Flag {
                        scene: i.scene_id,
                        id: i.quest_resource_id,
                    })
                    .collect();
                (r.id, flags)
            })
            .collect();
        let set = |row: SetRow| ConditionSet {
            flags: (row.ids.iter().zip(&row.resources))
                .flat_map(|(&c, r)| flags.get(r).into_iter().flatten().map(move |&f| (c, f)))
                .collect(),
            conditions: row.ids,
        };
        let groups_rows = rows::<SetGroupRow>(dir, "Quest.json", "ConditionSetGroup")?;
        let set_scene: HashMap<u32, u32> = (groups_rows.iter())
            .filter_map(|g| {
                let mut resources = g.quest_condition_set.iter().flat_map(|s| &s.resources);
                Some((g.id, resources.find_map(|r| scene_of.get(r).copied())?))
            })
            .collect();
        let sets: HashMap<u32, Vec<ConditionSet>> = groups_rows
            .into_iter()
            .map(|g| (g.id, g.quest_condition_set.into_iter().map(set).collect()))
            .collect();
        let mut quests = HashMap::new();
        let mut groups: HashMap<u32, Vec<u32>> = HashMap::new();
        for q in rows::<QuestRow>(dir, "Quest.json", "Quest")? {
            groups.entry(q.quest_group).or_default().push(q.id);
            let sets = sets
                .get(&q.condition_set_group_id)
                .cloned()
                .unwrap_or_default();
            quests.insert(
                q.id,
                QuestCfg {
                    id: q.id,
                    group: q.quest_group,
                    kind: q.new_type,
                    immediate: q.is_immed_reward,
                    reward: q.reward,
                    first_reward: q.first_reward,
                    limit: q.limit_num.max(1),
                    scene: set_scene.get(&q.condition_set_group_id).copied(),
                    conditions: sets.iter().flat_map(|s| s.conditions.clone()).collect(),
                    sets,
                },
            );
        }
        for g in groups.values_mut() {
            g.sort_unstable();
        }
        let used: HashSet<u32> = quests
            .values()
            .flat_map(|q| q.conditions.iter().copied())
            .collect();
        let conditions = load_conditions(dir, &used)?;
        let mut chapter_of = HashMap::new();
        for c in rows::<ChapterRow>(dir, "Story.json", "StoryChapter")? {
            let explored = match c.map_completion_unlock[..] {
                [scene, percent] => Some((scene, percent)),
                _ => None,
            };
            chapter_of.extend(c.story_list.into_iter().map(|s| (s, (c.id, explored))));
        }
        let mut stories = HashMap::new();
        let mut story_of_group = HashMap::new();
        for s in rows::<StoryRow>(dir, "Story.json", "Story")? {
            if let Some(q) = quests.get(&s.quest_id) {
                story_of_group.insert(q.group, s.id);
            }
            let (chapter, explored) = chapter_of.get(&s.id).copied().unwrap_or_default();
            stories.insert(
                s.id,
                Story {
                    id: s.id,
                    chapter,
                    explored,
                    pre: s.pre_story_unlock,
                    level: s.lv_unlock,
                    from: s.time_unlock.as_deref().and_then(|t| parse_time(t, tz)),
                    quest: s.quest_id,
                    reward: s.reward,
                },
            );
        }
        Ok(Self {
            quests,
            groups,
            conditions,
            stories,
            story_of_group,
        })
    }

    pub fn quest(&self, id: u32) -> Option<&QuestCfg> {
        self.quests.get(&id)
    }

    /// The quest after this one in its group.
    pub fn next_in_group(&self, id: u32) -> Option<u32> {
        let g = self.groups.get(&self.quests.get(&id)?.group)?;
        let i = g.iter().position(|q| *q == id)?;
        g.get(i + 1).copied()
    }

    /// The story whose first quest this is.
    pub fn story_starting(&self, quest_id: u32) -> Option<&Story> {
        let q = self.quests.get(&quest_id)?;
        let s = self.stories.get(self.story_of_group.get(&q.group)?)?;
        (s.quest == quest_id).then_some(s)
    }
}

/// The Achieve rows (conditions) with these ids.
pub fn load_conditions(dir: &Path, ids: &HashSet<u32>) -> Result<HashMap<u32, Condition>> {
    Ok(rows::<AchieveRow>(dir, "Achieve.json", "Achieve")?
        .into_iter()
        .filter(|a| ids.contains(&a.id))
        .map(|a| {
            (
                a.id,
                Condition {
                    id: a.id,
                    kind: a.new_achieve_condition,
                    params: a.param,
                    count: a.count_param.max(1),
                },
            )
        })
        .collect())
}
