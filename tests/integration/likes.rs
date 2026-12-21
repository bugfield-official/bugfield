//! Plaza likes: likes counted down, then TIPS_LIKES_NUM_LIMIT; a day's likes for each plaza,
//! HomeLikesNum (10) plus the Making skill's extra likes; the plaza's count kept on its owner;
//! the players who gave most, shown to the owner.

use bugfield::game::life::SKILLS;
use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow, SceneRow, System};

use crate::common::{
    CHAR, Client, Frame, enter_field, login, login_main, next_named, reply_named, server_with,
    wear_badge,
};

const PLAZA: u32 = 9999;
const STORED: i64 = 30_228;
const MORE_LIKES_SKILL: u32 = 34_300; // Making: "You can give 3 more Likes each day" at Lv.2

fn plaza_with_likes(db: &Db, owner: u32, likes: i64) {
    let data = pb::SceneData {
        scene_id: PLAZA,
        scene_garden_data: Some(pb::SceneGardenData {
            likes_num: likes,
            ..Default::default()
        }),
        ..Default::default()
    };
    let row = SceneRow {
        scene_id: PLAZA,
        process: 0,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "capture".into(),
    };
    db.put_scene(owner, &row).unwrap();
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

/// Into `owner`'s plaza: what its scene data shows (likes, likes left).
async fn visit(c: &mut Client, owner: &PlayerRow) -> (i64, u32) {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: owner.label,
        ..Default::default()
    })
    .await;
    let data = next_named(c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let g = data.scene_garden_data.unwrap_or_default();
    (g.likes_num, g.left_like_num)
}

async fn like(c: &mut Client) -> pb::DoLikesRsp {
    ask(c, &pb::DoLikesReq {}).await
}

