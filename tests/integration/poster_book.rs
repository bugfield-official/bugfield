//! The Imprint Catalog: a poster opens its entry the first time the player gets it (a pull, a
//! mail), once; an open entry pays 10 Starstones once; posters had before the catalog was kept
//! open theirs at login. Hidden entries never open.

use std::collections::{BTreeMap, BTreeSet};

use bugfield::gamedata::shop::STARSTONE;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, OutboxMail, System};

use crate::common::{
    Client, game_data, give, give_poster, held, login, next_named, reply_named, server_with,
};

const TICKET: u32 = 104;
const REGULAR: u32 = 2000;
const NOT_REWARD: i32 = pb::RewardStatus::NotReward as i32;
const REWARD: i32 = pb::RewardStatus::Reward as i32;
/// A shown entry and its poster (same id), and a hidden one.
const SHOWN: u32 = 10_010;
const OTHER_SHOWN: u32 = 10_030;
const HIDDEN: u32 = 10_020;

/// The open entries and their states.
async fn book(c: &mut Client) -> BTreeMap<u32, i32> {
    c.send(&pb::PosterIllustrationListReq {}).await;
    let r: pb::PosterIllustrationListRsp = reply_named(c, "PosterIllustrationListRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    (r.poster_illustrations.iter())
        .map(|e| (e.poster_illustration_id, e.status))
        .collect()
}

async fn claim(c: &mut Client, id: u32) -> pb::PosterIllustrationRewardRsp {
    c.send(&pb::PosterIllustrationRewardReq {
        poster_illustration_id: id,
    })
    .await;
    reply_named(c, "PosterIllustrationRewardRsp").await.msg()
}

/// An entry as the database keeps it (in `server_with`'s prepare).
fn open(db: &Db, player_id: u32, id: u32, status: i32) {
    let e = pb::PosterIllustration {
        poster_illustration_id: id,
        status,
    };
    db.put_record(
        player_id,
        System::PosterBook,
        0,
        id.into(),
        &e.encode_to_vec(),
    )
    .unwrap();
}

#[test]
fn every_poster_opens_its_own_shown_entry() {
    let posters = &game_data().posters;
    assert_eq!(posters.opens(SHOWN), Some(SHOWN));
    assert_eq!(posters.opens(HIDDEN), None, "hidden: opens nothing");
    assert!(posters.is_entry(HIDDEN), "but is an entry");
    assert!(!posters.is_entry(0));
    let opens: Vec<(u32, u32)> = posters.openers().collect();
    assert_eq!(opens.len(), 112, "171 posters, 59 hidden");
    assert!(opens.iter().all(|(item, entry)| item == entry));
}

/// Pulled posters open their entries, not yet rewarded; a duplicate opens nothing more, a
/// hidden one nothing at all.
#[tokio::test]
async fn pulled_imprints_open_their_entries_once() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, TICKET, 50)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        book(&mut c).await,
        BTreeMap::new(),
        "a new player's catalog is empty"
    );
    let mut pulled = Vec::new();
    for _ in 0..5 {
        c.send(&pb::GachaReq {
            gacha_id: REGULAR,
            is_single: false,
        })
        .await;
        let r: pb::GachaRsp = reply_named(&mut c, "GachaRsp").await.msg();
        assert_eq!(r.status, Status::Ok as i32);
        pulled.extend(
            (r.items.iter().filter_map(|d| d.main_item.as_ref()))
                .filter(|m| m.item_tag == pb::EBagItemTag::Poster as i32)
                .map(|m| m.item_id),
        );
    }
    let distinct: BTreeSet<u32> = pulled.iter().copied().collect();
    assert!(
        distinct.len() < pulled.len(),
        "50 pulls hold a duplicate imprint"
    );
    let want: BTreeMap<u32, i32> = (distinct.iter())
        .filter_map(|&p| game_data().posters.opens(p))
        .map(|e| (e, NOT_REWARD))
        .collect();
    assert!(!want.is_empty());
    assert_eq!(book(&mut c).await, want);
}

