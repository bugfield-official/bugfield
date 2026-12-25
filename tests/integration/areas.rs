//! Areas: a scene the player first enters lists none open; logging in at an area's terminal
//! (AreaUnlockReq) opens it, once, and only in its own scene. Its missions count what the area
//! holds that the player has (AreaAchieveListReq), and done missions raise its level
//! (AreaLevelUpReq), with the request bodies the client sends ({areaId}).

use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, SceneRow};

use bugfield::gamedata::TUTORIAL;
use bugfield::gamedata::areas::Holds;

use crate::common::{
    auto_join, enter_field, game_data, held, login, next_named, server, server_with,
};

const GARDEN: u32 = 1;
/// Garden's first area: level 1 asks for its scenic spot 1004 (10111), its collectible
/// 10201013 (10112) and its puzzle 300002 won (10113); level 2 for one of its documents
/// (10121), three of its archives (10122) and its speed challenge (10123).
const AREA: u32 = 1001;

/// Garden as a player left it: area 1001 open at level 1, its scenic spot discovered, its
/// collectible and one of its documents found, its puzzle won or not.
fn garden(db: &Db, player_id: u32, puzzle_won: bool) {
    garden_with(db, player_id, puzzle_won, Vec::new());
}

/// `garden` with more areas stored.
fn garden_with(db: &Db, player_id: u32, puzzle_won: bool, more: Vec<pb::AreaData>) {
    let found = |kind: u32, item_id: u32| pb::CollectionData {
        r#type: kind,
        item_map: [(item_id, pb::PbCollectionRewardData { item_id, status: 0 })].into(),
        ..Default::default()
    };
    let data = pb::SceneData {
        scene_id: GARDEN,
        areas: std::iter::once(pb::AreaData {
            area_id: AREA,
            area_state: pb::area_data::AreaState::Unlock as i32,
            level: 1,
            ..Default::default()
        })
        .chain(more)
        .collect(),
        flags: vec![pb::FlagBattleData {
            battle_id: 1004,
            state: pb::BattleState::Finish as i32,
            r#type: pb::EMissionType::ScenicSpot as i32,
            finish_times: 1,
            ..Default::default()
        }],
        collections: vec![found(2, 10_201_013), found(1, 10_101_015)],
        riddles: vec![pb::RiddleData {
            riddle_id: 300_002,
            is_win: puzzle_won,
            ..Default::default()
        }],
        ..Default::default()
    };
    let row = SceneRow {
        scene_id: GARDEN,
        process: 0,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "imported".into(),
    };
    db.put_scene(player_id, &row).unwrap();
}

/// Into Garden; the scene data's areas (id, state, level).
async fn garden_areas(c: &mut crate::common::Client) -> Vec<(u32, i32, u32)> {
    auto_join(c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: GARDEN,
        ..Default::default()
    })
    .await;
    let d = next_named(c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let mut v: Vec<_> = (d.areas.iter())
        .map(|a| (a.area_id, a.area_state, a.level))
        .collect();
    v.sort();
    v
}

async fn approach(c: &mut crate::common::Client, area_id: u32) -> pb::AreaCloseRsp {
    c.send(&pb::AreaCloseReq { area_id }).await;
    next_named(c, "AreaCloseRsp").await.msg()
}

const OPEN: i32 = pb::area_data::AreaState::Unlock as i32;
const CLOSED: i32 = pb::area_data::AreaState::Close as i32;

/// The scene data lists open areas only: none for a player new to the field; of an older
/// player's stored areas the open ones (a closed entry is left out); an area opened at its
/// terminal is listed from then on.
#[tokio::test]
async fn the_scene_data_lists_open_areas_only() {
    let (srv, players) = server_with(&["new", "older"], |db, rows| {
        let closed = pb::AreaData {
            area_id: 1004,
            area_state: CLOSED,
            level: 1,
            ..Default::default()
        };
        garden_with(db, rows[1].player_id, false, vec![closed]); // 1001 open, 1004 closed
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(garden_areas(&mut c).await, [], "new: none listed");
    c.send(&pb::AreaUnlockReq { area_id: 1004 }).await;
    let r = next_named(&mut c, "AreaUnlockRsp")
        .await
        .msg::<pb::AreaUnlockRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    c.send(&pb::AreaUnlockReq { area_id: 1004 }).await;
    let again = next_named(&mut c, "AreaUnlockRsp").await;
    let again = again.msg::<pb::AreaUnlockRsp>();
    let refused = Status::AreaAlreadyUnlock as i32;
    assert_eq!((again.status, again.area), (refused, None), "open already");
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        garden_areas(&mut c).await,
        [(1004, OPEN, 1)],
        "opened: listed"
    );

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        garden_areas(&mut c).await,
        [(AREA, OPEN, 1)],
        "the stored closed 1004 left out"
    );
}

