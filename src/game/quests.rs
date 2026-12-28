//! Quests: their progress, rewards and the story.
//!
//! What a player does is an `Event` (`on`); every quest in progress with a condition it meets
//! moves on. A quest whose conditions are all met is Completed, or at once Finished and
//! rewarded if it is an immediate-reward one, and then its group's next quest starts. The
//! changed quests go out as one QuestNotice after the reply (after the bag's PackNotice).
//!
//!   NpcTalkReq{id, talkType}       -> OK; a talk (Npc: a quest talk names its condition) or
//!                                     a mechanism used (Mechanism: its id).
//!   AcceptQuestReq{questId}        -> the quest started (AcceptQuestRsp.quest, no notice), if
//!                                     it starts its group and, for a story, the story before
//!                                     it is done, the level is reached and its chapter's
//!                                     field explored enough. Refused: a quest taken and not
//!                                     finished Already_Accept_Quest; the story before not
//!                                     done PreStory_Not_Finish, or PreChapter_Not_Finish
//!                                     when it ends the chapter before; too little explored
//!                                     Map_Completeness_Not_Enough; else BAD_REQ.
//!   ClaimQuestRewardReq{questId}   -> a Completed quest Finished, its rewards given
//!                                     (ClaimQuestRewardRsp.items), its group's next one
//!                                     started.  Quest_Not_Finish before that; CFG_NOT_FOUND
//!                                     for immediate-reward quests.
//!   ClaimQuestRewardReq{storyId}   -> a finished story's reward (Story.Reward), once: the
//!                                     client claims it by the story id (a new player's sent
//!                                     {1000001, main} after story 1's last quest).  Kept in
//!                                     the chapter's rewardedStoryIds, which main data lists;
//!                                     the reply has the items and the story's last quest (the
//!                                     client reads it first:
//!                                     QuestSystem.OnReceiveQuestReward).
//!                                     Quest_Not_Finish before the story is done;
//!                                     AlreadyGotReward once claimed.
//!
//! A quest is done once all conditions of any one of its condition sets are met (as the client
//! reckons; gamedata::quests). Quests left in progress with a set already met (saved before
//! that rule) are settled when the main data has gone out.
//!
//! Field flags (a quest mission's spawn, a marker: gamedata::quests::Flag) are open while their
//! condition is in progress. SceneData.flagIds lists a field's open ones, and after the main
//! data one FlagUnlockAddNotice goes out per open flag. When a request's quest changes open or
//! close some, one FlagUnlockAddNotice / FlagUnLockRemoveNotice per flag follows the
//! QuestNotice (a finished mission's flag removal goes just before the mission's reply).
//!
//! A field's scenic spots' flags are always listed (gamedata::scenic; the Garden's: 10001-10004).
//!
//! Events from inside a quest's finish or a bag change (items gained and spent, a quest
//! finished) wait in `Changes` and are counted after the request (`holding`), so counting never
//! runs inside another count. What counts: a chat expression for Emotion, every gold gain
//! (chests, quest claims, the keychain) for GetItem gold, a side quest's claim for "Complete the
//! Event in" its field (QuestResource's scene), an outfit preset change for WearingFashion.
//!
//! Event quests (game::activity_quests, game::battle_pass) are quests too: questId 0, their
//! event's activityId and one condition (an achievement). They are kept by that condition
//! (record kind EVENT) and counted as any quest's. Conditions on what the player has
//! (characters' levels and stars, the team's size, a quest finished, items held, a field
//! explored) are read once a request's changes are in (`state`); a request that changes those
//! without a bag or quest change says so (`Changes::state_changed`).
//!
//! The Side Jobs (DailyQuest) are game::side_jobs'.
//!
//! Not built: condition kinds not in `COUNTED`.

use std::collections::BTreeSet;

use super::stamina::{ENERGY, VITALITY};
use super::{
    Ctx, HandlerResult, PlayerState, abyss, explore, gates, inventory, life, refuse, rolls,
    side_jobs,
};
use crate::ensure;
use crate::gamedata::items::story_gift;
use crate::gamedata::quests::{Condition, Flag, QuestCfg, Story, kind};
use crate::gamedata::{GOLD, GameData};
use crate::log;
use crate::log::unix_ms;
use crate::proto::pb::{ECollectionType, EGatherType as Tool, EMissionType, LifeType};
use crate::proto::{Status, pb};
use crate::store::System;

/// Mail template "Memories of Explorations" (Mail.json 14, StringMail 14: from Fey).
const STORY_GIFT_MAIL: u32 = 14;

/// Feature unlock items no table grants, given with a story quest's first finish: these five
/// come with quest 100094, alongside Daily Events (100000031, its reward), before the later
/// stories' (Side Job, quest 101132).
const UNLOCKS_WITH_QUEST: &[(u32, &[u32])] = &[(
    100_094,
    &[
        100_000_043, // Game Hall (TeamGamePlayer)
        100_000_044, // Photo Wall (PhotoShare)
        100_000_045, // Wishing Tree (BlessingTree)
        100_000_046, // Daily Quests (DailyTask: the Wishing Tree's)
        100_000_047, // Plaza Outfit Save (SquarePreset)
    ],
)];

/// Quests of past events that hold a field's door shut until they are done: done for everyone
/// (open_doors).
const DOOR_QUESTS: &[u32] = &[
    910_112, // Christmas: the door by the Fantasy Castle in the Snowdome (map 1001)
];

/// Kinds of quest records (migration 10).
const QUEST: i64 = 0;
const LOOSE: i64 = 1;
const CHAPTER: i64 = 2;
const BONUS: i64 = 3;
/// An event's quest (game::activity_quests), by its one condition: a quest with questId 0, the
/// event's activityId and that condition.
const EVENT: i64 = 4;

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;
const SIDE_QUEST: i32 = pb::EQuestType::SideQuest as i32;
const DELEGATE_QUEST: i32 = pb::EQuestType::DelegateQuest as i32;
const WISH_TASK: i32 = pb::EQuestType::RandomEventQuest as i32;
const SIDE_JOB: i32 = pb::EQuestType::DailyQuest as i32;

/// Condition kinds whose Param names a field: "in <field>".
const IN_FIELD: &[u32] = &[kind::OPEN_BOX, kind::FINISH_ENCOUNTER, kind::SIDE_QUEST_IN];