/// A poster claimed from a mail opens its entry too.
#[tokio::test]
async fn a_mailed_imprint_opens_its_entry() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mail = OutboxMail {
        player_id: Some(players[0].0.player_id),
        sender: "Bugfield".into(),
        title: "Imprints".into(),
        content: String::new(),
        items: format!("{SHOWN}:1,{HIDDEN}:1"),
        keep_days: 30,
        template: None,
    };
    srv.store
        .call(move |db| db.queue_mail(&mail))
        .await
        .unwrap();
    let mail = next_named(&mut c, "ReceiveMailNotice")
        .await
        .msg::<pb::ReceiveMailNotice>()
        .mail
        .unwrap();
    c.send(&pb::OperateMailsReq {
        operate_type: pb::MailOperateType::Claim as i32,
        mail_id: mail.mail_id,
    })
    .await;
    let r: pb::OperateMailsRsp = reply_named(&mut c, "OperateMailsRsp").await.msg();
    assert_eq!(r.claim_result.len(), 2);
    assert_eq!(book(&mut c).await, [(SHOWN, NOT_REWARD)].into());
}

/// An open entry pays 10 Starstones once and is then Reward; the list says so.
#[tokio::test]
async fn an_open_entry_pays_ten_starstones_once() {
    let (srv, players) = server_with(&["a"], |db, p| {
        open(db, p[0].player_id, SHOWN, NOT_REWARD);
        give(db, p[0].player_id, STARSTONE, 5);
    })
    .await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, STARSTONE), 5);
    let r = claim(&mut c, SHOWN).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        r.poster_illustration,
        Some(pb::PosterIllustration {
            poster_illustration_id: SHOWN,
            status: REWARD,
        })
    );
    let paid: Vec<(u32, i64)> = (r.items.iter().filter_map(|d| d.main_item.as_ref()))
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (m.item_id, b.num),
            _ => (m.item_id, 0),
        })
        .collect();
    assert_eq!(paid, [(STARSTONE, 10)]);
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(
        crate::common::held_in(&pack, STARSTONE),
        15,
        "the new total"
    );

    assert_eq!(book(&mut c).await, [(SHOWN, REWARD)].into());
    assert_eq!(
        claim(&mut c, SHOWN).await.status,
        Status::PosterIllustrationRewarded as i32,
        "once"
    );
}

/// Refusals pay nothing: no entry named or no such entry is BAD_REQ, a hidden entry or a shown
/// one not open is POSTER_ILLUSTRATION_NOT_ACTIVE, and one already rewarded is
/// POSTER_ILLUSTRATION_REWARDED.
#[tokio::test]
async fn claims_are_refused_for_entries_not_open_or_rewarded() {
    let (srv, players) = server_with(&["a"], |db, p| {
        open(db, p[0].player_id, SHOWN, REWARD);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (id, status, why) in [
        (0, Status::BadReq, "none named"),
        (999_999, Status::BadReq, "no such entry"),
        (HIDDEN, Status::PosterIllustrationNotActive, "hidden"),
        (OTHER_SHOWN, Status::PosterIllustrationNotActive, "not open"),
        (SHOWN, Status::PosterIllustrationRewarded, "rewarded"),
    ] {
        let r = claim(&mut c, id).await;
        assert_eq!(r.status, status as i32, "{why}");
        assert_eq!((r.poster_illustration, r.items.len()), (None, 0), "{why}");
    }
    assert!(c.silent(300).await, "no bag change");
    assert_eq!(book(&mut c).await, [(SHOWN, REWARD)].into(), "unchanged");
}

/// At login, posters held or had before (from before the catalog was kept) open their entries;
/// entries already open keep their state, a hidden poster opens nothing, and a second login
/// changes nothing.
#[tokio::test]
async fn imprints_had_before_open_their_entries_at_login() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give_poster(db, pid, SHOWN, 7001); // Held, its entry rewarded already
        give_poster(db, pid, OTHER_SHOWN, 7002); // Held, no entry
        give_poster(db, pid, HIDDEN, 7003);
        open(db, pid, SHOWN, REWARD);
        // Had once, no longer held.
        db.put_record(pid, System::CollectedItems, 0, 10_040, &[])
            .unwrap();
    })
    .await;
    let want: BTreeMap<u32, i32> = [
        (SHOWN, REWARD),
        (OTHER_SHOWN, NOT_REWARD),
        (10_040, NOT_REWARD),
    ]
    .into();
    for _ in 0..2 {
        let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
        assert_eq!(book(&mut c).await, want);
    }
}