/// Coming up to a closed area's terminal (AreaCloseReq{areaId}, as the client's
/// SceneAreaSystem.SceneAreaApproach sends it): OK with the area as it is (closed at level 1 if
/// not listed); an open one as it is too. No area, an unknown one, another scene's: BAD_REQ.
/// Nothing changes: the area stays closed.
#[tokio::test]
async fn coming_up_to_a_terminal() {
    let (srv, players) = server_with(&["a"], |db, rows| garden(db, rows[0].player_id, false)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    garden_areas(&mut c).await;
    let r = approach(&mut c, 1004).await;
    assert_eq!(r.status, Status::Ok as i32);
    let a = r.area.unwrap();
    assert_eq!((a.area_id, a.area_state, a.level), (1004, CLOSED, 1));
    let r = approach(&mut c, AREA).await;
    assert_eq!(r.status, Status::Ok as i32, "an open one");
    let a = r.area.unwrap();
    assert_eq!((a.area_id, a.area_state, a.level), (AREA, OPEN, 1));
    for (area, what) in [
        (0, "none named"),
        (999_999, "unknown"),
        (101, "the tutorial field's"),
    ] {
        let r = approach(&mut c, area).await;
        assert_eq!(r.status, Status::BadReq as i32, "{what}");
        assert!(r.area.is_none(), "{what}");
    }
    assert_eq!(
        level_up(&mut c, 1004).await.status,
        Status::AreaNotUnlock as i32,
        "still closed"
    );
    assert_eq!(garden_areas(&mut c).await, [(AREA, OPEN, 1)]);
}

fn counts(achieves: &[pb::Achieve]) -> Vec<(u32, u64)> {
    achieves.iter().map(|a| (a.achieve_id, a.count)).collect()
}

async fn missions(c: &mut crate::common::Client, area_id: u32) -> pb::AreaAchieveListRsp {
    c.send(&pb::AreaAchieveListReq { area_id }).await;
    next_named(c, "AreaAchieveListRsp").await.msg()
}

async fn level_up(c: &mut crate::common::Client, area_id: u32) -> pb::AreaLevelUpRsp {
    c.send(&pb::AreaLevelUpReq { area_id }).await;
    next_named(c, "AreaLevelUpRsp").await.msg()
}

/// What a claim at levels 1 to 3 pays, and at level 4.
const PLAIN: &[(u32, i64)] = &[(1, 300), (102, 10), (101, 1000)];
const LAST: &[(u32, i64)] = &[(1, 300), (102, 10), (192, 20)];

fn gained(r: &pb::AreaLevelUpRsp) -> Vec<(u32, i64)> {
    (r.items.iter())
        .map(
            |i| match i.main_item.as_ref().and_then(|m| m.item.as_ref()) {
                Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
                other => panic!("{other:?}"),
            },
        )
        .collect()
}

fn listed(a: &pb::AreaData) -> Vec<(u32, i64)> {
    a.items.iter().map(|i| (i.item_id, i.num)).collect()
}

/// Garden with everything area 1001 holds found, its terminal at `level`.
fn garden_complete(db: &Db, player_id: u32, level: u32) {
    let missions = &game_data().area_missions;
    let ids = |what| missions.holds(AREA, what).into_iter().flatten().copied();
    let data = pb::SceneData {
        scene_id: GARDEN,
        areas: vec![pb::AreaData {
            area_id: AREA,
            area_state: OPEN,
            level,
            ..Default::default()
        }],
        flags: ids(Holds::Scenic)
            .map(|battle_id| pb::FlagBattleData {
                battle_id,
                state: pb::BattleState::Finish as i32,
                r#type: pb::EMissionType::ScenicSpot as i32,
                finish_times: 1,
                ..Default::default()
            })
            .collect(),
        collections: (1..=6)
            .map(|kind| pb::CollectionData {
                r#type: kind,
                item_map: ids(Holds::Collection(kind))
                    .map(|item_id| (item_id, pb::PbCollectionRewardData { item_id, status: 1 }))
                    .collect(),
                ..Default::default()
            })
            .collect(),
        riddles: ids(Holds::Riddle)
            .map(|riddle_id| pb::RiddleData {
                riddle_id,
                is_win: true,
                ..Default::default()
            })
            .collect(),
        challenges: ids(Holds::Challenge)
            .map(|challenge_id| pb::ChallengeData {
                challenge_id,
                use_time: 1000,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let row = SceneRow {
        scene_id: GARDEN,
        process: 0,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "imported".into(),
    };
    db.put_scene(player_id, &row).unwrap();
}

/// Every claim pays its level's reward once, into the bag too, and the terminal shows the next
/// one's: levels 1 to 3 alike, level 4 its own, level 5 the last.
#[tokio::test]
async fn each_level_pays_its_reward() {
    let (srv, players) =
        server_with(&["a"], |db, rows| garden_complete(db, rows[0].player_id, 1)).await;
    let (mut c, before) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (gold, fragments) = (held(&before, 101), held(&before, 192));
    for (level, pays, next) in [
        (1, PLAIN, PLAIN),
        (2, PLAIN, PLAIN),
        (3, PLAIN, LAST),
        (4, LAST, &[]),
    ] {
        let r = level_up(&mut c, AREA).await;
        assert_eq!(r.status, Status::Ok as i32, "level {level}");
        assert_eq!(gained(&r), pays, "level {level}");
        let area = r.area.unwrap();
        assert_eq!(area.level, level + 1);
        assert_eq!(listed(&area), next, "shown at level {}", level + 1);
    }
    let r = level_up(&mut c, AREA).await;
    assert_eq!(r.status, Status::AreaLevelLimit as i32);
    assert!(r.items.is_empty());
    drop(c);
    let (_c, after) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&after, 101) - gold, 3000);
    assert_eq!(held(&after, 192) - fragments, 20);
}

/// The scene data, a terminal just opened and one come up to all show what their level pays.
#[tokio::test]
async fn terminals_show_what_their_level_pays() {
    for (level, pays) in [(1, PLAIN), (4, LAST), (5, &[][..])] {
        let (srv, players) = server_with(&["a"], |db, rows| {
            garden_complete(db, rows[0].player_id, level)
        })
        .await;
        let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
        auto_join(&mut c, true).await;
        c.send(&pb::ChangeSceneChannelReq {
            scene_id: GARDEN,
            ..Default::default()
        })
        .await;
        let scene = next_named(&mut c, "SceneDataNotice").await;
        let d = scene.msg::<pb::SceneDataNotice>().data.unwrap();
        assert_eq!(listed(&d.areas[0]), pays, "level {level}");
        if level == 1 {
            let a = approach(&mut c, 1004).await.area.unwrap();
            assert_eq!(listed(&a), PLAIN, "a closed one");
            c.send(&pb::AreaUnlockReq { area_id: 1004 }).await;
            let r = next_named(&mut c, "AreaUnlockRsp").await;
            let a = r.msg::<pb::AreaUnlockRsp>().area.unwrap();
            assert_eq!(listed(&a), PLAIN, "opened");
        }
    }
}

/// A mission counts what its area holds that the player has, so finds from before count too.
#[tokio::test]
async fn missions_count_what_the_area_holds() {
    let (srv, players) = server_with(&["a"], |db, rows| garden(db, rows[0].player_id, false)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = missions(&mut c, AREA).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        counts(&r.achieves),
        [(10111, 1), (10112, 1), (10113, 0)],
        "scenic spot, collectible, the puzzle not won"
    );
    assert_eq!(
        missions(&mut c, 999_999).await.status,
        Status::BadReq as i32,
        "no such area"
    );
}

/// Refused: an area not open (or none named), one at its last level, one with a mission not
/// done; with all done the area goes up a level and lists the next missions.
#[tokio::test]
async fn done_missions_raise_the_area_a_level() {
    let (srv, players) = server_with(&["open puzzle", "won"], |db, rows| {
        garden(db, rows[0].player_id, false);
        garden(db, rows[1].player_id, true);
        // In the tutorial field, to open its area 101.
        db.set_location(rows[0].player_id, TUTORIAL, rows[0].player_id)
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::AreaUnlockReq { area_id: 101 }).await;
    next_named(&mut c, "AreaUnlockRsp").await;
    for (area, status, why) in [
        (0, Status::AreaNotUnlock, "none named"),
        (
            1002,
            Status::AreaNotUnlock,
            "Garden's second area, not open",
        ),
        (
            101,
            Status::AreaLevelLimit,
            "the tutorial field's area has one level",
        ),
        (AREA, Status::AreaLevelQuestNotFinish, "its puzzle not won"),
    ] {
        let r = level_up(&mut c, area).await;
        assert_eq!(r.status, status as i32, "{why}");
        assert!(r.items.is_empty(), "{why}: nothing paid");
    }

    let (row, token) = &players[1];
    let (mut c, _) = login(srv.gate, row, token).await;
    let r = level_up(&mut c, AREA).await;
    assert_eq!(r.status, Status::Ok as i32);
    let area = r.area.clone().unwrap();
    assert_eq!((area.area_id, area.level), (AREA, 2));
    assert_eq!(
        counts(&r.achieves),
        [(10121, 1), (10122, 0), (10123, 0)],
        "level 2: a document found, no archives, the speed challenge not done"
    );
    assert_eq!(gained(&r), PLAIN, "level 1's reward");
    assert_eq!(
        listed(&area),
        PLAIN,
        "what level 2 pays, shown before it is claimed"
    );
    assert_eq!(
        counts(&missions(&mut c, AREA).await.achieves),
        counts(&r.achieves),
        "the terminal lists level 2's missions"
    );
    assert_eq!(
        level_up(&mut c, AREA).await.status,
        Status::AreaLevelQuestNotFinish as i32
    );
}

/// Opened in its own scene only: elsewhere BAD_REQ, open or not (from the plaza, Garden's open
/// 1001 and closed 1004 alike), and a closed one stays closed.
#[tokio::test]
async fn a_terminal_opens_its_area() {
    let (srv, players) = server_with(&["tutorial", "plaza"], |db, rows| {
        db.set_location(rows[0].player_id, TUTORIAL, rows[0].player_id)
            .unwrap();
        garden(db, rows[1].player_id, false); // 1001 open
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for area in [AREA, 1004, 101] {
        c.send(&pb::AreaUnlockReq { area_id: area }).await;
        let r = next_named(&mut c, "AreaUnlockRsp")
            .await
            .msg::<pb::AreaUnlockRsp>();
        assert_eq!(
            r.status,
            Status::BadReq as i32,
            "area {area} from the plaza"
        );
    }
    assert_eq!(
        level_up(&mut c, 1004).await.status,
        Status::AreaNotUnlock as i32,
        "1004 still closed"
    );

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (area, status, state) in [
        (101, Status::Ok, pb::area_data::AreaState::Unlock), // The tutorial field's
        (
            101, // Again
            Status::AreaAlreadyUnlock,
            pb::area_data::AreaState::Unlock,
        ),
        (AREA, Status::BadReq, pb::area_data::AreaState::Close), // Garden's, from the tutorial
        (
            999_999,
            Status::CfgNotFound,
            pb::area_data::AreaState::Close,
        ),
    ] {
        c.send(&pb::AreaUnlockReq { area_id: area }).await;
        let r = next_named(&mut c, "AreaUnlockRsp")
            .await
            .msg::<pb::AreaUnlockRsp>();
        assert_eq!(r.status, status as i32, "area {area}");
        if status == Status::Ok {
            let a = r.area.unwrap();
            assert_eq!((a.area_id, a.area_state, a.level), (area, state as i32, 1));
        }
    }
}

/// A scenic spot is opened with its Start alone (the 5 bytes the client sent: battle id, type
/// ScenicSpot), and counts at once on its area's terminal; its four photos go to the bag, once.
/// A photo counts as collected only when its book is found too (the client's own count:
/// ScenicSpotsSystem.GetSceneCollectionPhotoProgress), in either order: a book found before
/// the spot opens completes its photo at the open, one found after completes it at the pickup.
#[tokio::test]
async fn a_scenic_spot_counts_the_moment_it_opens() {
    const SCENIC: u32 = 1001; // Garden's, in area 1002 (level 1: 10211 its scenic spot)
    const ITS_AREA: u32 = 1002;
    const PHOTOS: [u32; 4] = [10_701_001, 10_701_002, 10_701_003, 10_701_004];
    // CollectionPhotoData: each photo's book (CollectItem).
    const BOOKS: [u32; 4] = [10_301_001, 10_301_002, 10_301_003, 10_301_004];
    let (srv, players) = server(&["a"]).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await; // Garden Day (scene 1)
    c.send(&pb::AreaUnlockReq { area_id: ITS_AREA }).await;
    next_named(&mut c, "AreaUnlockRsp").await;

    // A book found while its photo is not held: a book, no photo.
    let book = pick_up(&mut c, BOOKS[1]).await;
    assert_eq!(book, [(3, BOOKS[1])]);
    assert_eq!(photo_goals(&mut c).await, [0, 0, 0], "no photo held yet");

    let open = pb::FlagBattleStateUpdateReq {
        battle_id: SCENIC,
        battle_state: pb::BattleState::Start as i32,
        mission_type: pb::EMissionType::ScenicSpot as i32,
    };
    assert_eq!(open.encoded_len(), 5, "the size the client sent");
    for time in ["first", "again"] {
        c.send(&open).await;
        let r: pb::FlagBattleStateUpdateRsp =
            next_named(&mut c, "FlagBattleStateUpdateRsp").await.msg();
        let d = r.battle_data.unwrap();
        assert_eq!(
            (r.status, d.battle_id, d.r#type),
            (Status::Ok as i32, SCENIC, open.mission_type)
        );
        assert!(
            r.dynamic_treasure_box_base_info.is_none(),
            "{time}: no chest"
        );
        let list = missions(&mut c, ITS_AREA).await;
        assert_eq!(
            counts(&list.achieves)[0],
            (10211, 1),
            "{time}: its scenic spot counted"
        );
        // Only the photo whose book was found before counts (goals: 3, 6 and 10 photos).
        assert_eq!(photo_goals(&mut c).await, [1, 1, 1], "{time}");
    }

    // The book of a held photo: the reply lists the book only, and the photo counts.
    let book = pick_up(&mut c, BOOKS[0]).await;
    assert_eq!(
        book,
        [(3, BOOKS[0])],
        "the photo is not a pickup of its own"
    );
    assert_eq!(photo_goals(&mut c).await, [2, 2, 2]);

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut c, frames) = login(srv.gate, row, token).await;
    assert_eq!(
        PHOTOS.map(|p| held(&frames, p)),
        [1; 4],
        "its four photos, once"
    );
    assert_eq!(photo_goals(&mut c).await, [2, 2, 2], "kept");
}

/// A field collectible picked up as the client sends it: (collection type, item) of each item
/// the reply lists.
async fn pick_up(c: &mut crate::common::Client, item_id: u32) -> Vec<(u32, u32)> {
    c.send(&pb::CollectingReq { item_id }).await;
    let r: pb::CollectingRsp = next_named(c, "CollectingRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    (r.collections.iter())
        .flat_map(|col| col.item_map.keys().map(|&id| (col.r#type, id)))
        .collect()
}

/// Garden's Atlas photo goals (3, 6 and 10 photos collected): their counts.
async fn photo_goals(c: &mut crate::common::Client) -> [u64; 3] {
    c.send(&pb::AbilityBadgeListReq { scene_id: GARDEN }).await;
    let atlas: pb::AbilityBadgeListRsp = next_named(c, "AbilityBadgeListRsp").await.msg();
    [50_101_080, 50_101_081, 50_101_082].map(|goal| {
        (atlas.ability_badge_achieves.iter())
            .find(|a| a.achieve_id == goal)
            .map_or(0, |a| a.count)
    })
}
