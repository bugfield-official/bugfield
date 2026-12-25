//! Exploration progress: how much of a scene the player has found, as the map shows it.
//!
//! The client sets each scene's done count straight from SceneProcessListRsp's `process`
//! (ScenesManagerSystem.OnUpdateSceneCompleteRate: SceneConfigData.CompleteCount) and shows done /
//! the sum of the scene's SceneProgress totals (SceneConfigData.GetProgress); it asks once, at
//! login (SceneProcessListReq, never pushed). `process` is, over the
//! scene's kinds, min(what the player has done, the kind's total) (gamedata::scene_progress):
//!   scenic spots, battles   finished flags (FlagBattleData state Finish) of that mission type
//!                           (ScenicSpot, NormalBattle, WeaponBattle, GuideBattle)
//!   collectibles, crystals, photos, data, files, books, tapes, teleports
//!                           the items in that collection (ECollectionType)
//!   areas                   areas unlocked (AreaData state Unlock)
//!   speed challenges        the field's challenges with a best time (game::challenge)
//!   puzzles                 the field's puzzles won (game::puzzles)
//! A kind the scene has no total for counts nothing (scene 1's field battles).
//!
//! Story quest condition SceneExplore (kind 113, [scene], CountParam in ten-thousandths: 1000 is
//! 10%) is the same share: ratio().

use super::{PlayerState, challenge, puzzles};
use crate::gamedata::GameData;
use crate::gamedata::scene_progress::kind;
use crate::proto::pb::{
    self, BattleState, ECollectionType as Col, EMissionType as Mission, area_data::AreaState,
};

/// The progress kind a collection counts for, if any
/// (CollectionDefine.CollectionTypeToUISceneProgressType).
fn collection_kind(t: u32) -> Option<u32> {
    let k = match Col::try_from(t as i32).ok()? {
        Col::CollectItem => kind::COLLECT_ITEM,
        Col::CollectCrystal => kind::COLLECT_CRYSTAL,
        Col::CollectPhoto => kind::COLLECT_PHOTO,
        Col::CollectData => kind::COLLECT_DATA,
        Col::CollectFile => kind::COLLECT_FILE,
        Col::CollectBook => kind::COLLECT_BOOK,
        Col::CollectTape => kind::COLLECT_TAPE,
        Col::CollectPortal => kind::COLLECT_PORTAL,
        Col::CollectPhotoItem => kind::COLLECTION_PHOTO_ITEM,
        _ => return None,
    };
    Some(k)
}

/// The progress kind a finished field mission counts for, if any.
fn mission_kind(t: i32) -> Option<u32> {
    let k = match Mission::try_from(t).ok()? {
        Mission::ScenicSpot => kind::SCENIC_SPOT,
        Mission::NormalBattle => kind::NORMAL_BATTLE,
        Mission::WeaponBattle => kind::WEAPON_BATTLE,
        Mission::GuideBattle => kind::GUIDE_BATTLE,
        _ => return None,
    };
    Some(k)
}

/// How many of one kind the player has done in the scene: its data shows it, the challenges'
/// best times (`times`) for challenges and the won ones (`won`) for puzzles.
fn done_of(
    data: &GameData,
    scene: u32,
    d: &pb::SceneData,
    times: &[pb::PlayerChallengeInfo],
    won: &[u32],
    k: u32,
) -> usize {
    match k {
        kind::AREA_SETTING => (d.areas.iter())
            .filter(|a| a.area_state == AreaState::Unlock as i32)
            .count(),
        kind::CHALLENGE => challenge::in_field(data, times, scene),
        kind::RIDDLE => puzzles::in_field(data, won, scene),
        _ => {
            let items: usize = (d.collections.iter())
                .filter(|c| collection_kind(c.r#type) == Some(k))
                .map(|c| c.item_map.len())
                .sum();
            let missions = (d.flags.iter())
                .filter(|f| {
                    f.state == BattleState::Finish as i32 && mission_kind(f.r#type) == Some(k)
                })
                .count();
            items + missions
        }
    }
}

/// The scene's `process`: over its kinds, what is done up to each kind's total. `times` are
/// the player's challenge best times (game::challenge), `won` their puzzles (game::puzzles).
pub fn process(
    data: &GameData,
    scene: u32,
    d: &pb::SceneData,
    times: &[pb::PlayerChallengeInfo],
    won: &[u32],
) -> u32 {
    (data.scene_progress.of(scene).iter())
        .map(|&(k, total)| (done_of(data, scene, d, times, won, k) as u32).min(total))
        .sum()
}

/// What the player has done in a scene: the stored count (an imported account keeps its own) or
/// what its data shows, whichever is more.
pub fn done(data: &GameData, p: &PlayerState, scene: u32) -> u32 {
    let Some(row) = p.scene(scene) else { return 0 };
    let d = prost::Message::decode(row.data.as_slice()).unwrap_or_default();
    let (times, won) = (challenge::best_times(p), puzzles::won(p));
    row.process.max(process(data, scene, &d, &times, &won))
}

/// Whether a scene is explored to this percent, as the map shows it: the client rounds the share
/// to ten-thousandths (SceneConfigData.GetProgress).
pub fn reached(data: &GameData, p: &PlayerState, scene: u32, percent: u32) -> bool {
    let total = u64::from(data.scene_progress.total(scene));
    u64::from(done(data, p, scene)) * 10_000 + total / 2 >= u64::from(percent) * 100 * total
}

/// The share of a scene explored, in ten-thousandths (SceneExplore's CountParam): 10000 is all.
pub fn ratio(data: &GameData, p: &PlayerState, scene: u32) -> u32 {
    match data.scene_progress.total(scene) {
        0 => 0,
        total => (u64::from(done(data, p, scene)) * 10_000 / u64::from(total)) as u32,
    }
}
