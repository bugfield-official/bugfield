//! Emote actions and who may use them (Expression table, one row per emote; each of its
//! groups is one action), and the learning rules (GlobalConfig ExpressionLearning*).
//!
//! An action is usable when its group asks for nothing. Otherwise it is usable by holding an
//! item in the bag (NeedItemID), by being unlocked (an achievement, AchieveConditionID; the
//! player's AchieveActionUnLockNotice.actionIdLst), or by learning it from another player
//! (IsStudy; studyAction). Every action achievement is "own the item" (Achieve
//! NewAchieveCondition 2, Param = an action item such as 713265 Happy Cheers, from a chest or a
//! reward), so getting the item unlocks the action. IsStudy counts only with an achievement: an
//! IsStudy action that asks for nothing else is anyone's (1030 / 1160 / 3155 ...: no lesson is
//! offered). Paired actions (MultiplayerID) go through their own requests. Actions with no
//! Expression row (the phone, carrying, the recruit result) are anyone's. Emotes of type
//! InterAction (NewExpressionType 1: fireworks, bubbles... each asks for its item) are the
//! game's "Interaction Items".
//!
//! Chat stickers (Chat ChatEmotion) are unlocked the same way: a sticker's achievement is "own
//! the item"; one without an achievement is anyone's.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionRule {
    /// The emote (Expression row) this action belongs to.
    pub expression: u32,
    /// (item, count) the bag must hold to use it.
    pub need_item: Option<(u32, i64)>,
    /// Unlocked by this achievement condition.
    pub achieve: Option<u32>,
    /// Other players can learn it from someone using it.
    pub learnable: bool,
    /// The item that unlocks it once the player gets it (its achievement's condition).
    pub unlock_item: Option<u32>,
    /// An interaction item's action (its emote is of type InterAction).
    pub interaction: bool,
}

impl ActionRule {
    /// Usable by everyone, no unlock needed (paired actions ask the other player instead).
    pub fn free(&self) -> bool {
        self.need_item.is_none() && self.achieve.is_none() && !self.learnable
    }
}

#[derive(Debug, Clone, Default)]
pub struct Actions {
    pub rules: HashMap<u32, ActionRule>,
    /// Seconds a used learnable action can be learned by those watching (ExpressionLearningTimer).
    pub learn_window_s: i64,
    /// Action -> its pairing, for paired actions.
    pub paired: HashMap<u32, Paired>,
    /// Item -> the action getting it unlocks.
    pub by_item: HashMap<u32, u32>,
    /// Item -> the chat sticker getting it unlocks.
    pub stickers: HashMap<u32, u32>,
    /// The chat stickers everyone has.
    pub free_stickers: HashSet<u32>,
    /// Seconds a paired action waits for a partner (MultiplayerExpressionTimeout).
    pub paired_window_s: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ExpressionRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    expression_group_info: Vec<GroupRow>,
    #[serde(default)]
    new_expression_type: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GroupRow {
    #[serde(rename = "ActionID", default)]
    action_id: u32,
    #[serde(rename = "NeedItemID")]
    need_item_id: Option<u32>,
    #[serde(default)]
    need_item_count: i64,
    #[serde(rename = "AchieveConditionID")]
    achieve_condition_id: Option<u32>,
    #[serde(default)]
    is_study: bool,
    #[serde(rename = "MultiplayerID")]
    multiplayer_id: Option<u32>,
}

#[derive(Deserialize)]
struct StickerRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "AchieveConditionID")]
    achieve_condition_id: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AchieveRow {
    #[serde(rename = "ID", default)]
    id: u32,
    #[serde(default)]
    param: Vec<u32>,
    #[serde(default)]
    new_achieve_condition: i32,
}

/// Expression.NewExpressionType of interaction items (EExpressionType InterAction).
const INTERACTION: i32 = 1;

/// Achieve.NewAchieveCondition: own the item Param[0].
const OWN_ITEM: i32 = 2;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MultiplayerRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    player_number: u32,
    #[serde(default)]
    intimacy_limit: i64,
}

/// A paired action (Expression MultiplayerExpression): how many players it takes and the
/// intimacy a partner needs with the one who starts it (None: anyone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paired {
    pub players: u32,
    pub intimacy: Option<u32>,
}

/// The shipped learning window, if GlobalConfig lacks it.
const LEARN_WINDOW_S: i64 = 10;
/// The shipped wait for a partner, if GlobalConfig lacks it.
const PAIRED_WINDOW_S: i64 = 60;

impl Actions {
    /// `learn_window_s`, `paired_window_s`: GlobalConfig ExpressionLearningTimer and
    /// MultiplayerExpressionTimeout.
    pub fn load(
        dir: &Path,
        learn_window_s: Option<i64>,
        paired_window_s: Option<i64>,
    ) -> Result<Self> {
        let pairings: HashMap<u32, Paired> =
            rows::<MultiplayerRow>(dir, "Expression.json", "MultiplayerExpression")?
                .into_iter()
                .map(|r| {
                    let intimacy = u32::try_from(r.intimacy_limit).ok().filter(|i| *i > 0);
                    let players = r.player_number.max(2);
                    (r.id, Paired { players, intimacy })
                })
                .collect();
        let items_of: HashMap<u32, u32> = rows::<AchieveRow>(dir, "Achieve.json", "Achieve")?
            .into_iter()
            .filter(|r| r.new_achieve_condition == OWN_ITEM)
            .filter_map(|r| Some((r.id, *r.param.first()?)))
            .collect();
        let mut rules = HashMap::new();
        let mut paired = HashMap::new();
        let mut by_item = HashMap::new();
        for e in rows::<ExpressionRow>(dir, "Expression.json", "Expression")? {
            for g in e.expression_group_info {
                if g.action_id == 0 {
                    continue;
                }
                if let Some(p) = g.multiplayer_id.and_then(|m| pairings.get(&m)) {
                    paired.insert(g.action_id, *p);
                }
                let unlock_item = g
                    .achieve_condition_id
                    .and_then(|c| items_of.get(&c).copied());
                if let Some(item) = unlock_item {
                    by_item.insert(item, g.action_id);
                }
                rules.insert(
                    g.action_id,
                    ActionRule {
                        expression: e.id,
                        need_item: g.need_item_id.map(|i| (i, g.need_item_count.max(1))),
                        achieve: g.achieve_condition_id,
                        learnable: g.is_study && g.achieve_condition_id.is_some(),
                        unlock_item,
                        interaction: e.new_expression_type == INTERACTION,
                    },
                );
            }
        }
        let (mut stickers, mut free_stickers) = (HashMap::new(), HashSet::new());
        for s in rows::<StickerRow>(dir, "Chat.json", "ChatEmotion")? {
            match s.achieve_condition_id {
                None => {
                    free_stickers.insert(s.id);
                }
                Some(c) => stickers.extend(items_of.get(&c).map(|item| (*item, s.id))),
            }
        }
        Ok(Self {
            rules,
            stickers,
            free_stickers,
            learn_window_s: learn_window_s.unwrap_or(LEARN_WINDOW_S),
            paired,
            by_item,
            paired_window_s: paired_window_s.unwrap_or(PAIRED_WINDOW_S),
        })
    }

    pub fn rule(&self, action_id: u32) -> Option<&ActionRule> {
        self.rules.get(&action_id)
    }
}
