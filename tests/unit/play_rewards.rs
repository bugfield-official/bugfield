//! What each kind of play pays (game::play_rewards), by the events the server counts.

use bugfield::game::play_rewards::paid_for;
use bugfield::game::quests::Event;
use bugfield::proto::pb::{EGatherType as Tool, EQuestType, LifeType};

fn gather(tool: Tool) -> Event {
    Event::Gather {
        tool: tool as u32,
        item: 20_100_021,
        n: 3,
    }
}

fn finished(kind: EQuestType) -> Event {
    Event::Finished {
        kind: kind as i32,
        scene: Some(1),
    }
}

/// (event, the notice's id, the fragments, its chances)
#[test]
fn each_kind_of_play_has_its_reward() {
    let table = [
        (Event::Kill(1), (1101, 5, 1)),
        (finished(EQuestType::SideQuest), (1102, 10, 1)),
        (gather(Tool::Pick), (1104, 5, 1)),
        (gather(Tool::CollectionGloves), (1105, 5, 1)),
        (gather(Tool::LoggingAxe), (1106, 5, 1)),
        (gather(Tool::MiningHammer), (1107, 5, 1)),
        (gather(Tool::InsectNet), (1108, 5, 1)),
        (gather(Tool::WaterBottle), (1109, 5, 1)),
        (Event::Fished(5_022_001), (1111, 5, 1)),
        (Event::Made(LifeType::Handicraft, 5_052_004), (1112, 5, 1)),
        (Event::Made(LifeType::Making, 5_042_604), (1113, 5, 1)),
        (Event::Made(LifeType::Sewing, 5_032_001), (1117, 5, 1)),
        (Event::Made(LifeType::Cooking, 5_013_007), (1118, 5, 1)),
        (Event::Gacha(1), (1119, 5, 1)),
        (Event::Gacha(10), (1119, 5, 10)),
        (Event::FurniturePlaced, (1122, 5, 1)),
    ];
    for (event, due) in table {
        assert_eq!(paid_for(event), Some(due), "{event:?}");
    }
}

/// Stamina, chests and likes are counted where they happen; everything else pays nothing.
#[test]
fn other_events_pay_nothing() {
    let none = [
        Event::Chest(1),
        Event::Spent { item: 10, n: 30 },
        Event::Spent { item: 11, n: 30 },
        Event::Gained { item: 124, n: 5 },
        finished(EQuestType::DailyQuest),
        finished(EQuestType::MainQuest),
        Event::SideQuest,
        Event::CookingFailed,
        Event::PlazaLiked,
        Event::LoginDay,
        Event::Puzzle,
        Event::Holding,
        Event::Gather {
            tool: 99,
            item: 1,
            n: 1,
        },
    ];
    for event in none {
        assert_eq!(paid_for(event), None, "{event:?}");
    }
}
