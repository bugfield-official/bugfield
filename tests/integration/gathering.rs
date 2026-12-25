//! Gathering with the client's GatherReq bodies: what a node gives, where it goes, the day's
//! limits per scene and type.

use bugfield::game::gathering::{GROUP, SCENE};
use bugfield::game::periods::Period;
use bugfield::gamedata::gathering::Reward;
use bugfield::proto::pb::item_detail::PackType;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use crate::common::{
    CHAR, Client, GATHER_TOOL_INSTANCE, enter_field, game_data, login, next_named, reply_named,
    server, server_with,
};

pub(crate) fn node(index: u32, reward: i32, is_lucky: bool) -> pb::GatherReq {
    pb::GatherReq {
        gather_item: Some(pb::GatherItem {
            index,
            reward,
            is_lucky,
        }),
    }
}

pub(crate) async fn gather(c: &mut Client, req: &pb::GatherReq) -> pb::GatherRsp {
    c.send(req).await;
    reply_named(c, "GatherRsp").await.msg()
}

fn got(r: &pb::GatherRsp) -> Vec<(u32, i64, i32)> {
    r.items
        .iter()
        .map(|d| {
            let m = d.main_item.as_ref().unwrap();
            let n = match &m.item {
                Some(pb::item_info::Item::BaseItem(b)) => b.num,
                _ => 0,
            };
            (m.item_id, n, d.pack_type)
        })
        .collect()
}

#[tokio::test]
async fn a_plaza_gather_goes_into_the_bag_and_counts_for_today() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    wear_tool(&mut c).await;
    // {Index 711783484, Reward 300000101} in the plaza -> stone 20300002 x1, type 2.
    let r = gather(&mut c, &node(711_783_484, 300_000_101, false)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(r.index, 711_783_484);
    let items = got(&r);
    assert_eq!(items.len(), 1);
    let (item, n, pack) = items[0];
    assert!(
        [20_300_001, 20_300_002].contains(&item),
        "a plain entry: {item}"
    );
    assert_eq!(
        (n, pack),
        (1, PackType::Inventory as i32),
        "straight into the bag"
    );
    assert_eq!(next_named(&mut c, "PackNotice").await.name, "PackNotice");
    let want = pb::GatherLimit {
        gather_type: 2,
        gather_num: 1,
        gather_limit_num: 1,
        lucky_gather_limit_num: 0,
    };
    assert_eq!(r.group_gather_limit.unwrap().gather_limit, Some(want));
    let here = r.scene_gather_limit.unwrap();
    assert_eq!((here.scene_id, here.gather_limits), (9999, vec![want]));

    // {Index 1305453427, Reward 200000101, isLucky} -> wood 20200001 x3, type 1.
    let r = gather(&mut c, &node(1_305_453_427, 200_000_101, true)).await;
    assert_eq!(r.status, Status::Ok as i32);
    let (item, n, _) = got(&r)[0];
    assert!([20_200_001, 20_200_002].contains(&item));
    assert_eq!(n, 3, "a lucky entry");
    let l = r.scene_gather_limit.unwrap().gather_limits[0];
    assert_eq!(
        (
            l.gather_type,
            l.gather_num,
            l.gather_limit_num,
            l.lucky_gather_limit_num
        ),
        (1, 1, 1, 1)
    );

    // Flowers (type 0, left out of the reply): its own count.
    let r = gather(&mut c, &node(881_586_995, 100_100_021, false)).await;
    assert_eq!(got(&r)[0].0, 20_100_021);
    let l = r.scene_gather_limit.unwrap().gather_limits[0];
    assert_eq!((l.gather_type, l.gather_limit_num), (0, 1));
}

#[tokio::test]
async fn a_field_gather_waits_in_the_exploration_bag() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    wear_tool(&mut c).await;
    // {Index 189441235, Reward 500000101} in scene 1 -> water 20500001 in the TempPack.
    let r = gather(&mut c, &node(189_441_235, 500_000_101, false)).await;
    assert_eq!(r.status, Status::Ok as i32);
    let (item, n, pack) = got(&r)[0];
    assert!(
        [20_500_001, 20_500_002].contains(&item),
        "a plain entry: {item}"
    );
    assert_eq!(n, 1);
    assert_eq!(pack, PackType::TempPack as i32);
    let here = r.scene_gather_limit.unwrap();
    assert_eq!(here.scene_id, 1);
    assert_eq!(here.gather_limits[0].gather_type, 4);
}