/// Something the player did that quest conditions may count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A monster killed (MonsterDeadReq).
    Kill(u32),
    /// A field mission (flag battle) finished.
    Mission(u32),
    /// A field encounter won, in this scene.
    Encounter { id: u32, scene: u32 },
    /// A dungeon cleared: its id and EMissionType.
    Dungeon { id: u32, mission: u32 },
    /// A talk with an NPC (NpcTalkReq, Npc): the id the client names (for a quest talk, the
    /// condition's).
    Talk(u32),
    /// A mechanism used (NpcTalkReq, Mechanism): its id (a quest's resource id).
    Mechanism(u32),
    /// A scene entered.
    Scene(u32),
    /// Recruitment pulls made.
    Gacha(u32),
    /// A poster's stars raised.
    PosterStarUp,
    /// An area unlocked, in this scene.
    AreaUnlock(u32),
    /// A field chest opened (TreasureBoxOpenReq; not a battle's drop, nor reopened before its
    /// pickup), in this scene.
    Chest(u32),
    /// A field challenge run finished (repeats too), in this scene.
    Challenge(u32),
    /// A world puzzle won (repeats too).
    Puzzle,
    /// A collectible found for the first time: its ECollectionType and itself (CollectingReq).
    Collect { kind: u32, item: u32 },
    /// Something gathered with this EGatherType's tool (GatherReq).
    Gather { tool: u32, item: u32, n: u32 },
    /// A scenic spot discovered (a ScenicSpot flag finished the first time).
    Scenic,
    /// A side quest (EQuestType SideQuest) finished the first time.
    SideQuest,
    /// An outfit dyed (a dye result kept or dropped).
    Dye,
    /// A food eaten (ItemUseReq).
    EatFood(u32),
    /// A recipe made successfully (cooking, making, handicraft, sewing): its LifeType, the
    /// item made.
    Made(LifeType, u32),
    /// A dish cooked in vain.
    CookingFailed,
    /// A fish caught (FishingResultNotice).
    Fished(u32),
    /// A request's bag and quest changes are in: what the player holds is checked.
    Holding,
    /// This scene's exploration count rose (game::explore).
    Explored(u32),
    /// Items gained (counted after the request).
    Gained { item: u32, n: u32 },
    /// Items spent (counted after the request).
    Spent { item: u32, n: u32 },
    /// A quest finished: its EQuestType, its field (counted after the request).
    Finished { kind: i32, scene: Option<u32> },
    /// A chat expression sent (a sticker or an emoji).
    Emoji,
    /// Another player's plaza liked.
    PlazaLiked,
    /// A friendship made by this player's request (an application accepted, or answered by
    /// applying back).
    FriendMade,
    /// A piece of furniture placed.
    FurniturePlaced,
    /// An outfit put on (an outfit preset changed).
    OutfitWorn,
    /// An interaction item's action used.
    InteractionItem,
    /// A character's level cap broken.
    LevelBreak,
    /// The player's level rose (counted after the request).
    LevelUp,
    /// A character fell in battle.
    Fell,
    /// A character skill levelled up: an ultimate or an ordinary one.
    SkillUp { ultimate: bool },
    /// A crystal ability levelled up.
    AbilityUp,
    /// An area terminal upgraded.
    AreaLevelUp,
    /// A life skill levelled up.
    LifeSkillUp,
    /// Equipment put on.
    Equipped(Gear),
    /// A weapon or armor piece strengthened one level.
    Strengthened(Gear),
    /// Weapons or armor pieces dismantled: how many.
    Dismantled(Gear, u32),
    /// The team's captain (its first character) changed.
    CaptainSwitched,
    /// A character's look of this EPlayerAppearanceType changed (the umbrella, a tool).
    LookChanged(u32),
    /// The player card's look changed (wallpaper, badge, avatar frame, pendant).
    CardChanged,
    /// Stamina (VITALITY) or energy (ENERGY) restored, by a potion or a purchase.
    Restored(u32),
    /// A shop purchase, paid with this item.
    Bought(u32),
    /// Switched to another channel of the same field.
    ChannelSwitched,
    /// An Astral Atlas box bought.
    AtlasBox,
    /// An emote action used.
    Action(u32),
    /// The first login of a game day (or online across its start).
    LoginDay,
}

/// What equipment an `Event::Equipped` put on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gear {
    /// A weapon changed for another.
    Weapon,
    Armor,
    Poster,
}

/// The condition kinds `on` counts: a quest needing any other can't be done yet (the daily
/// wishing tasks are drawn only from those it can).
const COUNTED: &[u32] = &[
    kind::KILL_MONSTER,
    kind::GET_ITEM,
    kind::OPEN_BOX,
    kind::FINISH_MISSION,
    kind::FINISH_ENCOUNTER,
    kind::DUNGEON_PASS,
    kind::TALK,
    kind::COOKING_NUM_OF,
    kind::COOKING_SUCCESS,
    kind::FISHING_SUCCESS,
    kind::FISHING_CATCHES_OF,
    kind::QUEST_TALK,
    kind::GACHA,
    kind::GO_SOME_SCENE,
    kind::MECHANISM,
    kind::AREA_UNLOCK_NUM,
    kind::ITEM_NUM,
    kind::FINISH_THE_ENCOUNTER,
    kind::HANDICRAFT_PROCESS,
    kind::MAKE_PROCESS,
    kind::SPIN_PROCESS,
    kind::HANDICRAFT_NUM_OF,
    kind::MAKE_NUM_OF,
    kind::SPIN_NUM_OF,
    kind::GLOVES_GAINS,
    kind::AXE_GAINS,
    kind::HAMMER_GAINS,
    kind::NET_GAINS,
    kind::BOTTLE_GAINS,
    kind::PICK_GAINS,
    kind::EMOTION,
    kind::EAT_FOOD,
    kind::USE_VITALITY,
    kind::USE_ENERGY,
    kind::USE_GOLD,
    kind::KILL_MONSTER_NUM,
    kind::SIDE_QUEST_IN,
    kind::SCENE_EXPLORE,
    kind::OPEN_ANY_BOX,
    kind::WEARING_FASHION,
    kind::PLACING_FURNITURE,
    kind::FASHION_STAIN_NUM,
    kind::USE_INTERACTIVE_ITEM,
    kind::COOKING_NUM,
    kind::GARDEN_LIKE,
    kind::ADD_FRIEND,
    kind::HANDICRAFT_SUCCESS,
    kind::MAKE_SUCCESS,
    kind::SPIN_SUCCESS,
    kind::GLOVES_GATHER,
    kind::AXE_GATHER,
    kind::HAMMER_GATHER,
    kind::NET_GATHER,
    kind::BOTTLE_GATHER,
    kind::PICK_GATHER,
    kind::CATCH_THE_SEA,
    kind::LOGIN_DAYS,
    kind::SIDE_JOBS,
    kind::WISH_TASKS,
    kind::CHARACTER_LEVELS,
    kind::EXPLORE_GATHER,
    kind::ANY_ENCOUNTER,
    kind::FINISH_DUNGEON,
    kind::FINISH_RESOURCE_DUNGEON,
    kind::CHARACTER_STARS,
    kind::WEARING_EQUIP,
    kind::ATLAS_BOX,
    kind::ACTION,
    kind::SWITCH_CAPTAIN,
    kind::CHARACTER_BREAK,
    kind::TEAM_SIZE,
    kind::COMPLETE_QUEST,
    kind::ABILITY_UP,
    kind::AREA_ACTIVATED,
    kind::AREA_UPGRADED,
    kind::TELEPORT_POINT,
    kind::SCENIC_SPOT,
    kind::CARD_LOOK,
    kind::APPEARANCE_TYPE,
    kind::CHANGE_WEAPON,
    kind::RESTORE_VITALITY,
    kind::RESTORE_ENERGY,
    kind::BUY_WITH,
    kind::COMMISSION_REWARD,
    kind::WEAR_POSTER,
    kind::POSTER_STAR_UP,
    kind::STRENGTHEN_EQUIP,
    kind::STRENGTHEN_WEAPON,
    kind::STRENGTHEN_ARMOR,
    kind::DISMANTLE,
    kind::DISMANTLE_WEAPON,
    kind::DISMANTLE_ARMOR,
    kind::COOKING_FAILED,
    kind::CHARACTER_FELL,
    kind::CHANGE_CHANNEL,
    kind::SKILL_UP,
    kind::ULTIMATE_UP,
    kind::LIFE_SKILL_UP,
    kind::SIDE_QUEST_DONE,
];

