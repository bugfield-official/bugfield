//! Server mail reaches online players at once and offline ones at their next login; its items
//! are claimed into the bag once; read mail can be deleted; up to 30 mails are kept.

use bugfield::proto::pb::{self, MailOperateType as Op, MailState};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, OutboxMail, System};

use crate::common::{Client, login, next_named, server, server_with};

async fn operate(c: &mut Client, op: Op, mail_id: u32) -> pb::OperateMailsRsp {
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
