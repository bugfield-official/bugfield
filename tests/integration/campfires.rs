//! Campfires (game::campfires) with the client's request (a crude campfire, action 1050, lit at
//! (2310, -538, 1238) turned 23384; the same player's next 115 cm away).

use bugfield::game::life::SKILLS;
use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::System;

use crate::common::{
    Client, enter_field, game_data, give, login, next_named, reply_named, server_with,
};

const CRUDE: u32 = 1050;
const WOOD: u32 = 2050; // Crude Campfire

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

fn light(x: i32, action_id: u32) -> pb::PlaceCampFireReq {
    pb::PlaceCampFireReq {
        pos: Some(pb::Vector3 {
            x,
            y: -538,
            z: 1238,
            ..Default::default()
        }),
        rot: Some(pb::Vector3 {
            y: 23384,
            ..Default::default()
        }),
        action_id,
    }
}

async fn place(c: &mut Client, req: pb::PlaceCampFireReq) -> pb::PlaceCampFireRsp {
    ask(c, &req).await
}

/// The fire a player is told of.
async fn placed(c: &mut Client) -> pb::CampFire {
    let notice = next_named(c, "PlaceCampFireNotice").await;
    let fires = notice.msg::<pb::PlaceCampFireNotice>().camp_fires;
    assert_eq!(fires.len(), 1);
    fires[0]
}

#[tokio::test]
async fn a_campfire_uses_its_wood_and_is_seen_by_the_channel() {
    let (srv, players) = server_with(&["lighter", "watcher", "late"], |db, rows| {
        give(db, rows[0].player_id, WOOD, 2);
        give(db, rows[1].player_id, WOOD, 1);
    })
    .await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let (ch, _) = enter_field(&mut a).await;
    enter_field(&mut b).await;

    assert_eq!(
        place(&mut a, pb::PlaceCampFireReq::default()).await.status,
        Status::BadReq as i32,
        "an empty request"
    );
    assert_eq!(
        place(&mut a, light(2310, 1010)).await.status,
        Status::BadReq as i32,
        "no fire"
    );
    assert_eq!(
        place(&mut a, light(2310, 1052)).await.status,
        Status::ItemNotEnough as i32
    );

    let rsp = place(&mut a, light(2310, CRUDE)).await;
    assert_eq!(rsp.status, Status::Ok as i32);
    let fire = placed(&mut a).await;
    assert_eq!(
        (fire.player_id, fire.action_id, fire.pos.unwrap().x),
        (players[0].0.player_id, CRUDE, 2310)
    );
    assert_eq!(placed(&mut b).await, fire);

    assert_eq!(
        place(&mut b, light(2500, CRUDE)).await.status,
        Status::CampFireTooClose as i32,
        "within 6 m of another's"
    );
    let next = place(&mut a, light(2425, CRUDE)).await;
    assert_eq!(
        next.status,
        Status::Ok as i32,
        "115 cm from their own: it goes out"
    );
    let out = next_named(&mut b, "RemoveCampFireNotice")
        .await
        .msg::<pb::RemoveCampFireNotice>();
    assert_eq!(out.camp_fire_id, [fire.id]);
    let next = placed(&mut a).await;
    assert_ne!(next.id, fire.id);
    assert_eq!(
        place(&mut a, light(2425, CRUDE)).await.status,
        Status::ItemNotEnough as i32,
        "both crude campfires used"
    );

    let (mut late, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    late.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        channel_label: ch,
        ..Default::default()
    })
    .await;
    let data = next_named(&mut late, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    assert_eq!(data.camp_fires, [next], "arrivals see it");

    let r: pb::RemoveCampFireRsp = ask(
        &mut b,
        &pb::RemoveCampFireReq {
            camp_fire_id: next.id,
        },
    )
    .await;
    assert_eq!(r.status, Status::BadReq as i32, "not theirs");
    let r: pb::RemoveCampFireRsp = ask(
        &mut a,
        &pb::RemoveCampFireReq {
            camp_fire_id: next.id,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    let out = next_named(&mut b, "RemoveCampFireNotice")
        .await
        .msg::<pb::RemoveCampFireNotice>();
    assert_eq!(out.camp_fire_id, [next.id]);
}

/// Cooking by a fire with the near-a-fire skill: dish 5012009 succeeds 0.95 of the time, the
/// skill at level 5 adds 0.05 (Cooking 30600, effect 5), so by a fire it always does (a roll
/// in [0, 1) is always below 1.0). Without the bonus, 200 tries would all succeed only
/// 0.95^200 = 0.004% of the time, so a lost bonus fails the test.
#[tokio::test]
async fn cooking_by_a_campfire_adds_the_skills_chance() {
    const DISH: u32 = 5_012_009;
    let (srv, players) = server_with(&["cook"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, WOOD, 1);
        // 200 cooks: 3 of item 11, 3 of 5011007 and 1 of 5011017 each.
        for (item, n) in [(11, 600), (5_011_007, 600), (5_011_017, 200)] {
            give(db, pid, item, n);
        }
        let skills = pb::LifeSkill {
            life_type: LifeType::Cooking as i32,
            life_skill_info: vec![pb::SingleLifeSkillInfo {
                skill_id: 30_600,
                lv: 5,
                start_study_time: -1,
            }],
        };
        db.put_record(
            pid,
            System::Life,
            SKILLS,
            LifeType::Cooking as i64,
            &skills.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let ((x, y, z), _) = game_data().scene_spawn(1, false).unwrap();
    let mut by_me = light(x, CRUDE);
    by_me.pos = Some(pb::Vector3 {
        x,
        y,
        z,
        ..Default::default()
    });
    assert_eq!(place(&mut c, by_me).await.status, Status::Ok as i32);
    for _ in 0..200 {
        let r: pb::CookingFoodRsp = ask(
            &mut c,
            &pb::CookingFoodReq {
                food_id: DISH,
                has_camp_fire: true,
            },
        )
        .await;
        assert_eq!(r.status, Status::Ok as i32);
        assert!(r.life_common_result.unwrap().is_success, "0.95 + 0.05");
    }
}