/// Whether every condition of a quest is of a kind the server counts.
pub fn doable(data: &GameData, quest: u32) -> bool {
    data.quests.quest(quest).is_some_and(|q| {
        (q.conditions.iter())
            .all(|c| (data.quests.conditions.get(c)).is_some_and(|c| COUNTED.contains(&c.kind)))
    })
}

/// Whether a quest drawn for this player can be done by them: they have been to any field its
/// conditions name, and have Side Jobs if it asks for one.
pub fn in_reach(ctx: &Ctx, quest: u32) -> bool {
    let data = ctx.data();
    (data.quests.quest(quest).into_iter())
        .flat_map(|q| &q.conditions)
        .filter_map(|c| data.quests.conditions.get(c))
        .all(|c| match c.params.first() {
            Some(&scene) if IN_FIELD.contains(&c.kind) => ctx.player.scene(scene).is_some(),
            _ => c.kind != kind::SIDE_JOBS || side_jobs::unlocked(ctx),
        })
}

/// The EGatherType a ...Gains kind counts.
fn gains_tool(kind: u32) -> Option<u32> {
    let t = match kind {
        kind::GLOVES_GAINS => Tool::CollectionGloves,
        kind::AXE_GAINS => Tool::LoggingAxe,
        kind::HAMMER_GAINS => Tool::MiningHammer,
        kind::NET_GAINS => Tool::InsectNet,
        kind::BOTTLE_GAINS => Tool::WaterBottle,
        kind::PICK_GAINS => Tool::Pick,
        _ => return None,
    };
    Some(t as u32)
}

/// The EGatherType a ...Gather kind counts the gathers of.
fn gathers_with(kind: u32) -> Option<u32> {
    let t = match kind {
        kind::GLOVES_GATHER => Tool::CollectionGloves,
        kind::AXE_GATHER => Tool::LoggingAxe,
        kind::HAMMER_GATHER => Tool::MiningHammer,
        kind::NET_GATHER => Tool::InsectNet,
        kind::BOTTLE_GATHER => Tool::WaterBottle,
        kind::PICK_GATHER | kind::CATCH_THE_SEA => Tool::Pick,
        _ => return None,
    };
    Some(t as u32)
}

