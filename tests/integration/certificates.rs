//! Promotion Certificates past a Salvager's last star turn into Stardust (game::certificates):
//! as they come in, when the last star leaves some over, and at login for what is held.

use bugfield::proto::pb::MailOperateType as Op;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::Db;

use crate::common::{
    Client, Frame, game_data, give, login_main, mail_titled, next_named, queue_items, server_with,
};
use crate::mail::operate;

const SSR: u32 = 102_004;
const SR: u32 = 101_001;
const STARDUST: u32 = 111;
const GOLD: u32 = 101;

fn certificate(id: u32) -> u32 {
    game_data().characters[&id].repeat_item
}

/// What the last star of a Salvager costs in certificates.
fn last_star(id: u32) -> i64 {
    let cfg = &game_data().characters[&id];
    let cost = &cfg.stars[cfg.stars.keys().max().unwrap()];
    cost.iter().find(|c| c.0 == cfg.repeat_item).unwrap().1
}

fn owns(db: &Db, player: u32, id: u32, star: u32) {
    let ch = pb::Character {
        character_id: id,
        level: 30,
        star,
        ..Default::default()
    };
    db.put_character(player, id, &ch.encode_to_vec()).unwrap();
}

/// How many of an item the whole bag of a login holds.
fn held(frames: &[Frame], item: u32) -> i64 {
    let bag: pb::PackNotice = (frames.iter())
        .find(|f| f.name == "PackNotice")
        .expect("the login's bag")
        .msg();
    count(&bag.items, item).unwrap_or(0)
}

/// How many of an item a list holds, over all its lines (a mail pays each of its own).
fn count(items: &[pb::ItemDetail], item: u32) -> Option<i64> {
    (items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .filter(|i| i.item_id == item)
        .map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => b.num,
            _ => 1,
        })
        .reduce(|a, b| a + b)
}

async fn star_up(c: &mut Client, char_id: u32) -> pb::CharacterStarUpRsp {
    c.send(&pb::CharacterStarUpReq { char_id }).await;
    next_named(c, "CharacterStarUpRsp").await.msg()
}

#[test]
fn the_tables_say_eight_stardust_for_an_ssr_and_three_for_an_sr() {
    let data = game_data();
    assert_eq!(data.items.quality(SSR), 4);
    assert_eq!(data.items.quality(SR), 3);
    assert_eq!(data.gacha.certificate_pay(4), Some((STARDUST, 8)));
    assert_eq!(data.gacha.certificate_pay(3), Some((STARDUST, 3)));
    // Every Salvager's certificate has a worth, and no two share one.
    let mut seen = std::collections::HashSet::new();
    for cfg in data.characters.values().filter(|c| c.repeat_item != 0) {
        let quality = data.items.quality(cfg.id);
        assert!(data.gacha.certificate_pay(quality).is_some(), "{}", cfg.id);
        assert!(seen.insert(cfg.repeat_item), "{} shares its own", cfg.id);
    }
}

/// What a player holds from before is paid at login, once; what can still be used stays.
#[tokio::test]
async fn certificates_held_past_the_last_star_are_paid_at_login_once() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let p = rows[0].player_id;
        owns(db, p, SSR, 5);
        owns(db, p, SR, 5);
        owns(db, p, 102_001, 4);
        give(db, p, certificate(SSR), 4);
        give(db, p, certificate(SR), 7);
        give(db, p, certificate(102_001), 6);
        give(db, p, certificate(103_001), 2); // Not theirs yet
        give(db, p, STARDUST, 100);
    })
    .await;
    for login in ["the first", "the second"] {
        let (_c, _, frames) = login_main(srv.gate, &players[0].0, &players[0].1).await;
        assert_eq!(held(&frames, certificate(SSR)), 0, "{login}");
        assert_eq!(held(&frames, certificate(SR)), 0, "{login}");
        assert_eq!(held(&frames, STARDUST), 100 + 4 * 8 + 7 * 3, "{login}");
        assert_eq!(held(&frames, certificate(102_001)), 6, "star 4: {login}");
        assert_eq!(held(&frames, certificate(103_001)), 2, "none: {login}");
    }
}

