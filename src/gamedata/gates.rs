//! What stays shut until a quest opens it.
//!
//! - A field or an event map (Scene.json NewSceneUnlockType, Para1: a quest): open once the quest
//!   is finished (FinishQuest) or once it was taken (UnlockQuest). The stage has a quest no
//!   player gets and goes by its hours instead (ChannelRules::stage_open).
//! - The entrance of a dungeon a quest leads to (QuestResource: the entrance's flag, and in
//!   IsShow_QuestStatus1..3 the states of the quest it stands in the field for). A story's
//!   Aberrant Field stays from the step that asks for it on; a world level's breakthrough battle
//!   (950001-950005) only while its quest is in progress. Four in field 2 belong to stories no
//!   chapter lists, so no player sees them.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::quests::Quests;
use super::rows;
use crate::proto::pb::{EMissionType, ESceneUnlockType, QuestStatus};

/// Scene.NewSceneType of the scenes a quest opens.
const FIELD: u32 = 1;
const EVENT_MAP: u32 = 3;

/// Open while its quest is in one of some states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gate {
    pub quest: u32,
    /// By QuestStatus: in progress, completed, finished. A quest never taken opens nothing.
    open: [bool; 3],
}

impl Gate {
    pub fn is_open(&self, state: QuestStatus) -> bool {
        match state {
            QuestStatus::Locked => false,
            QuestStatus::InProgress => self.open[0],
            QuestStatus::Completed => self.open[1],
            QuestStatus::Finish => self.open[2],
        }
    }
}

#[derive(Debug, Default)]
pub struct Gates {
    /// By field or event map.
    pub fields: BTreeMap<u32, Gate>,
    /// By entrance flag.
    pub entrances: BTreeMap<u32, Gate>,
    /// By dungeon: its entrance's.
    pub dungeons: BTreeMap<u32, Gate>,
}

impl Gates {
    pub fn load(dir: &Path, quests: &Quests) -> Result<Self> {
        let mut gates = Self {
            fields: fields(dir)?,
            ..Default::default()
        };
        let mut led_to: HashMap<u32, Vec<u32>> = HashMap::new();
        for f in rows::<FlagRow>(dir, "Flag.json", "Flag")? {
            let dungeon = |m: &Mission| m.kind == EMissionType::Dungeon as u32;
            if !f.missions.is_empty() && f.missions.iter().all(dungeon) {
                led_to.insert(f.id, f.missions.iter().map(|m| m.relation_id).collect());
            }
        }
        let mut quest_of = HashMap::new();
        for q in quests.quests.values() {
            let flags = q.sets.iter().flat_map(|s| &s.flags);
            quest_of.extend(flags.map(|(_, f)| (f.id, q.id)));
        }
        for r in rows::<ResourceRow>(dir, "Quest.json", "QuestResource")? {
            for i in r.items {
                let open = [i.in_progress, i.completed, i.finished];
                let (Some(dungeons), Some(&quest)) = (led_to.get(&i.id), quest_of.get(&i.id))
                else {
                    continue;
                };
                let gate = Gate { quest, open };
                if gates.entrances.insert(i.id, gate).is_some() {
                    bail!("entrance {} stands for two quests", i.id);
                }
                gates.dungeons.extend(dungeons.iter().map(|&d| (d, gate)));
            }
        }
        Ok(gates)
    }
}

fn fields(dir: &Path) -> Result<BTreeMap<u32, Gate>> {
    let mut gates = BTreeMap::new();
    for s in rows::<SceneRow>(dir, "Scene.json", "Scene")? {
        let (Some(quest), FIELD | EVENT_MAP) = (s.quest, s.kind) else {
            continue;
        };
        let open = match ESceneUnlockType::try_from(s.unlock) {
            Ok(ESceneUnlockType::FinishQuest) => [false, false, true],
            Ok(ESceneUnlockType::UnlockQuest) => [true; 3],
            _ => bail!("scene {}: unlock type {} is not built", s.id, s.unlock),
        };
        gates.insert(s.id, Gate { quest, open });
    }
    Ok(gates)
}

#[derive(Deserialize)]
struct SceneRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "NewSceneType", default)]
    kind: u32,
    #[serde(rename = "NewSceneUnlockType", default)]
    unlock: i32,
    #[serde(rename = "Para1")]
    quest: Option<u32>,
}

#[derive(Deserialize)]
struct FlagRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "FlagGroupInfo", default)]
    missions: Vec<Mission>,
}

#[derive(Deserialize)]
struct Mission {
    #[serde(rename = "NewMissionType", default)]
    kind: u32,
    #[serde(rename = "RelationID", default)]
    relation_id: u32,
}

#[derive(Deserialize)]
struct ResourceRow {
    #[serde(rename = "QuestResourceItems", default)]
    items: Vec<ResourceItem>,
}

#[derive(Deserialize)]
struct ResourceItem {
    #[serde(rename = "QuestResourceID", default)]
    id: u32,
    #[serde(rename = "IsShow_QuestStatus1", default)]
    in_progress: bool,
    #[serde(rename = "IsShow_QuestStatus2", default)]
    completed: bool,
    #[serde(rename = "IsShow_QuestStatus3", default)]
    finished: bool,
}