/// How far an event moves a condition, if at all.
pub(super) fn step(c: &Condition, ev: Event) -> u32 {
    let first = c.params.first().copied();
    let is = |id: u32| first.is_none_or(|p| p == id);
    // What an amount moves: n of the item named (or any, without a Param).
    let amount = |item: u32, n: u32| if is(item) { n } else { 0 };
    let hit = match (c.kind, ev) {
        (kind::KILL_MONSTER, Event::Kill(m)) => is(m),
        (kind::KILL_MONSTER_NUM, Event::Kill(_)) => true,
        (kind::FINISH_MISSION, Event::Mission(b)) => is(b),
        // [scene] (every FinishEncounter condition, the daily tasks': "Win the Encounter in").
        (kind::FINISH_ENCOUNTER, Event::Encounter { scene, .. }) => is(scene),
        (kind::FINISH_THE_ENCOUNTER, Event::Encounter { id, .. }) => is(id),
        (kind::OPEN_BOX, Event::Chest(scene)) => is(scene),
        (kind::OPEN_ANY_BOX, Event::Chest(_)) => true,
        (kind::GET_ITEM, Event::Gained { item, n }) => return amount(item, n),
        // "Find and bring back": a collectible is never in the bag.
        (kind::GET_ITEM, Event::Collect { item, .. }) => c.params == [item],
        (kind::USE_VITALITY, Event::Spent { item: VITALITY, n })
        | (kind::USE_ENERGY, Event::Spent { item: ENERGY, n })
        | (kind::USE_GOLD, Event::Spent { item: GOLD, n }) => return n,
        // [scene]: a side quest's claim counts for its QuestResource's scene (303041, in
        // scene 3, for "Complete the Event in Garden·Night").
        (
            kind::SIDE_QUEST_IN,
            Event::Finished {
                kind: SIDE_QUEST,
                scene: Some(s),
            },
        ) => is(s),
        (kind::EMOTION, Event::Emoji) => true,
        (kind::GARDEN_LIKE, Event::PlazaLiked) => true,
        (kind::ADD_FRIEND, Event::FriendMade) => true,
        (kind::PLACING_FURNITURE, Event::FurniturePlaced) => true,
        (kind::WEARING_FASHION, Event::OutfitWorn) => true,
        (kind::USE_INTERACTIVE_ITEM, Event::InteractionItem) => true,
        (kind::FISHING_SUCCESS, Event::Fished(_)) => true,
        (kind::COOKING_SUCCESS, Event::Made(LifeType::Cooking, _))
        | (kind::HANDICRAFT_PROCESS, Event::Made(LifeType::Handicraft, _))
        | (kind::MAKE_PROCESS, Event::Made(LifeType::Making, _))
        | (kind::SPIN_PROCESS, Event::Made(LifeType::Sewing, _)) => true,
        (kind::COOKING_FAILED, Event::CookingFailed) => true,
        (kind::CHARACTER_FELL, Event::Fell) => true,
        (kind::DUNGEON_PASS, Event::Dungeon { id, .. }) => is(id),
        (kind::TALK, Event::Talk(t)) => is(t),
        // [npc, dialog]: the client reports the finished dialog as an Npc talk naming the
        // condition itself, not the dialog (a new player's talks to Zoe, quest 100011:
        // NpcTalkReq{11000111, Npc} each time; its Mechanism 1000111 is the scene's trigger).
        (kind::QUEST_TALK, Event::Talk(t)) => t == c.id,
        (kind::MECHANISM, Event::Mechanism(m)) => is(m),
        (kind::GO_SOME_SCENE, Event::Scene(s)) => is(s),
        (kind::GACHA, Event::Gacha(n)) => return n,
        // [scene]: Param holds the scene as ItemNum's holds the item; CountParam the areas.
        (kind::AREA_UNLOCK_NUM, Event::AreaUnlock(s)) => is(s),
        (kind::FASHION_STAIN_NUM, Event::Dye) => true,
        (kind::EAT_FOOD, Event::EatFood(f)) => is(f),
        // No Param (story 100086 "cook once"): a dish made counts.
        (kind::COOKING_NUM, Event::Made(LifeType::Cooking, _)) => true,
        // Part-time jobs (delegations, 401xxx): [item] made, caught or gathered.
        (kind::COOKING_NUM_OF, Event::Made(LifeType::Cooking, i))
        | (kind::MAKE_NUM_OF, Event::Made(LifeType::Making, i))
        | (kind::HANDICRAFT_NUM_OF, Event::Made(LifeType::Handicraft, i))
        | (kind::SPIN_NUM_OF, Event::Made(LifeType::Sewing, i)) => is(i),
        // [item]: that fish only (job 401401 [5022001]).
        (kind::FISHING_CATCHES_OF, Event::Fished(f)) => is(f),
        // [item] gained with the kind's tool: counts what was gained.
        (
            kind::GLOVES_GAINS
            | kind::AXE_GAINS
            | kind::HAMMER_GAINS
            | kind::NET_GAINS
            | kind::BOTTLE_GAINS
            | kind::PICK_GAINS,
            Event::Gather { tool, item, n },
        ) => {
            return if gains_tool(c.kind) == Some(tool) && is(item) {
                n
            } else {
                0
            };
        }
        (kind::HANDICRAFT_SUCCESS, Event::Made(LifeType::Handicraft, _))
        | (kind::MAKE_SUCCESS, Event::Made(LifeType::Making, _))
        | (kind::SPIN_SUCCESS, Event::Made(LifeType::Sewing, _)) => true,
        // A gather with the kind's tool, not what it gave.
        (
            kind::GLOVES_GATHER
            | kind::AXE_GATHER
            | kind::HAMMER_GATHER
            | kind::NET_GATHER
            | kind::BOTTLE_GATHER
            | kind::PICK_GATHER
            | kind::CATCH_THE_SEA,
            Event::Gather { tool, .. },
        ) => gathers_with(c.kind) == Some(tool),
        (kind::LOGIN_DAYS, Event::LoginDay) => true,
        (kind::SIDE_JOBS, Event::Finished { kind: SIDE_JOB, .. }) => true,
        (
            kind::WISH_TASKS,
            Event::Finished {
                kind: WISH_TASK, ..
            },
        ) => true,
        (kind::EXPLORE_GATHER, Event::Gather { .. }) => true,
        (kind::ANY_ENCOUNTER, Event::Encounter { .. }) => true,
        (kind::ANY_PUZZLE, Event::Puzzle) => true,
        // "Clear any stage" (the pass), "Find and clear a Challenge Instance" (the seven days).
        (kind::FINISH_DUNGEON, Event::Dungeon { .. }) => true,
        (kind::FINISH_RESOURCE_DUNGEON, Event::Dungeon { mission, .. }) => {
            mission == EMissionType::ResourceDungeon as u32
        }
        (kind::WEARING_EQUIP, Event::Equipped(Gear::Armor))
        | (kind::CHANGE_WEAPON, Event::Equipped(Gear::Weapon))
        | (kind::WEAR_POSTER, Event::Equipped(Gear::Poster)) => true,
        // A weapon strengthened moves both "Ascend Weapon" and "Enhance Equipment".
        (kind::STRENGTHEN_EQUIP, Event::Strengthened(_))
        | (kind::STRENGTHEN_WEAPON, Event::Strengthened(Gear::Weapon))
        | (kind::STRENGTHEN_ARMOR, Event::Strengthened(Gear::Armor)) => true,
        (kind::DISMANTLE, Event::Dismantled(_, n))
        | (kind::DISMANTLE_WEAPON, Event::Dismantled(Gear::Weapon, n))
        | (kind::DISMANTLE_ARMOR, Event::Dismantled(Gear::Armor, n)) => return n,
        (kind::ATLAS_BOX, Event::AtlasBox) => true,
        (kind::POSTER_STAR_UP, Event::PosterStarUp) => true,
        (kind::ACTION, Event::Action(a)) => is(a),
        (kind::SWITCH_CAPTAIN, Event::CaptainSwitched) => true,
        (kind::CHARACTER_BREAK, Event::LevelBreak) => true,
        (kind::ABILITY_UP, Event::AbilityUp) => true,
        (kind::AREA_ACTIVATED, Event::AreaUnlock(_)) => true,
        (kind::AREA_UPGRADED, Event::AreaLevelUp) => true,
        (kind::TELEPORT_POINT, Event::Collect { kind, .. }) => {
            kind == ECollectionType::CollectPortal as u32
        }
        (kind::SCENIC_SPOT, Event::Scenic) => true,
        (kind::CARD_LOOK, Event::CardChanged) => true,
        (kind::APPEARANCE_TYPE, Event::LookChanged(t)) => is(t),
        (kind::RESTORE_VITALITY, Event::Restored(VITALITY))
        | (kind::RESTORE_ENERGY, Event::Restored(ENERGY)) => true,
        (kind::BUY_WITH, Event::Bought(currency)) => is(currency),
        (
            kind::COMMISSION_REWARD,
            Event::Finished {
                kind: DELEGATE_QUEST,
                ..
            },
        ) => true,
        (kind::CHANGE_CHANNEL, Event::ChannelSwitched) => true,
        (kind::SKILL_UP, Event::SkillUp { ultimate }) => !ultimate,
        (kind::ULTIMATE_UP, Event::SkillUp { ultimate }) => ultimate,
        (kind::LIFE_SKILL_UP, Event::LifeSkillUp) => true,
        (
            kind::SIDE_QUEST_DONE,
            Event::Finished {
                kind: SIDE_QUEST, ..
            },
        ) => true,
        _ => false,
    };
    u32::from(hit)
}