#[tokio::test]
async fn likes_run_out_for_each_plaza_and_stay_on_its_owner() {
    let (srv, players) = server_with(&["owner", "visitor", "other", "maker"], |db, rows| {
        plaza_with_likes(db, rows[0].player_id, STORED);
        let skills = pb::LifeSkill {
            life_type: LifeType::Making as i32,
            life_skill_info: vec![pb::SingleLifeSkillInfo {
                skill_id: MORE_LIKES_SKILL,
                lv: 2,
                start_study_time: -1,
            }],
        };
        db.put_record(
            rows[3].player_id,
            System::Life,
            SKILLS,
            LifeType::Making as i64,
            &skills.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let [
        (owner, owner_token),
        (visitor, token),
        (other, _),
        (maker, maker_token),
    ] = players.as_slice()
    else {
        unreachable!()
    };
    let (mut c, _) = login(srv.gate, visitor, token).await;
    assert_eq!(
        like(&mut c).await.status,
        Status::BadReq as i32,
        "not in another player's plaza"
    );

    assert_eq!(visit(&mut c, owner).await, (STORED, 10), "HomeLikesNum");
    for n in 1..=10 {
        let r = like(&mut c).await;
        assert_eq!(
            (r.status, r.left_like_nums, r.like_nums),
            (Status::Ok as i32, 10 - n, STORED + i64::from(n))
        );
    }
    assert_eq!(
        like(&mut c).await.status,
        Status::TipsLikesNumLimit as i32,
        "the 14th like"
    );
    // The limit is for each plaza: another one has its own.
    assert_eq!(visit(&mut c, other).await, (0, 10));
    assert_eq!(like(&mut c).await.like_nums, 1);
    assert_eq!(
        visit(&mut c, owner).await,
        (STORED + 10, 0),
        "still none left"
    );

    // The Making skill's extra likes (Lv.2: 3 more).
    let (mut m, _) = login(srv.gate, maker, maker_token).await;
    assert_eq!(visit(&mut m, owner).await.1, 13);

    // The owner, offline meanwhile, finds the count in their main data and garden info.
    let (mut o, main, _) = login_main(srv.gate, owner, owner_token).await;
    assert_eq!(i64::from(main.garden_likes_num), STORED + 10);
    let info: pb::GetGardenInfoRsp = ask(&mut o, &pb::GetGardenInfoReq {}).await;
    assert_eq!(info.garden_info.unwrap().likes_num, STORED + 10);
}

/// The owner gets something for each like, once: online, Wish Fragments (notice id 1119, item
/// 124 x5); offline, their visits and likes come as the "visits and Likes" mail at their next
/// login (Mail 11, "<visits>_<likes>", kept 30 days), and only once.
#[tokio::test]
async fn an_owner_is_paid_online_and_mailed_what_they_missed() {
    let (srv, players) = server_with(&["owner", "visitor"], |_, _| {}).await;
    let (owner, visitor) = (&players[0], &players[1]);
    let ok = Status::Ok as i32;
    let (mut v, _) = login(srv.gate, &visitor.0, &visitor.1).await;

    // The owner offline: two visits, three likes.
    visit(&mut v, &owner.0).await;
    for _ in 0..3 {
        assert_eq!(like(&mut v).await.status, ok);
    }
    visit(&mut v, &owner.0).await;
    let (mut o, notices) = login(srv.gate, &owner.0, &owner.1).await;
    let mail = reports(&notices).pop().expect("the visits and Likes mail");
    assert_eq!(
        (
            mail.model_id,
            mail.content_type,
            mail.content.as_str(),
            mail.overdue_day
        ),
        (11, pb::MailContentType::TextId as i32, "2_3", 30)
    );

    // The owner online: a like pays at once; neither it nor the visit is mailed later.
    visit(&mut v, &owner.0).await;
    assert_eq!(like(&mut v).await.status, ok);
    let paid = next_named(&mut o, "MoonQuestGamePlayRewardNotice")
        .await
        .msg::<pb::MoonQuestGamePlayRewardNotice>();
    let items: Vec<u32> = paid
        .rewards
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect();
    assert_eq!((paid.id, items), (1119, vec![124]));
    // Alone: no bag notice of its own; the new total comes with the owner's next own
    // bag change (a moon: 5 more).
    let mut after = Vec::new();
    while let Some(f) = o.try_recv(std::time::Duration::from_millis(300)).await {
        after.push(f.name);
    }
    assert!(!after.contains(&"PackNotice"), "{after:?}");
    enter_field(&mut o).await;
    o.send(&pb::CollectMoonReq {
        moon_id: 11_003_100,
    })
    .await;
    let pack = next_named(&mut o, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    let fragments = (pack.items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .find(|m| m.item_id == 124)
        .and_then(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some(b.num),
            _ => None,
        });
    assert_eq!(fragments, Some(10), "the like's 5 and the moon's 5");
    drop(o);
    // The logout lands before the next login.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let (mut o, notices) = login(srv.gate, &owner.0, &owner.1).await;
    assert!(reports(&notices).is_empty(), "nothing new to report");
    let mails: pb::GetMailsRsp = ask(&mut o, &pb::GetMailsReq {}).await;
    let kept = mails.mails.iter().filter(|m| m.model_id == 11).count();
    assert_eq!(kept, 1, "the first mail only");
}

/// The "visits and Likes" mails among a login's notices.
fn reports(notices: &[Frame]) -> Vec<pb::MailBriefData> {
    notices
        .iter()
        .filter(|f| f.name == pb::ReceiveMailNotice::NAME)
        .filter_map(|f| f.msg::<pb::ReceiveMailNotice>().mail)
        .filter(|m| m.model_id == 11)
        .collect()
}

/// The likers the owner of the plaza is shown: who, and how many likes.
async fn likers(c: &mut Client) -> Vec<(u32, u32)> {
    let r: pb::GardenLikeRecordRsp = ask(c, &pb::GardenLikeRecordReq {}).await;
    assert_eq!(r.status, Status::Ok as i32);
    r.record.iter().map(|l| (l.player_id, l.like_num)).collect()
}

/// Likes a player gave an owner's plaza on a game day.
fn liked(db: &Db, player: u32, owner: u32, day: i64, likes: u32) {
    let record = pb::GardenLikeRecordInfo {
        player_id: owner,
        like_num: likes,
        ..Default::default()
    };
    let kind = 100_000 + day;
    db.put_record(
        player,
        System::Gardens,
        kind,
        owner.into(),
        &record.encode_to_vec(),
    )
    .unwrap();
}

/// The owner sees who liked their plaza: every day's likes of a player together, most first, with
/// their name, picture and badge as they are now, online or not. Likes for another plaza and what
/// else a player has on record about gardens do not count.
#[tokio::test]
async fn an_owner_sees_who_liked_their_plaza() {
    let (srv, players) = server_with(&["owner", "visitor", "fan", "other"], |db, p| {
        let id = |i: usize| p[i].player_id;
        plaza_with_likes(db, id(0), STORED);
        liked(db, id(2), id(0), 20_000, 7);
        liked(db, id(2), id(0), 20_003, 9);
        liked(db, id(3), id(2), 20_003, 50);
        let info = pb::GardenBaseInfo::default().encode_to_vec();
        db.put_record(id(3), System::Gardens, 0, id(0).into(), &info)
            .unwrap();
        db.set_name(id(2), "Biggest fan").unwrap();
        db.set_head(id(2), 41_101).unwrap();
        db.set_sign(id(2), "Hello").unwrap();
        wear_badge(db, id(2), CHAR, 5_005);
        db.set_head(id(1), 41_102).unwrap();
        wear_badge(db, id(1), CHAR, 5_083);
    })
    .await;
    let [visitor, fan, other] = [1, 2, 3].map(|i| players[i].0.player_id);
    let (mut o, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(likers(&mut o).await, [(fan, 16)]);

    let (mut v, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    visit(&mut v, &players[0].0).await;
    for _ in 0..3 {
        assert_eq!(like(&mut v).await.status, Status::Ok as i32);
    }
    let r: pb::GardenLikeRecordRsp = ask(&mut o, &pb::GardenLikeRecordReq {}).await;
    let shown =
        |player_id, name: &str, head, like_num, team_leader_badge| pb::GardenLikeRecordInfo {
            player_id,
            name: name.into(),
            head,
            like_num,
            sign: String::new(),
            team_leader_badge,
        };
    let online = &players[1].0.name;
    assert_eq!(
        r.record,
        [
            shown(fan, "Biggest fan", 41_101, 16, 5_005),
            shown(visitor, online, 41_102, 3, 5_083),
        ],
        "offline and online"
    );

    assert_eq!(likers(&mut v).await, [], "nobody liked theirs");
    let (mut f, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    assert_eq!(likers(&mut f).await, [(other, 50)]);
}

/// Likes given now join those of earlier days, may move the liker up, and stay after both log in
/// again; a like refused counts for nothing.
#[tokio::test]
async fn new_likes_join_the_earlier_ones() {
    let (srv, players) = server_with(&["owner", "visitor", "rival"], |db, p| {
        plaza_with_likes(db, p[0].player_id, STORED);
        liked(db, p[1].player_id, p[0].player_id, 20_000, 5);
        liked(db, p[2].player_id, p[0].player_id, 20_000, 14);
    })
    .await;
    let [visitor, rival] = [1, 2].map(|i| players[i].0.player_id);
    let (mut o, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(likers(&mut o).await, [(rival, 14), (visitor, 5)]);

    let (mut v, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    visit(&mut v, &players[0].0).await;
    for _ in 0..10 {
        assert_eq!(like(&mut v).await.status, Status::Ok as i32);
    }
    assert_eq!(like(&mut v).await.status, Status::TipsLikesNumLimit as i32);
    let now = [(visitor, 15), (rival, 14)];
    assert_eq!(likers(&mut o).await, now);

    drop((o, v));
    let (mut o, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(likers(&mut o).await, now, "kept");
}

/// A hundred are shown at most: those who gave most, of equal ones the lower player id.
#[tokio::test]
async fn a_hundred_likers_are_shown_at_most() {
    let names: Vec<String> = (0..=103).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, p| {
        for (i, liker) in p.iter().enumerate().skip(1) {
            // 1, 2, 2, 3, 3 ... likes
            liked(
                db,
                liker.player_id,
                p[0].player_id,
                20_000,
                i as u32 / 2 + 1,
            );
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let shown = likers(&mut c).await;
    let mut all: Vec<(u32, u32)> = (players.iter().enumerate().skip(1))
        .map(|(i, (p, _))| (p.player_id, i as u32 / 2 + 1))
        .collect();
    all.sort_by_key(|(player, likes)| (std::cmp::Reverse(*likes), *player));
    assert_eq!(all.len(), 103);
    assert_eq!(shown, all[..100]);
}
