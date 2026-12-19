//! Raising a poster's stars with its copies (game::poster_stars), with the client's request
//! {posterInstanceId, costPosterInstanceId}: the stars, the copies gone, also from the presets
//! that held them, what is refused, and what the others see.

use bugfield::proto::{Message, Status, pb};
use bugfield::store::Db;

use crate::common::{
    BATTLE_WEAPON_INSTANCE, CHAR, Client, SECOND, TestServer, auto_join, enter_field, login,
    login_main, next_named, reply_named, server_with,
};

/// Posters of the table: two with five stars, one with a single one.
const POSTER: u32 = 10_010;
const ANOTHER: u32 = 10_030;
const ONE_STAR: u32 = 10_020;
const OK: i32 = Status::Ok as i32;

/// A poster in the bag (in `server_with`'s prepare).
fn give(db: &Db, player_id: u32, poster_id: u32, instance_id: u32, star: u32, wearer_id: u32) {
    let tag = pb::EBagItemTag::Poster as i32;
    let info = pb::ItemInfo {
        item_id: poster_id,
        item_tag: tag,
        item: Some(pb::item_info::Item::Poster(pb::PosterInstance {
            poster_id,
            instance_id,
            wearer_id,
            star,
        })),
        ..Default::default()
    };
    db.add_item(
        player_id,
        poster_id,
        tag,
        &info.encode_to_vec(),
        instance_id,
        1,
    )
    .unwrap();
}