/// The quests a request changed (by record kind and id), sent as one QuestNotice after the
/// reply, the events waiting to be counted after it, and changed quests kept elsewhere.
#[derive(Debug, Default)]
pub struct Changes(BTreeSet<(i64, u32)>, Vec<Event>, Vec<pb::Quest>);

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.is_empty() && self.2.is_empty()
    }

    /// Tell of a quest kept outside the quest records (a life skill's level quest) in the same
    /// QuestNotice.
    pub fn tell_also(&mut self, q: pb::Quest) {
        self.2.push(q);
    }

    /// Count this after the request (`holding`).
    pub fn later(&mut self, ev: Event) {
        self.1.push(ev);
    }

    /// Something that conditions on the player's state read has changed (the team, a character's
    /// level or stars): checked after the request.
    pub fn state_changed(&mut self) {
        self.1.push(Event::Holding);
    }
}

pub fn quest(p: &PlayerState, id: u32) -> Option<pb::Quest> {
    p.record(System::Quests, QUEST, id.into())
}

/// An event's quest: the one whose condition is `achieve`.
pub fn event_quest(p: &PlayerState, achieve: u32) -> Option<pb::Quest> {
    p.record(System::Quests, EVENT, achieve.into())
}

/// Where a quest is kept: an event's by its condition, any other by its id.
fn key(q: &pb::Quest) -> (i64, u32) {
    match (q.activity_id, q.conditions.first()) {
        (0, _) | (_, None) => (QUEST, q.quest_id),
        (_, Some(c)) => (EVENT, c.condition_id),
    }
}

pub fn put(ctx: &mut Ctx, q: &pb::Quest) {
    let (kind, id) = key(q);
    ctx.player
        .put_record(System::Quests, kind, id.into(), q, &mut ctx.uow);
    ctx.quests.0.insert((kind, id));
}

/// Keeps a quest without listing it in the request's QuestNotice (a change the server sends
/// no notice of).
pub fn put_quietly(ctx: &mut Ctx, q: &pb::Quest) {
    put(ctx, q);
    ctx.quests.0.remove(&key(q));
}

/// A condition of any quest: a quest's own, or an event quest's.
fn condition(data: &GameData, id: u32) -> Option<&Condition> {
    (data.quests.conditions.get(&id))
        .or_else(|| data.activity_quests.conditions.get(&id))
        .or_else(|| data.battle_passes.conditions.get(&id))
}

/// The count of a condition on the player's state rather than on events, if it is one.
fn state(ctx: &Ctx, cond: &Condition) -> Option<u32> {
    let first = cond.params.first().copied().unwrap_or(0);
    let n = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let p = &ctx.player;
    Some(match cond.kind {
        // ItemNum [item]: how many the player holds.
        kind::ITEM_NUM => u32::try_from(p.count(first)).unwrap_or(u32::MAX),
        // [level] / [star]: the characters that far.
        kind::CHARACTER_LEVELS => n(p.characters.iter().filter(|c| c.level >= first).count()),
        kind::CHARACTER_STARS => n(p.characters.iter().filter(|c| c.star >= first).count()),
        kind::TEAM_SIZE => n(p.row.team.iter().filter(|&&c| c != 0).count()),
        kind::COMPLETE_QUEST => u32::from(quest(p, first).is_some_and(|q| q.complete_count > 0)),
        _ => return super::watch_step::count(p, cond),
    })
}

/// A quest as it starts: in progress, every condition at 0.
fn fresh(cfg: &QuestCfg, done_before: u32) -> pb::Quest {
    pb::Quest {
        quest_id: cfg.id,
        conditions: cfg
            .conditions
            .iter()
            .map(|c| pb::Condition {
                condition_id: *c,
                progress: 0,
                status: IN_PROGRESS,
            })
            .collect(),
        status: IN_PROGRESS,
        complete_count: done_before,
        bonus_times: 1,
        activity_id: 0,
    }
}

/// The side quests of a field the player finished.
pub(super) fn side_quests_in(ctx: &Ctx, scene: u32) -> usize {
    let there = |q: &pb::Quest| {
        let cfg = ctx.data().quests.quest(q.quest_id);
        cfg.is_some_and(|c| c.kind == SIDE_QUEST && c.scene == Some(scene))
    };
    let quests = ctx.player.records::<pb::Quest>(System::Quests, QUEST);
    (quests.iter())
        .filter(|q| q.complete_count > 0 && there(q))
        .count()
}

/// Count an event for every quest in progress, for the Astral Atlas's goals and for the
/// achievement book's; returns whether any quest moved.
pub fn on(ctx: &mut Ctx, ev: Event) -> bool {
    super::atlas::count(ctx, ev);
    super::achieve::count(ctx, ev);
    super::play_rewards::count(ctx, ev);
    let mut any = false;
    for mut q in active(ctx.player) {
        let mut moved = false;
        for c in q.conditions.iter_mut().filter(|c| c.status == IN_PROGRESS) {
            let Some(cond) = condition(ctx.data(), c.condition_id) else {
                continue;
            };
            // A state, not a count of events: checked once a request's changes are in.
            let held = match ev {
                Event::Holding => state(ctx, cond),
                _ => None,
            };
            let progress = match (cond.kind, ev) {
                _ if held.is_some() => held.unwrap_or(0),
                // SceneExplore [scene]: the share explored now (a state, as ItemNum: also met
                // when the quest starts or at login with the scene already explored that far).
                (kind::SCENE_EXPLORE, Event::Holding | Event::Explored(_)) => {
                    match (cond.params.first(), ev) {
                        (Some(&s), Event::Explored(e)) if s != e => 0,
                        (Some(&s), _) => explore::ratio(ctx.data(), ctx.player, s),
                        (None, _) => 0,
                    }
                }
                _ => c.progress + step(cond, ev),
            };
            if progress > c.progress {
                c.progress = progress.min(cond.count);
                if c.progress >= cond.count {
                    c.status = COMPLETED;
                }
                moved = true;
            }
        }
        if !moved {
            continue;
        }
        any = true;
        if done(ctx.data(), &q) {
            complete(ctx, q);
        } else {
            put(ctx, &q);
        }
    }
    any
}

fn active(p: &PlayerState) -> Vec<pb::Quest> {
    let quests = p.records::<pb::Quest>(System::Quests, QUEST);
    (quests.into_iter())
        .chain(p.records::<pb::Quest>(System::Quests, EVENT))
        .filter(|q| q.status == IN_PROGRESS)
        .collect()
}

fn met(q: &pb::Quest, condition: u32) -> bool {
    q.conditions
        .iter()
        .any(|c| c.condition_id == condition && c.status != IN_PROGRESS)
}