/// The last star's own reply lists what the certificates left over came to.
#[tokio::test]
async fn the_last_star_pays_what_is_left_over() {
    for left in [0, 1, 5] {
        let (srv, players) = server_with(&["a"], |db, rows| {
            let p = rows[0].player_id;
            owns(db, p, SSR, 4);
            give(db, p, certificate(SSR), last_star(SSR) + left);
            give(db, p, GOLD, 1_000_000);
        })
        .await;
        let (mut c, _, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
        let r = star_up(&mut c, SSR).await;
        assert_eq!((r.status, r.star), (Status::Ok as i32, 5));
        let paid = (left > 0).then_some(left * 8);
        assert_eq!(count(&r.items, STARDUST), paid, "{left} left");
        let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        assert_eq!(count(&bag.items, certificate(SSR)), Some(0), "{left} left");
        assert_eq!(count(&bag.items, STARDUST), paid, "{left} left");
    }
}

/// A star before the last leaves the rest for the next.
#[tokio::test]
async fn a_star_before_the_last_keeps_the_rest() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let p = rows[0].player_id;
        owns(db, p, SSR, 3);
        give(db, p, certificate(SSR), 50);
        give(db, p, GOLD, 1_000_000);
    })
    .await;
    let (mut c, _, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let r = star_up(&mut c, SSR).await;
    assert_eq!((r.status, r.star), (Status::Ok as i32, 4));
    assert!(r.items.is_empty());
    let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert!(count(&bag.items, certificate(SSR)).unwrap() > 0);
    assert_eq!(count(&bag.items, STARDUST), None);
}

/// A promotion that is refused changes nothing.
#[tokio::test]
async fn a_refused_promotion_pays_nothing() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let p = rows[0].player_id;
        owns(db, p, SSR, 4);
        give(db, p, certificate(SSR), last_star(SSR) - 1);
        give(db, p, GOLD, 1_000_000);
    })
    .await;
    let (mut c, _, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let r = star_up(&mut c, SSR).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32);
    drop(c);
    let (_c, _, frames) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, certificate(SSR)), last_star(SSR) - 1);
    assert_eq!(held(&frames, STARDUST), 0);
}

/// Certificates in a mail: Stardust for a Salvager with every star, themselves for the others.
#[tokio::test]
async fn certificates_that_come_in_come_as_stardust_only_past_the_last_star() {
    let stars = [None, Some(4), Some(5)];
    let (srv, players) = server_with(&["lacks", "four", "five"], |db, rows| {
        for (row, star) in rows.iter().zip(stars) {
            if let Some(star) = star {
                owns(db, row.player_id, SSR, star);
            }
        }
        queue_items(
            db,
            "A birthday",
            &format!("{}:2,{STARDUST}:1", certificate(SSR)),
        );
    })
    .await;
    for ((name, token), star) in players.iter().zip(stars) {
        let (mut c, _, _) = login_main(srv.gate, name, token).await;
        let mail = mail_titled(&mut c, "A birthday").await;
        let r = operate(&mut c, Op::Claim, mail.mail_id).await;
        assert_eq!(r.status, Status::Ok as i32, "star {star:?}");
        let (certificates, stardust) = match star {
            Some(5) => (None, 2 * 8 + 1),
            _ => (Some(2), 1),
        };
        let got = &r.claim_result;
        assert_eq!(count(got, certificate(SSR)), certificates, "star {star:?}");
        assert_eq!(count(got, STARDUST), Some(stardust), "star {star:?}");
        drop(c);
        let (_c, _, frames) = login_main(srv.gate, name, token).await;
        let kept = certificates.unwrap_or(0);
        assert_eq!(held(&frames, certificate(SSR)), kept, "star {star:?}");
        assert_eq!(held(&frames, STARDUST), stardust, "star {star:?}");
    }
}