/// A character whose presets hold these posters, the first in use.
fn wear(db: &Db, player_id: u32, character_id: u32, presets: [&[u32]; 3]) {
    let ch = pb::Character {
        character_id,
        level: 10,
        max_level: 20,
        equipment_presets: (0..)
            .zip(presets)
            .map(|(preset_index, posters)| pb::EquipmentPreset {
                preset_index,
                posters: slots(posters),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    db.put_character(player_id, character_id, &ch.encode_to_vec())
        .unwrap();
}

fn slots(posters: &[u32]) -> Vec<pb::PosterInfo> {
    (0..)
        .zip(posters)
        .map(|(poster_index, &poster_id)| pb::PosterInfo {
            poster_index,
            poster_id,
        })
        .collect()
}

async fn star_up(c: &mut Client, poster: u32, copies: &[u32]) -> pb::PosterStarUpRsp {
    c.send(&pb::PosterStarUpReq {
        poster_instance_id: poster,
        cost_poster_instance_id: copies.to_vec(),
    })
    .await;
    reply_named(c, "PosterStarUpRsp").await.msg()
}

/// The posters in the bag, as the client asks for them: (instance, stars).
async fn held(c: &mut Client) -> Vec<(u32, u32)> {
    c.send(&pb::GetPosterReq::default()).await;
    let rsp = reply_named(c, "GetPosterRsp").await;
    let mut all: Vec<(u32, u32)> = (rsp.msg::<pb::GetPosterRsp>().posters.iter())
        .map(|x| (x.instance_id, x.star))
        .collect();
    all.sort_unstable();
    all
}

/// A player with these posters (poster, instance, stars), logged in.
async fn player(posters: &'static [(u32, u32, u32)]) -> (TestServer, Login, Client) {
    let (srv, players) = server_with(&["a"], |db, rows| {
        for &(poster, instance, star) in posters {
            give(db, rows[0].player_id, poster, instance, star, 0);
        }
    })
    .await;
    let who = players.into_iter().next().unwrap();
    let (c, _) = login(srv.gate, &who.0, &who.1).await;
    (srv, who, c)
}

type Login = (bugfield::store::PlayerRow, String);

/// What the player holds, now and after logging in again.
async fn after(srv: &TestServer, who: &Login, mut c: Client) -> Vec<(u32, u32)> {
    let now = held(&mut c).await;
    drop(c);
    let (mut c, _) = login(srv.gate, &who.0, &who.1).await;
    assert_eq!(held(&mut c).await, now, "kept over a login");
    now
}

#[tokio::test]
async fn a_copy_adds_a_star() {
    let (srv, who, mut c) = player(&[(POSTER, 574, 1), (POSTER, 593, 1)]).await;
    assert_eq!(
        star_up(&mut c, 574, &[593]).await,
        pb::PosterStarUpRsp {
            status: OK,
            poster_instance_id: 574,
            cost_poster_instance_id: vec![593],
            star: 2,
            character: vec![],
        }
    );
    assert_eq!(after(&srv, &who, c).await, [(574, 2)]);
}

#[tokio::test]
async fn each_copy_adds_its_own_stars_up_to_the_most() {
    let (srv, who, mut c) = player(&[
        (POSTER, 1, 0), // Stored without stars: its first
        (POSTER, 2, 0),
        (POSTER, 3, 2),
        (POSTER, 4, 3),
        (POSTER, 5, 1),
        (POSTER, 6, 1),
    ])
    .await;
    let r = star_up(&mut c, 1, &[2, 3]).await;
    assert_eq!((r.status, r.star), (OK, 4), "1 + 1 + 2");
    let r = star_up(&mut c, 1, &[4, 5]).await;
    assert_eq!((r.status, r.star), (OK, 5), "4 + 3 + 1 is past the most");
    assert_eq!(
        star_up(&mut c, 1, &[6]).await.status,
        Status::PosterMaxStar as i32
    );
    assert_eq!(after(&srv, &who, c).await, [(1, 5), (6, 1)]);
}

#[tokio::test]
async fn refused_star_ups_change_nothing() {
    const POSTERS: &[(u32, u32, u32)] = &[
        (POSTER, 1, 1),
        (POSTER, 2, 1),
        (ANOTHER, 3, 1),
        (ONE_STAR, 4, 1),
        (ONE_STAR, 5, 1),
        (POSTER, 6, 5),
    ];
    let (srv, who, mut c) = player(POSTERS).await;
    let bad = Status::BadReq;
    for (poster, copies, want, why) in [
        (0, &[][..], bad, "an empty request"),
        (99, &[1], bad, "not the player's"),
        (BATTLE_WEAPON_INSTANCE, &[1], bad, "a weapon"),
        (1, &[], bad, "no copy"),
        (1, &[1], bad, "itself"),
        (1, &[2, 1], bad, "itself among others"),
        (1, &[2, 2], bad, "one copy twice"),
        (1, &[3], bad, "another poster"),
        (1, &[2, 3], bad, "another poster among others"),
        (1, &[2, 99], bad, "one the player lacks"),
        (1, &[BATTLE_WEAPON_INSTANCE], bad, "a weapon for a copy"),
        (4, &[5], Status::PosterMaxStar, "a poster of one star"),
        (6, &[1], Status::PosterMaxStar, "five stars"),
    ] {
        let r = star_up(&mut c, poster, copies).await;
        assert_eq!(r.status, want as i32, "{why}");
    }
    let before: Vec<(u32, u32)> = POSTERS.iter().map(|p| (p.1, p.2)).collect();
    assert_eq!(after(&srv, &who, c).await, before);
}

/// Copies worn now, worn in a preset not in use, and on another character: they leave every
/// preset, the other slots stay, and the answer names the characters that changed.
#[tokio::test]
async fn worn_copies_leave_every_preset() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, POSTER, 1, 1, CHAR);
        give(db, pid, POSTER, 2, 1, SECOND);
        give(db, pid, POSTER, 3, 1, 0);
        give(db, pid, ANOTHER, 4, 1, SECOND);
        wear(db, pid, CHAR, [&[1], &[], &[3]]);
        wear(db, pid, SECOND, [&[2, 4], &[4, 2], &[]]);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;

    let r = star_up(&mut c, 1, &[2, 3]).await;
    assert_eq!((r.status, r.star), (OK, 3));
    let kept = [
        (CHAR, [slots(&[1]), vec![], slots(&[0])]),
        (SECOND, [slots(&[0, 4]), slots(&[4, 0]), vec![]]),
    ];
    let shown = |characters: &[pb::Character]| {
        let mut all: Vec<_> = (characters.iter())
            .map(|ch| {
                let posters = |i: usize| ch.equipment_presets[i].posters.clone();
                (ch.character_id, [posters(0), posters(1), posters(2)])
            })
            .collect();
        all.sort_by_key(|(id, _)| *id);
        all
    };
    assert_eq!(shown(&r.character), kept);

    drop(c);
    let (mut c, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(shown(&main.characters), kept, "after a new login");
    assert_eq!(held(&mut c).await, [(1, 3), (4, 1)]);
}

/// The leader's poster with its new stars, and without the copy they wore, on the card of
/// those who arrive later.
#[tokio::test]
async fn others_see_the_new_stars() {
    let (srv, players) = server_with(&["a", "late"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, POSTER, 1, 1, CHAR);
        give(db, pid, POSTER, 2, 1, CHAR);
        wear(db, pid, CHAR, [&[1, 2], &[], &[]]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut late, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut c).await;
    assert_eq!(star_up(&mut c, 1, &[2]).await.status, OK);

    auto_join(&mut late, true).await;
    late.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let scene = next_named(&mut late, "SceneDataNotice").await;
    let shown = scene.msg::<pb::SceneDataNotice>().data.unwrap().players;
    let card = (shown.iter()).find(|p| p.player_id == players[0].0.player_id);
    let leader = card.unwrap().team.clone().unwrap().char1.unwrap();
    assert_eq!(
        leader.posters,
        [pb::BasePoster {
            poster_id: POSTER,
            poster_star: 2
        }]
    );
}