/// Whether a quest's conditions are met: all of any one set.
fn done(data: &GameData, q: &pb::Quest) -> bool {
    match data.quests.quest(q.quest_id).filter(|c| !c.sets.is_empty()) {
        Some(cfg) => (cfg.sets.iter()).any(|s| s.conditions.iter().all(|&c| met(q, c))),
        None => q.conditions.iter().all(|c| c.status != IN_PROGRESS),
    }
}

/// At login, before main data: grants the unlocks that a quest finished earlier should have
/// given and the player lacks (they finished it before the quest came with them).
pub fn owed_unlocks(ctx: &mut Ctx) -> HandlerResult {
    let owed: Vec<(u32, i64)> = (UNLOCKS_WITH_QUEST.iter())
        .filter(|(id, _)| quest(ctx.player, *id).is_some_and(|q| q.complete_count > 0))
        .flat_map(|(_, items)| items.iter())
        .filter(|item| ctx.player.count(**item) == 0)
        .map(|item| (*item, 1))
        .collect();
    if owed.is_empty() {
        return Ok(());
    }
    log!(
        ctx.shared.log,
        "unlocks-owed",
        player = ctx.player.id(),
        items = format!("{owed:?}")
    );
    inventory::grant(ctx, &owed).map(|_| ())
}

/// At login, before main data: DOOR_QUESTS are done, without a reward. Main data lists them, so
/// no notice follows.
pub fn open_doors(ctx: &mut Ctx) {
    for &id in DOOR_QUESTS {
        if quest(ctx.player, id).is_some_and(|q| q.status == FINISH) {
            continue;
        }
        let Some(cfg) = ctx.data().quests.quest(id).cloned() else {
            continue;
        };
        let mut q = fresh(&cfg, 1);
        q.status = FINISH;
        for c in &mut q.conditions {
            (c.progress, c.status) = (1, FINISH);
        }
        put_quietly(ctx, &q);
    }
}

/// Complete the quests in progress whose conditions are already met.
pub fn settle(ctx: &mut Ctx) {
    for q in active(ctx.player) {
        if done(ctx.data(), &q) {
            complete(ctx, q);
        }
    }
}

/// After a request whose bag or quests changed, before its notices: the events waiting, then
/// conditions on what the player holds, again while they move quests on (a finished quest can
/// start one already met, or give items another counts).
pub fn holding(ctx: &mut Ctx) {
    loop {
        let waiting = std::mem::take(&mut ctx.quests.1);
        if waiting.is_empty() {
            if !on(ctx, Event::Holding) && ctx.quests.1.is_empty() {
                break;
            }
            continue;
        }
        for ev in waiting {
            on(ctx, ev);
        }
    }
}

/// All conditions met: Completed, or Finished at once for an immediate-reward quest.
fn complete(ctx: &mut Ctx, mut q: pb::Quest) {
    let immediate = ctx
        .data()
        .quests
        .quest(q.quest_id)
        .is_some_and(|c| c.immediate);
    if immediate {
        finish(ctx, &mut q);
    } else {
        q.status = COMPLETED;
        put(ctx, &q);
    }
}

/// Finish a quest: rewarded as many times over as its bonus says (the first time also its first
/// reward, once), then its group's next quest starts. Returns the items given.
fn finish(ctx: &mut Ctx, q: &mut pb::Quest) -> Vec<pb::ItemDetail> {
    let Some(cfg) = ctx.data().quests.quest(q.quest_id).cloned() else {
        return vec![];
    };
    let mut gains = Vec::new();
    let first = (q.complete_count == 0)
        .then_some(cfg.first_reward)
        .flatten();
    let times = i64::from(q.bonus_times.max(1));
    if let Some(r) = cfg.reward {
        let reward = rolls::reward(ctx, r).into_iter();
        gains.extend(reward.map(|(item, n)| (item, n * times)));
    }
    if let Some(r) = first {
        gains.extend(rolls::reward(ctx, r));
    }
    if q.complete_count == 0 {
        let unlocks = (UNLOCKS_WITH_QUEST.iter())
            .filter(|(quest, _)| *quest == q.quest_id)
            .flat_map(|(_, items)| items.iter());
        gains.extend(unlocks.map(|item| (*item, 1)));
    }
    let (ok, skipped): (Vec<_>, Vec<_>) = gains
        .into_iter()
        .partition(|g| inventory::can_grant(ctx.data(), &[*g]).is_ok());
    if !skipped.is_empty() {
        log!(
            ctx.shared.log,
            "quest-reward-skipped",
            quest = q.quest_id,
            items = format!("{skipped:?}")
        );
    }
    let items = inventory::grant(ctx, &ok).unwrap_or_default();
    if q.complete_count == 0 && cfg.kind == pb::EQuestType::SideQuest as i32 {
        // Straight to the Atlas: on() is counting quests around this finish.
        super::atlas::count(ctx, Event::SideQuest);
    }
    q.status = FINISH;
    q.complete_count += 1;
    for c in &mut q.conditions {
        c.status = FINISH;
    }
    put(ctx, q);
    ctx.quests.later(Event::Finished {
        kind: cfg.kind,
        scene: cfg.scene,
    });
    log!(
        ctx.shared.log,
        "quest-finish",
        player = ctx.player.id(),
        quest = q.quest_id
    );
    match ctx.data().quests.next_in_group(q.quest_id) {
        Some(next) => {
            start(ctx, next);
        }
        None if q.complete_count == 1 => mail_story_gift(ctx, cfg.group),
        None => {}
    }
    items
}

/// Start a quest afresh (its earlier finishes kept).
pub fn start(ctx: &mut Ctx, id: u32) -> Option<pb::Quest> {
    start_paying(ctx, id, 1)
}

/// Start a quest that pays its reward `times` over.
pub fn start_paying(ctx: &mut Ctx, id: u32, times: u32) -> Option<pb::Quest> {
    let cfg = ctx.data().quests.quest(id)?.clone();
    let before = quest(ctx.player, id).map_or(0, |q| q.complete_count);
    let q = pb::Quest {
        bonus_times: times,
        ..fresh(&cfg, before)
    };
    put(ctx, &q);
    Some(q)
}

/// What a quest that is done but not claimed would give.
pub fn unclaimed_reward(ctx: &Ctx, id: u32) -> Vec<(u32, i64)> {
    let done = quest(ctx.player, id).is_some_and(|q| q.status == COMPLETED);
    let reward = ctx.data().quests.quest(id).and_then(|q| q.reward);
    (reward.filter(|_| done)).map_or(vec![], |r| rolls::reward(ctx, r))
}

/// End a quest left in progress or unclaimed, without its reward (a daily task at the day's
/// end: yesterday's go out as Finish at the next day's first login).
pub fn retire(ctx: &mut Ctx, id: u32) {
    let Some(mut q) = quest(ctx.player, id).filter(|q| q.status != FINISH) else {
        return;
    };
    q.status = FINISH;
    for c in &mut q.conditions {
        c.status = FINISH;
    }
    put(ctx, &q);
}

