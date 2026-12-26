//! Server mail reaches online players at once and offline ones at their next login; its items
//! are claimed into the bag once; read mail can be deleted; up to 30 mails are kept; one with an
//! item the tables lack is held back.

use bugfield::log::unix_now;
use bugfield::proto::pb::{self, MailOperateType as Op, MailState};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, OutboxMail, System};

use crate::common::{
    Client, Frame, TestServer, game_data, held, login, login_main, login_pack, mail_titled,
    next_named, queue_items, server, server_with,
};

pub async fn operate(c: &mut Client, op: Op, mail_id: u32) -> pb::OperateMailsRsp {
    c.send(&pb::OperateMailsReq {
        operate_type: op as i32,
        mail_id,
    })
    .await;
    next_named(c, "OperateMailsRsp").await.msg()
}

#[tokio::test]
async fn mail_for_everyone_is_delivered_and_claimed() {
    let (srv, players) = server(&["online", "away"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mail = OutboxMail {
        player_id: None,
        sender: "Bugfield".into(),
        title: "Welcome".into(),
        content: "A gift".into(),
        items: "101:100".into(),
        keep_days: 30,
        template: None,
    };
    srv.store
        .call(move |db| db.queue_mail(&mail))
        .await
        .unwrap();

    let got = next_named(&mut c, "ReceiveMailNotice")
        .await
        .msg::<pb::ReceiveMailNotice>()
        .mail
        .unwrap();
    assert_eq!((got.title.as_str(), got.items.len()), ("Welcome", 1));

    let read = operate(&mut c, Op::Read, got.mail_id).await;
    assert_eq!(
        read.mails[0].mail_state,
        MailState::Unclaim as i32,
        "it holds items"
    );
    let claim = operate(&mut c, Op::Claim, got.mail_id).await;
    assert_eq!(claim.claim_result.len(), 1);
    assert_eq!(claim.mails[0].mail_state, MailState::Claimed as i32);
    assert_eq!(
        operate(&mut c, Op::ClaimAll, 0).await.status,
        Status::MailNoReward as i32,
        "once"
    );
    let deleted = operate(&mut c, Op::DeleteAllReaded, 0).await;
    assert_eq!(deleted.deleted_mail_ids, [got.mail_id]);
    assert_eq!(
        operate(&mut c, Op::Read, got.mail_id).await.status,
        Status::MailNotExist as i32
    );

    // The offline player finds it at login.
    let (mut away, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    away.send(&pb::GetMailsReq::default()).await;
    let box_ = next_named(&mut away, "GetMailsRsp")
        .await
        .msg::<pb::GetMailsRsp>();
    assert!(box_.mails.iter().any(|m| m.title == "Welcome"));
}

/// One of the game's templates sent from the outbox (what the dashboard's Mails card sends).
///
/// It has the template's model with TEXT_ID content (its blanks), no title or sender of its
/// own, and is kept for the template's days (0: until deleted); an imprint among its items is
/// claimed as a new one. A plain mail beside it keeps model 0 and TEXT, and a template kept 60
/// days says so. The offline player gets it at login.
#[tokio::test]
async fn a_template_mail_shows_the_games_text_and_gives_its_items() {
    let (srv, players) = server(&["online", "away"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let template = |player_id: Option<u32>| OutboxMail {
        player_id,
        sender: String::new(),
        title: String::new(),
        content: "a_b".into(),
        items: "11200:1,101:5".into(),
        keep_days: 0,
        template: Some(14),
    };
    let plain = OutboxMail {
        player_id: Some(players[0].0.player_id),
        sender: "Bugfield".into(),
        title: "Plain".into(),
        content: "text".into(),
        items: String::new(),
        keep_days: 30,
        template: None,
    };
    // A template kept for days: Happy birthday, Captain. (16, 60 days).
    let birthday = OutboxMail {
        content: String::new(),
        items: String::new(),
        keep_days: 60,
        template: Some(16),
        ..template(Some(players[0].0.player_id))
    };
    let (a, b) = (template(None), plain);
    srv.store
        .call(move |db| {
            db.queue_mail(&a)?;
            db.queue_mail(&b)?;
            db.queue_mail(&birthday)
        })
        .await
        .unwrap();

    let mut got = Vec::new();
    for _ in 0..3 {
        got.push(
            next_named(&mut c, "ReceiveMailNotice")
                .await
                .msg::<pb::ReceiveMailNotice>()
                .mail
                .unwrap(),
        );
    }
    got.sort_by_key(|m| m.model_id);
    let (plain, tpl, birthday) = (&got[0], &got[1], &got[2]);
    assert_eq!(
        (
            birthday.model_id,
            birthday.overdue_day,
            birthday.items.len()
        ),
        (16, 60, 0),
        "kept for its days, no items"
    );
    assert_eq!(
        (plain.model_id, plain.content_type, plain.title.as_str()),
        (0, pb::MailContentType::Text as i32, "Plain")
    );
    assert_eq!(
        (
            tpl.model_id,
            tpl.content_type,
            tpl.content.as_str(),
            tpl.overdue_day
        ),
        (14, pb::MailContentType::TextId as i32, "a_b", 0)
    );
    assert_eq!((tpl.title.as_str(), tpl.sender.as_str()), ("", ""));

    let claim = operate(&mut c, Op::Claim, tpl.mail_id).await;
    assert_eq!(claim.status, Status::Ok as i32);
    let ids: Vec<u32> = claim
        .claim_result
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect();
    assert!(
        ids.contains(&11_200) && ids.contains(&101),
        "claimed: {ids:?}"
    );
    let poster = claim
        .claim_result
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .find(|m| m.item_id == 11_200)
        .unwrap();
    assert!(
        matches!(poster.item, Some(pb::item_info::Item::Poster(_))),
        "an imprint, a new one: {poster:?}"
    );

    let (mut away, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    away.send(&pb::GetMailsReq::default()).await;
    let box_ = next_named(&mut away, "GetMailsRsp")
        .await
        .msg::<pb::GetMailsRsp>();
    assert!(
        box_.mails
            .iter()
            .any(|m| m.model_id == 14 && m.content == "a_b")
    );
}

/// Mails 1..=n in the player's mailbox, read; the odd ones hold 100 gold.
fn mailbox(db: &Db, pid: u32, n: u32) {
    for mail_id in 1..=n {
        let items = if mail_id % 2 == 1 {
            vec![pb::BaseItem {
                item_id: 101,
                num: 100,
            }]
        } else {
            vec![]
        };
        let state = if items.is_empty() {
            MailState::Readed
        } else {
            MailState::Unclaim
        };
        let m = pb::MailBriefData {
            mail_id,
            mail_state: state as i32,
            title: format!("mail {mail_id}"),
            overdue_day: 30,
            send_time: bugfield::log::unix_now(),
            items,
            ..Default::default()
        };
        db.put_record(pid, System::Mails, 0, mail_id.into(), &m.encode_to_vec())
            .unwrap();
    }
}

/// Characters sent to everyone: one the player lacks joins, at level 1 with its own weapon; one
/// they have stays as it is and pays as a duplicate: under 5 stars, 3 of its Promotion
/// Certificates and 16 Stardust (an SSR); at 5 stars, 40 Stardust. Once each. The notice after
/// the claim shows them whole.
#[tokio::test]
async fn characters_in_a_mail_join_or_pay_as_duplicates() {
    const SENT: [u32; 2] = [101_004, 301_004];
    const STARDUST: u32 = 111;
    let stars = [None, Some(1), Some(5)];
    let (srv, players) = server_with(&["lacks", "has", "full"], |db, rows| {
        for (row, star) in rows.iter().zip(stars) {
            let Some(star) = star else { continue };
            for id in SENT {
                let ch = pb::Character {
                    character_id: id,
                    level: 30,
                    star,
                    ..Default::default()
                };
                db.put_character(row.player_id, id, &ch.encode_to_vec())
                    .unwrap();
            }
        }
        queue_items(db, "New friends", "101004:1,301004:1");
    })
    .await;
    let count = |items: &[pb::ItemInfo]| -> Vec<(u32, i64)> {
        (items.iter())
            .map(|i| match &i.item {
                Some(pb::item_info::Item::BaseItem(b)) => (i.item_id, b.num),
                _ => (i.item_id, 1),
            })
            .collect()
    };
    for ((p, token), star) in players.iter().zip(stars) {
        let (mut c, _, _) = login_main(srv.gate, p, token).await;
        let mail = mail_titled(&mut c, "New friends").await;
        let r = operate(&mut c, Op::Claim, mail.mail_id).await;
        assert_eq!(r.status, Status::Ok as i32, "star {star:?}");
        assert_eq!(r.claim_result.len(), SENT.len());
        for (d, id) in r.claim_result.iter().zip(SENT) {
            let certificate = game_data().characters[&id].repeat_item;
            let (certificates, stardust) = match star {
                None => (vec![], vec![]),
                Some(5) => (vec![], vec![(STARDUST, 40)]),
                Some(_) => (vec![(certificate, 3)], vec![(STARDUST, 16)]),
            };
            assert_eq!(d.main_item.as_ref().unwrap().item_id, id);
            assert_eq!(count(&d.transformed_item), certificates, "star {star:?}");
            assert_eq!(count(&d.extras), stardust, "star {star:?}");
        }
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        assert_eq!(
            pack.items[..SENT.len()],
            r.claim_result[..],
            "star {star:?}"
        );
        if star.is_none() {
            for d in &pack.items[..SENT.len()] {
                let Some(pb::item_info::Item::Character(ch)) = &d.main_item.as_ref().unwrap().item
                else {
                    panic!("a whole character");
                };
                assert_eq!((ch.level, ch.equipment_presets.len()), (1, 3));
            }
        }
        let again = operate(&mut c, Op::Claim, mail.mail_id).await;
        assert_eq!(again.status, Status::MailNoReward as i32, "once");
        drop(c);

        let (_c, main, _) = login_main(srv.gate, p, token).await;
        for id in SENT {
            let held: Vec<_> = (main.characters.iter())
                .filter(|ch| ch.character_id == id)
                .collect();
            assert_eq!(held.len(), 1, "character {id}, star {star:?}");
            let level = if star.is_some() { 30 } else { 1 };
            assert_eq!(held[0].level, level, "character {id}, star {star:?}");
            if star.is_none() {
                assert_ne!(held[0].equipment_presets[0].weapon, 0, "its own weapon");
            }
        }
    }
}

/// The weapons, armor pieces and attachments among these items, whole.
fn gear(items: &[pb::ItemDetail]) -> Vec<pb::item_info::Item> {
    use pb::item_info::Item as Kind;
    (items.iter())
        .filter_map(|d| d.main_item.as_ref()?.item.clone())
        .filter(|i| matches!(i, Kind::Weapon(_) | Kind::Armor(_) | Kind::Inscription(_)))
        .collect()
}

/// All gear a player holds, as the game asks for it: the weapons, the armor, and the login bag's
/// attachments.
async fn gear_held(c: &mut Client, login: &[Frame]) -> Vec<pb::item_info::Item> {
    use pb::item_info::Item as Kind;
    c.send(&pb::GetWeaponReq::default()).await;
    let weapons: pb::GetWeaponRsp = next_named(c, "GetWeaponRsp").await.msg();
    c.send(&pb::GetArmorReq::default()).await;
    let armor: pb::GetArmorRsp = next_named(c, "GetArmorRsp").await.msg();
    let attachments = gear(&login_pack(login).items)
        .into_iter()
        .filter(|i| matches!(i, Kind::Inscription(_)));
    (weapons.weapons.into_iter().map(Kind::Weapon))
        .chain(armor.armors.into_iter().map(Kind::Armor))
        .chain(attachments)
        .collect()
}

/// Weapons, armor and attachments in a mail: each copy of a weapon is one of its own, the
/// copies of an attachment are its levels. The reply, the bag's notice after it and the next
/// login show the same ones.
#[tokio::test]
async fn equipment_in_a_mail_is_new_and_whole() {
    use pb::item_info::Item as Kind;
    const WEAPON: u32 = 1_101_305;
    const ARMOR: u32 = 2_111_001;
    const ATTACHMENT: u32 = 20_001;
    let (srv, players) = server_with(&["a"], |db, _| {
        queue_items(db, "Gear", &format!("{WEAPON}:2,{ARMOR}:1,{ATTACHMENT}:2"));
        queue_items(db, "More", &format!("{ATTACHMENT}:1"));
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, before) = login(srv.gate, p, token).await;
    let had = gear_held(&mut c, &before).await;

    let mail = mail_titled(&mut c, "Gear").await;
    let r = operate(&mut c, Op::Claim, mail.mail_id).await;
    assert_eq!(r.status, Status::Ok as i32);
    let got = gear(&r.claim_result);
    let [
        Kind::Weapon(first),
        Kind::Weapon(second),
        Kind::Armor(armor),
        Kind::Inscription(attachment),
    ] = &got[..]
    else {
        panic!("two weapons, an armor piece and an attachment: {got:?}");
    };
    assert_ne!(first.instance_id, second.instance_id, "each its own");
    for w in [first, second] {
        assert_eq!((w.weapon_id, w.star, w.wearer_id), (WEAPON, 1, 0));
        assert!(w.level > 0 && w.attack > 0, "rolled: {w:?}");
    }
    assert_eq!((armor.armor_id, armor.wearer_id), (ARMOR, 0));
    assert!(armor.level > 0 && armor.main_property_val > 0, "rolled");
    assert_eq!(
        (attachment.inscription_id, attachment.level),
        (ATTACHMENT, 2)
    );
    for new in &got {
        assert!(!had.contains(new), "new: {new:?}");
    }
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    let shown = gear(&pack.items);
    for new in &got {
        assert!(shown.contains(new), "in the bag's notice: {new:?}");
    }
    let again = operate(&mut c, Op::Claim, mail.mail_id).await;
    assert_eq!(again.status, Status::MailNoReward as i32, "once");

    // One more of the attachment is a level more.
    let more = mail_titled(&mut c, "More").await;
    let r = operate(&mut c, Op::Claim, more.mail_id).await;
    let raised = Kind::Inscription(pb::Inscription {
        level: 3,
        ..*attachment
    });
    assert_eq!(gear(&r.claim_result), std::slice::from_ref(&raised));

    drop(c);
    let (mut c, after) = login(srv.gate, p, token).await;
    let kept = gear_held(&mut c, &after).await;
    assert_eq!(kept.len(), had.len() + 4);
    for new in got[..3].iter().chain([&raised]) {
        assert!(kept.contains(new), "kept: {new:?}");
    }
}

/// A mail with something the server cannot give (a pet) gives nothing and stays unclaimed.
#[tokio::test]
async fn a_mail_with_a_pet_is_not_claimed_in_part() {
    let pet = game_data().items.first_of_tag(pb::EBagItemTag::Pet as i32);
    let items = format!("{GOLD}:5,{}:1", pet.expect("a pet"));
    let (srv, players) = server_with(&["a"], |db, _| queue_items(db, "Pet", &items)).await;
    let (p, token) = &players[0];
    let gold = |frames: &[Frame]| held(frames, GOLD);
    let (mut c, before) = login(srv.gate, p, token).await;
    let mail = mail_titled(&mut c, "Pet").await;
    let r = operate(&mut c, Op::Claim, mail.mail_id).await;
    assert_eq!(r.status, Status::ItemGetFail as i32);
    let mail = mail_titled(&mut c, "Pet").await;
    assert_ne!(mail.mail_state, MailState::Claimed as i32);
    drop(c);
    let (_c, after) = login(srv.gate, p, token).await;
    assert_eq!(gold(&after), gold(&before), "nothing of it");
}

/// An item no table has, as one a content update took out.
const UNKNOWN: u32 = 19_910;
const GOLD: u32 = 101;

/// A mail in the player's mailbox with these items.
fn mail_with(db: &Db, pid: u32, mail_id: u32, state: MailState, items: &[u32]) {
    let m = pb::MailBriefData {
        mail_id,
        mail_state: state as i32,
        title: format!("mail {mail_id}"),
        send_time: unix_now(),
        items: (items.iter())
            .map(|&item_id| pb::BaseItem { item_id, num: 5 })
            .collect(),
        ..Default::default()
    };
    put_mail(db, pid, &m);
}

fn put_mail(db: &Db, pid: u32, m: &pb::MailBriefData) {
    db.put_record(pid, System::Mails, 0, m.mail_id.into(), &m.encode_to_vec())
        .unwrap();
}

async fn listed(c: &mut Client) -> Vec<u32> {
    c.send(&pb::GetMailsReq::default()).await;
    let r: pb::GetMailsRsp = next_named(c, "GetMailsRsp").await.msg();
    r.mails.iter().map(|m| m.mail_id).collect()
}

/// The mails kept in the database: their ids and what they hold.
async fn stored(srv: &TestServer, pid: u32) -> Vec<(i64, Vec<u8>)> {
    let rows = srv.store.call(move |db| db.records(pid, System::Mails));
    let rows = rows.await.unwrap().into_iter();
    rows.map(|(_, id, data)| (id, data)).collect()
}

/// A mail with an item the tables lack would hide the mails after it in the client: it is not
/// listed, whatever its state and wherever the item stands in it, and is no mail to a request.
/// It stays stored as it was, to be listed once the tables have the item.
#[tokio::test]
async fn a_mail_with_an_unknown_item_is_held_back() {
    assert!(game_data().items.tag(UNKNOWN).is_none());
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        mail_with(db, pid, 1, MailState::Unread, &[UNKNOWN]);
        mail_with(db, pid, 2, MailState::Claimed, &[GOLD, UNKNOWN]);
        let whole = pb::ItemInfo {
            item_id: UNKNOWN,
            ..Default::default()
        };
        put_mail(
            db,
            pid,
            &pb::MailBriefData {
                mail_id: 3,
                send_time: unix_now(),
                reward: vec![pb::ItemDetail {
                    main_item: Some(whole),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        mail_with(db, pid, 4, MailState::Unread, &[GOLD]);
        mail_with(db, pid, 5, MailState::Unread, &[]);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let before = stored(&srv, p.player_id).await;
    assert_eq!(before.len(), 5);
    assert_eq!(listed(&mut c).await, [4, 5]);
    for op in [Op::Read, Op::Claim, Op::Collect] {
        let status = operate(&mut c, op, 1).await.status;
        assert_eq!(status, Status::MailNotExist as i32, "{op:?}");
    }
    let deleted = operate(&mut c, Op::DeleteAllReaded, 0).await;
    assert!(deleted.deleted_mail_ids.is_empty(), "nor the claimed one");
    assert_eq!(stored(&srv, p.player_id).await, before);
}

/// One sent to a player who is online comes without a notice; the next mail comes as ever.
#[tokio::test]
async fn a_mail_held_back_is_not_told_of() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    for (title, item) in [("Unknown", UNKNOWN), ("Gold", GOLD)] {
        let queued = srv.store.call(move |db| {
            queue_items(db, title, &format!("{item}:1"));
            Ok(())
        });
        queued.await.unwrap();
    }
    let told: pb::ReceiveMailNotice = next_named(&mut c, "ReceiveMailNotice").await.msg();
    assert_eq!(told.mail.unwrap().title, "Gold");
    assert_eq!(listed(&mut c).await.len(), 1);
    assert_eq!(stored(&srv, p.player_id).await.len(), 2);
}

/// Held back or not, a mail goes once its days are over.
#[tokio::test]
async fn a_mail_held_back_expires_as_any() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let old = pb::MailBriefData {
            mail_id: 1,
            send_time: unix_now() - 31 * 86_400,
            overdue_day: 30,
            items: vec![pb::BaseItem {
                item_id: UNKNOWN,
                num: 1,
            }],
            ..Default::default()
        };
        put_mail(db, rows[0].player_id, &old);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert!(listed(&mut c).await.is_empty());
    assert!(stored(&srv, p.player_id).await.is_empty());
}

/// "Claim All" pays every mail it can: one held back is passed over, one that can't be given (a
/// pet) stays unclaimed, and with nothing else left its refusal is the answer.
#[tokio::test]
async fn claim_all_pays_what_it_can() {
    let pet = game_data().items.first_of_tag(pb::EBagItemTag::Pet as i32);
    let pet = pet.expect("a pet");
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        mail_with(db, pid, 1, MailState::Unread, &[UNKNOWN]);
        mail_with(db, pid, 2, MailState::Unread, &[GOLD, pet]);
        mail_with(db, pid, 3, MailState::Unread, &[GOLD]);
        mail_with(db, pid, 4, MailState::Unclaim, &[GOLD]);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, before) = login(srv.gate, p, token).await;
    let paid = operate(&mut c, Op::ClaimAll, 0).await;
    let ids: Vec<u32> = paid.mails.iter().map(|m| m.mail_id).collect();
    assert_eq!((paid.status, ids), (Status::Ok as i32, vec![3, 4]));
    assert_eq!(paid.claim_result.len(), 2);
    let again = operate(&mut c, Op::ClaimAll, 0).await;
    assert_eq!(again.status, Status::ItemGetFail as i32, "the pet's");
    assert!(again.mails.is_empty() && again.claim_result.is_empty());
    assert_eq!(listed(&mut c).await, [2, 3, 4]);
    drop(c);
    let (_c, after) = login(srv.gate, p, token).await;
    assert_eq!(held(&after, GOLD) - held(&before, GOLD), 10, "of 3 and 4");
}

#[tokio::test]
async fn claim_all_has_nothing_when_all_is_held_back() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        mail_with(db, rows[0].player_id, 1, MailState::Unread, &[UNKNOWN]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let status = operate(&mut c, Op::ClaimAll, 0).await.status;
    assert_eq!(status, Status::MailNoReward as i32);
}

#[tokio::test]
async fn claiming_nothing_is_refused() {
    let (srv, players) = server_with(&["a"], |db, rows| mailbox(db, rows[0].player_id, 3)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let no_reward = Status::MailNoReward as i32;

    let r = operate(&mut c, Op::Claim, 2).await;
    assert_eq!(r.status, no_reward, "a mail without items");
    assert_eq!(
        operate(&mut c, Op::Claim, 9).await.status,
        Status::MailNotExist as i32
    );
    let r = operate(&mut c, Op::Claim, 1).await;
    assert_eq!((r.status, r.claim_result.len()), (Status::Ok as i32, 1));
    assert_eq!(
        operate(&mut c, Op::Claim, 1).await.status,
        no_reward,
        "claimed already"
    );

    // Claim all takes what is left (mail 3), then has nothing.
    let r = operate(&mut c, Op::ClaimAll, 0).await;
    let ids: Vec<u32> = r.mails.iter().map(|m| m.mail_id).collect();
    assert_eq!((r.status, ids), (Status::Ok as i32, vec![3]));
    assert_eq!(operate(&mut c, Op::ClaimAll, 0).await.status, no_reward);
}

#[tokio::test]
async fn a_mailbox_keeps_thirty_mails() {
    let (srv, players) = server_with(&["a"], |db, rows| mailbox(db, rows[0].player_id, 32)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for id in 1..=30 {
        let r = operate(&mut c, Op::Collect, id).await;
        assert_eq!(
            (r.status, r.collect_status),
            (Status::Ok as i32, true),
            "mail {id}"
        );
    }
    assert_eq!(
        operate(&mut c, Op::Collect, 31).await.status,
        Status::MailCollectNumLimit as i32
    );

    // A kept one let go makes room; letting go never needs room.
    let r = operate(&mut c, Op::Collect, 5).await;
    assert_eq!((r.status, r.collect_status), (Status::Ok as i32, false));
    let r = operate(&mut c, Op::Collect, 31).await;
    assert_eq!((r.status, r.collect_status), (Status::Ok as i32, true));
    assert_eq!(
        operate(&mut c, Op::Collect, 32).await.status,
        Status::MailCollectNumLimit as i32
    );

    // The refused mail is not kept: deleting read mail takes it (and 5), not the kept ones.
    operate(&mut c, Op::ClaimAll, 0).await;
    let r = operate(&mut c, Op::DeleteAllReaded, 0).await;
    let mut gone = r.deleted_mail_ids;
    gone.sort();
    assert_eq!(gone, [5, 32]);
}

/// Mail sent while its player logs in reaches them, however the two fall together, and once.
#[tokio::test]
async fn mail_sent_during_a_login_arrives() {
    const TIMES: u64 = 4;
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (p, token) = &players[0];
    for i in 0..TIMES {
        let title = format!("Mail {i}");
        let queued = title.clone();
        (srv.store)
            .call(move |db| {
                queue_items(db, &queued, "101:1");
                Ok(())
            })
            .await
            .unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(2100);
        while std::time::Instant::now() < until {
            drop(login(srv.gate, p, token).await);
        }
        let (mut c, _) = login(srv.gate, p, token).await;
        mail_titled(&mut c, &title).await;
        c.send(&pb::GetMailsReq::default()).await;
        let all = next_named(&mut c, "GetMailsRsp")
            .await
            .msg::<pb::GetMailsRsp>();
        assert_eq!(all.mails.iter().filter(|m| m.title == title).count(), 1);
    }
}