#[tokio::test]
async fn the_days_allowance_and_a_new_day() {
    // Plaza (GatherNumber 9999): 100 stone gathers a day, 100 lucky.
    let (srv, players) = server_with(&["a", "b"], |db, rows| {
        let used = |n| pb::GatherLimit {
            gather_type: 2,
            gather_num: 500,
            gather_limit_num: n,
            lucky_gather_limit_num: 0,
        };
        // Player a: today's 100 used.
        let a = rows[0].player_id;
        let today = Period::Day.start_at(bugfield::log::unix_now(), 28800);
        db.put_counter(a, "gather_day", today).unwrap();
        db.put_record(a, System::Life, SCENE, 99_992, &used(100).encode_to_vec())
            .unwrap();
        // Player b: 100 used on an earlier day.
        let b = rows[1].player_id;
        db.put_counter(b, "gather_day", today - 86_400).unwrap();
        db.put_record(b, System::Life, SCENE, 99_992, &used(100).encode_to_vec())
            .unwrap();
        db.put_record(b, System::Life, GROUP, 2, &used(100).encode_to_vec())
            .unwrap();
    })
    .await;
    let stone = node(711_783_484, 300_000_101, false);
    let (mut a, login_a) = login(srv.gate, &players[0].0, &players[0].1).await;
    wear_tool(&mut a).await;
    let notice = login_a
        .iter()
        .find(|f| f.name == "GatherSceneLimitRecoveryNotice")
        .expect("at login")
        .msg::<pb::GatherSceneLimitRecoveryNotice>();
    assert_eq!(notice.scene_gather_limits[0].scene_id, 9999);
    assert_eq!(
        notice.scene_gather_limits[0].gather_limits[0].gather_num,
        500
    );
    let r = gather(&mut a, &stone).await;
    assert_eq!(r.status, Status::GatherLimit as i32);

    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    wear_tool(&mut b).await;
    let r = gather(&mut b, &stone).await;
    assert_eq!(r.status, Status::Ok as i32, "a new day");
    let l = r.scene_gather_limit.unwrap().gather_limits[0];
    assert_eq!((l.gather_num, l.gather_limit_num), (501, 1));
    let g = r.group_gather_limit.unwrap().gather_limit.unwrap();
    assert_eq!((g.gather_num, g.gather_limit_num), (1, 1));
}

#[tokio::test]
async fn unknown_rewards_and_empty_requests_are_refused() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = gather(&mut c, &pb::GatherReq::default()).await;
    assert_eq!(r.status, Status::BadReq as i32);
    let r = gather(&mut c, &node(1, 1, false)).await;
    assert_eq!(r.status, Status::CfgNotFound as i32);
}

/// Put the stock gathering tool on the team's leader, as the client does
/// (CharacterGatherWeaponUpdateReq{character, tool instance}).
pub(crate) async fn wear_tool(c: &mut Client) {
    c.send(&pb::CharacterGatherWeaponUpdateReq {
        character_id: CHAR,
        weapon_id: GATHER_TOOL_INSTANCE,
    })
    .await;
    let r: pb::CharacterGatherWeaponUpdateRsp =
        reply_named(c, "CharacterGatherWeaponUpdateRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
}

/// The seaside's 27 finds (the pick's type), and only they, need no tool.
#[test]
fn only_the_seasides_finds_need_no_tool() {
    let rewards = &game_data().gathering.rewards;
    let sorted = |wanted: &dyn Fn(&Reward) -> bool| {
        let mut ids: Vec<u32> = (rewards.iter())
            .filter(|(_, r)| wanted(r))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    };
    let seaside: Vec<u32> = (600_000_001..=600_000_027).collect();
    assert_eq!(sorted(&|r| !r.needs_tool), seaside);
    assert_eq!(sorted(&|r| r.kind == pb::EGatherType::Pick as u32), seaside);
}

#[tokio::test]
async fn beachcombing_needs_no_tool() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // {Index 616735814, Reward 600000022} in the plaza -> shell 20600022 x1, type 5.
    let r = gather(&mut c, &node(616_735_814, 600_000_022, false)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(got(&r), [(20_600_022, 1, PackType::Inventory as i32)]);
    let l = r.scene_gather_limit.unwrap().gather_limits[0];
    assert_eq!((l.gather_type, l.gather_num, l.gather_limit_num), (5, 1, 1));
    let r = gather(&mut c, &node(616_735_814, 600_000_022, true)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(got(&r)[0].1, 3, "a lucky one");
    // In a field too, into the exploration bag.
    enter_field(&mut c).await;
    let r = gather(&mut c, &node(616_735_814, 600_000_001, false)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(got(&r), [(20_600_001, 1, PackType::TempPack as i32)]);
}

#[tokio::test]
async fn the_days_allowance_holds_for_beachcombing() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let a = rows[0].player_id;
        let today = Period::Day.start_at(bugfield::log::unix_now(), 28800);
        db.put_counter(a, "gather_day", today).unwrap();
        let used = pb::GatherLimit {
            gather_type: 5,
            gather_num: 100,
            gather_limit_num: 100,
            lucky_gather_limit_num: 0,
        };
        db.put_record(a, System::Life, SCENE, 99_995, &used.encode_to_vec())
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = gather(&mut c, &node(616_735_814, 600_000_022, false)).await;
    assert_eq!(r.status, Status::GatherLimit as i32);
}

#[tokio::test]
async fn no_other_gathering_without_a_tool_worn() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // Flowers, wood, stone, an insect, water.
    for reward in [
        100_100_021,
        200_000_101,
        300_000_101,
        400_000_101,
        500_000_101,
    ] {
        let r = gather(&mut c, &node(1_305_453_427, reward, false)).await;
        assert_eq!(r.status, Status::GatherWeaponNotWear as i32, "{reward}");
    }
    wear_tool(&mut c).await;
    let r = gather(&mut c, &node(1_305_453_427, 200_000_101, false)).await;
    assert_eq!(r.status, Status::Ok as i32);
}