/// A story just done for the first time (its group's last quest finished): its commemorative
/// gift (gamedata::items::story_gift), if it has one, by mail: template 14 "Memories of
/// Explorations" from Fey, kept until deleted (no Day); the client lists the imprints by name.
fn mail_story_gift(ctx: &mut Ctx, group: u32) {
    let data = ctx.shared.data.clone();
    let story = data
        .quests
        .stories
        .values()
        .find(|s| data.quests.quest(s.quest).map(|c| c.group) == Some(group));
    let Some(story) = story else {
        return;
    };
    let gift = rolls::reward(ctx, story_gift(story.id));
    if gift.is_empty() {
        return;
    }
    super::mail::send_template(ctx, STORY_GIFT_MAIL, &gift, crate::log::unix_now());
}

/// Whether every quest of a story is finished.
pub fn story_done(p: &PlayerState, ctx_data: &crate::gamedata::GameData, story: u32) -> bool {
    story_last_quest(p, ctx_data, story).is_some_and(|q| q.status == FINISH)
}

/// The player's record of a story's last quest (its group's last).
fn story_last_quest(
    p: &PlayerState,
    data: &crate::gamedata::GameData,
    story: u32,
) -> Option<pb::Quest> {
    let s = data.quests.stories.get(&story)?;
    let group = data.quests.quest(s.quest)?.group;
    quest(p, *data.quests.groups.get(&group)?.last()?)
}

pub fn accept(ctx: &mut Ctx, req: pb::AcceptQuestReq) -> HandlerResult {
    // The client names a main story by its story id (1000001 after the tutorial): its quest
    // group starts with the story's QuestID; side quests come by quest id.
    log!(
        ctx.shared.log,
        "quest-accept",
        player = ctx.player.id(),
        quest = req.quest_id,
        quest_type = req.quest_type
    );
    let quests = &ctx.data().quests;
    let id = match quests.stories.get(&req.quest_id) {
        Some(s) if quests.quest(req.quest_id).is_none() => s.quest,
        _ => req.quest_id,
    };
    let Some(cfg) = ctx.data().quests.quest(id).cloned() else {
        return refuse(Status::CfgNotFound, format!("no quest {id}"));
    };
    ensure!(
        cfg.kind != SIDE_JOB,
        Status::BadReq,
        "quest {id} is a Side Job: it is drawn"
    );
    if let Some(q) = quest(ctx.player, id) {
        ensure!(
            q.status == FINISH,
            Status::AlreadyAcceptQuest,
            "quest {id} is taken"
        );
        ensure!(
            q.complete_count < cfg.limit,
            Status::BadReq,
            "quest {id} is done ({} of {})",
            q.complete_count,
            cfg.limit
        );
    }
    ensure!(
        ctx.data().quests.groups[&cfg.group].first() == Some(&id),
        Status::BadReq,
        "quest {id} does not start its group"
    );
    if let Some(story) = ctx.data().quests.story_starting(id).cloned() {
        if let Some(pre) = story.pre {
            let before = ctx.data().quests.stories.get(&pre).map(|p| p.chapter);
            let opens_chapter = story.chapter != 0 && before != Some(story.chapter);
            ensure!(
                story_done(ctx.player, ctx.data(), pre),
                if opens_chapter {
                    Status::PreChapterNotFinish
                } else {
                    Status::PreStoryNotFinish
                },
                "story {} needs story {pre} done",
                story.id
            );
        }
        ensure!(
            ctx.player.row.level >= story.level,
            Status::BadReq,
            "story {} needs level {}",
            story.id,
            story.level
        );
        ensure!(
            story.from.is_none_or(|t| unix_ms() / 1000 >= t),
            Status::BadReq,
            "story {} is not open yet",
            story.id
        );
        if let Some((scene, percent)) = story.explored {
            ensure!(
                explore::reached(ctx.data(), ctx.player, scene, percent),
                Status::MapCompletenessNotEnough,
                "story {} needs {percent}% of scene {scene} explored",
                story.id
            );
        }
    }
    let q = start(ctx, id).expect("checked above");
    ctx.quests.0.remove(&(QUEST, id)); // The reply carries it
    ctx.reply(&pb::AcceptQuestRsp {
        status: Status::Ok as i32,
        quest: Some(q),
    });
    Ok(())
}

pub fn claim(ctx: &mut Ctx, req: pb::ClaimQuestRewardReq) -> HandlerResult {
    let id = req.quest_id;
    let quests = &ctx.data().quests;
    if quests.quest(id).is_none()
        && let Some(story) = quests.stories.get(&id).cloned()
    {
        return claim_story(ctx, &story);
    }
    let immediate = ctx.data().quests.quest(id).map(|c| c.immediate);
    ensure!(
        immediate == Some(false),
        Status::CfgNotFound,
        "quest {id} has nothing to claim"
    );
    let Some(mut q) = quest(ctx.player, id).filter(|q| q.status == COMPLETED) else {
        return refuse(
            Status::QuestNotFinish,
            format!("quest {id} is not completed"),
        );
    };
    let items = finish(ctx, &mut q);
    ctx.quests.0.remove(&(QUEST, id)); // The reply carries it
    if ctx
        .data()
        .quests
        .quest(id)
        .is_some_and(|c| c.kind == SIDE_JOB)
    {
        side_jobs::claimed(ctx, &q);
    }
    ctx.reply(&pb::ClaimQuestRewardRsp {
        status: Status::Ok as i32,
        quest: Some(q),
        items,
        random_quest_bonus: Some(Default::default()),
    });
    Ok(())
}

/// A finished story's reward, once, kept in its chapter's rewardedStoryIds.
fn claim_story(ctx: &mut Ctx, story: &Story) -> HandlerResult {
    ensure!(
        story_done(ctx.player, ctx.data(), story.id),
        Status::QuestNotFinish,
        "story {} is not finished",
        story.id
    );
    let key = i64::from(story.chapter);
    let mut chapter = ctx
        .player
        .record::<pb::Chapter>(System::Quests, CHAPTER, key)
        .unwrap_or(pb::Chapter {
            chapter_id: story.chapter,
            ..Default::default()
        });
    ensure!(
        !chapter.rewarded_story_ids.contains(&story.id),
        Status::AlreadyGotReward,
        "story {} was rewarded",
        story.id
    );
    let gains = story
        .reward
        .map(|r| rolls::reward(ctx, r))
        .unwrap_or_default();
    let items = inventory::grant(ctx, &gains)?;
    chapter.rewarded_story_ids.push(story.id);
    ctx.player
        .put_record(System::Quests, CHAPTER, key, &chapter, &mut ctx.uow);
    // The client's QuestSystem.OnReceiveQuestReward reads rsp.quest first (a missing one throws
    // before the reward tips and the quest menu's refresh): the story's last quest, Finished.
    let last = story_last_quest(ctx.player, ctx.data(), story.id);
    ctx.reply(&pb::ClaimQuestRewardRsp {
        status: Status::Ok as i32,
        quest: last,
        items,
        random_quest_bonus: Some(Default::default()),
    });
    Ok(())
}

