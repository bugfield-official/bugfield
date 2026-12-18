//! What a new player starts with and the naming rules (GlobalConfig):
//!   Player_Initial_Scenario_ID      the first scene: the tutorial field (100)
//!   Init_Character_IDs              the first characters (101001), the first one leads
//!   InitialReward                   the reward for first reaching the plaza (600: the first
//!                                   unlocks, among them 100000021, and the umbrella), paid as
//!                                   GamePlayReward 1003 (`FIRST_PLAZA`)
//!   InitialQuest                    the first quest (100011), which the client accepts itself
//!                                   right after asking for that reward
//! Both are the server's: the client's code names neither key. Its QuestSystem.OnSceneStart
//! calls AcceptFirstQuest, which in the plaza (9999), while the bag lacks item 100000021,
//! asks for GamePlayReward 1003 and, if quest 100011 has no state, accepts story 1000001.
//! 100000021 comes only from InitialReward, so it is paid there and not at the start (if it were
//! given at the start, the client would never take the first story by itself).
//!   Player_Name_Max_Length          the longest name (18)
//!   Player_NameChange_CostCurrency  what renaming costs ("102:10"); choosing the first name
//!                                   is free
//! And every new account's look: the first Head row needing no achievement (41101,
//! gamedata::profile), the first wallpaper item (8000) and, on every character, the first badge
//! item (5000, held). The wallpaper and badge are items the player holds, so choosing them
//! again later passes the ownership checks (game::profile, game::tools).

use super::items::Items;

/// The tutorial's fight rewards: GamePlayRewardReq rewardId -> world-level reward pool. No
/// table names them. The client asks for 1001 after the first fight (two of monster 1206)
/// and 1002 after the second (monster 1022): gold x100 and gold x1000, the tutorial's pools
/// 1503010 and 1503020 (its chests' are 15020N0), each in a box dropped after the fight
/// (GamePlayRewardRsp.dynamicTreasureBoxInfo).
const FIGHT_REWARDS: [(u32, u32); 2] = [(1001, 1_503_010), (1002, 1_503_020)];

/// The GamePlayReward the client asks for on first reaching the plaza: InitialReward.
pub const FIRST_PLAZA: u32 = 1003;

/// How a game-play reward is paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayReward {
    /// In a dropped box (a tutorial fight): its reward pool.
    Box(u32),
    /// Straight into the bag (the first plaza arrival): its reward pool.
    Bag(u32),
}

/// EBagItemTag of wallpapers and badges.
const WALLPAPER: i32 = 39;
const BADGE: i32 = 33;

#[derive(Debug, Clone, Default)]
pub struct NewPlayer {
    pub scene: u32,
    pub characters: Vec<u32>,
    pub reward: Option<u32>,
    pub quest: Option<u32>,
    pub name_max: usize,
    pub rename_cost: Option<(u32, i64)>,
    pub head: Option<u32>,
    pub wallpaper: Option<u32>,
    pub badge: Option<u32>,
}

/// The shipped values, if GlobalConfig lacks one.
const SCENE: u32 = 100;
const CHARACTER: u32 = 101_001;
const NAME_MAX: usize = 18;

impl NewPlayer {
    pub fn from_config(items: &Items) -> Self {
        let first = |key: &str| {
            items
                .global_numbers(key)
                .and_then(|v| v.first().copied())
                .and_then(|n| u32::try_from(n).ok())
        };
        let characters: Vec<u32> = items
            .global_numbers("Init_Character_IDs")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|n| u32::try_from(n).ok())
            .collect();
        let rename_cost = items.global_cost("Player_NameChange_CostCurrency");
        Self {
            scene: first("Player_Initial_Scenario_ID").unwrap_or(SCENE),
            characters: if characters.is_empty() {
                vec![CHARACTER]
            } else {
                characters
            },
            reward: first("InitialReward"),
            quest: first("InitialQuest"),
            name_max: first("Player_Name_Max_Length").map_or(NAME_MAX, |n| n as usize),
            rename_cost,
            head: None, // From the Head table: profile::Profile::free_head
            wallpaper: items.first_of_tag(WALLPAPER),
            badge: items.first_of_tag(BADGE),
        }
    }

    /// A game-play reward (GamePlayRewardReq), if known.
    pub fn play_reward(&self, reward_id: u32) -> Option<PlayReward> {
        if reward_id == FIRST_PLAZA {
            return self.reward.map(PlayReward::Bag);
        }
        FIGHT_REWARDS
            .iter()
            .find(|(id, _)| *id == reward_id)
            .map(|(_, pool)| PlayReward::Box(*pool))
    }

    /// The first team: the first characters, the first one leading.
    pub fn team(&self) -> [u32; 3] {
        let mut team = [0; 3];
        for (slot, c) in team.iter_mut().zip(&self.characters) {
            *slot = *c;
        }
        team
    }
}