pub fn npc_talk(ctx: &mut Ctx, req: pb::NpcTalkReq) -> HandlerResult {
    log!(
        ctx.shared.log,
        "npc-talk",
        player = ctx.player.id(),
        id = req.id,
        talk_type = req.talk_type
    );
    ctx.reply(&pb::NpcTalkRsp {
        status: Status::Ok as i32,
    });
    let ev = if req.talk_type == pb::npc_talk_req::NpcTalkType::Mechanism as i32 {
        Event::Mechanism(req.id)
    } else {
        Event::Talk(req.id)
    };
    on(ctx, ev);
    Ok(())
}

/// The field flags open for a player: those of every condition in progress of a quest in
/// progress.
pub fn open_flags(p: &PlayerState, data: &GameData) -> BTreeSet<Flag> {
    let mut open = BTreeSet::new();
    for q in active(p) {
        let Some(cfg) = data.quests.quest(q.quest_id) else {
            continue;
        };
        let flags = cfg.sets.iter().flat_map(|s| &s.flags);
        open.extend(flags.filter(|(c, _)| !met(&q, *c)).map(|(_, f)| *f));
    }
    open
}

/// A field's open flags, added to its SceneData.flagIds: its scenic spots' (always open,
/// gamedata::scenic), its dungeon entrances' (gamedata::handbook; one a quest leads to once the
/// quest shows it, game::gates) and those of the quests in progress.
pub fn show_flags(p: &PlayerState, data: &GameData, scene_id: u32, flag_ids: &mut Vec<u32>) {
    let quest = open_flags(p, data)
        .into_iter()
        .filter(|f| f.scene == scene_id);
    for id in data
        .scenic
        .flags(scene_id)
        .iter()
        .copied()
        .chain((data.handbook.entrances(scene_id)).filter(|&f| gates::entrance_open(p, data, f)))
        .chain(quest.map(|f| f.id))
    {
        if !flag_ids.contains(&id) {
            flag_ids.push(id);
        }
    }
}

/// After the main data: every open flag.
pub fn announce_flags(ctx: &mut Ctx) {
    ctx.session.flags = open_flags(ctx.player, ctx.data());
    for f in ctx.session.flags.clone() {
        ctx.notify(&pb::FlagUnlockAddNotice {
            status: Status::Ok as i32,
            flag_ids: vec![f.id],
        });
    }
}

/// The flags this request's quest changes closed or opened. An entrance its quest still shows
/// once it is done stays open.
fn update_flags(ctx: &mut Ctx) {
    let now = open_flags(ctx.player, ctx.data());
    let before = std::mem::replace(&mut ctx.session.flags, now.clone());
    let closed: Vec<Flag> = (before.difference(&now))
        .filter(|f| {
            let stays = ctx.data().gates.entrances.contains_key(&f.id);
            !(stays && gates::entrance_open(ctx.player, ctx.data(), f.id))
        })
        .copied()
        .collect();
    for f in closed {
        ctx.notify(&pb::FlagUnLockRemoveNotice {
            status: Status::Ok as i32,
            flag_ids: vec![f.id],
        });
    }
    for f in now.difference(&before) {
        ctx.notify(&pb::FlagUnlockAddNotice {
            status: Status::Ok as i32,
            flag_ids: vec![f.id],
        });
    }
}

/// After the reply (and the bag's notice): the changed quests, then the flags they moved.
pub fn flush(ctx: &mut Ctx) {
    if ctx.quests.is_empty() {
        return;
    }
    let ids = std::mem::take(&mut ctx.quests.0);
    let mut quests: Vec<pb::Quest> = ids
        .into_iter()
        .filter_map(|(kind, id)| ctx.player.record(System::Quests, kind, id.into()))
        .collect();
    quests.append(&mut ctx.quests.2);
    tell(ctx, quests);
    update_flags(ctx);
}

/// Tells the player of changed quests, if there are any.
pub fn tell(ctx: &mut Ctx, quests: Vec<pb::Quest>) {
    if quests.is_empty() {
        return;
    }
    ctx.notify(&pb::QuestNotice {
        status: Status::Ok as i32,
        quests,
        daily_quest_day_bonus_info: Some(side_jobs::bonus_left(ctx)),
        random_quest_bonus_info: Some(Default::default()),
    });
}

/// Whether an imported entry says that this condition was met and rewarded.
pub fn finished_before(p: &PlayerState, condition: u32) -> bool {
    p.record::<pb::Quest>(System::Quests, LOOSE, condition.into())
        .is_some_and(|q| q.status == FINISH)
}

/// The player's quests and chapters, as PlayerMainDataRsp lists them: those kept, the abyss
/// goals and the life skills' level quests, of which an import's entries are not shown.
pub fn shown(ctx: &Ctx) -> pb::QuestDetail {
    let mut d = detail(ctx.player);
    let goals = &ctx.data().abyss.conditions;
    let life = life::level_quests(ctx.player, ctx.data());
    let made: BTreeSet<u32> = (life.iter())
        .filter_map(|q| q.conditions.first().map(|c| c.condition_id))
        .collect();
    d.quests.retain(|q| {
        !(q.conditions.first()).is_some_and(|c| {
            goals.contains_key(&c.condition_id)
                || (q.quest_id == 0 && made.contains(&c.condition_id))
        })
    });
    d.quests.extend(abyss::goals(ctx));
    d.quests.extend(life);
    d
}

/// The quests and chapters kept for a player.
pub fn detail(p: &PlayerState) -> pb::QuestDetail {
    let mut d = p
        .record::<pb::QuestDetail>(System::Quests, BONUS, 0)
        .unwrap_or_default();
    d.chapters = p.records(System::Quests, CHAPTER);
    d.quests = p.records(System::Quests, QUEST);
    // Imported quests the server keeps no other way, but not an event quest it keeps itself.
    let events: Vec<pb::Quest> = p.records(System::Quests, EVENT);
    let kept: BTreeSet<(i64, u32)> = events.iter().map(key).collect();
    d.quests.extend(
        (p.records::<pb::Quest>(System::Quests, LOOSE).into_iter())
            .filter(|q| !kept.contains(&key(q))),
    );
    d.quests.extend(events);
    d
}
