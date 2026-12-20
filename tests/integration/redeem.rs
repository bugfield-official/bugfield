//! Redeem codes (game::redeem): what a code answers and the mail it brings, once a player; codes
//! that do not work; how often a player may be wrong. UseRedemptionCodeReq{code} as the client
//! sends it: the code as typed.

use bugfield::game::redeem::WRONG_TRIES;
use bugfield::log::unix_now;
use bugfield::proto::pb::{self, MailOperateType as Op, item_info::Item as Kind};
use bugfield::proto::{MsgId, Status};
use bugfield::store::{Db, RedeemCode};

use crate::common::{
    CHAR, Client, held, login, mail_titled, next_named, reply_named, server_with, try_named,
};

const CODE: &str = "XMAS2026";
const GOLD: u32 = 101;
const OK: i32 = Status::Ok as i32;
const INVALID: i32 = Status::RedemptionCodeNotExist as i32;

/// A code that works, for everyone, with 100 gold.
fn code(name: &str) -> RedeemCode {
    RedeemCode {
        code: name.into(),
        sender: "Bugfield".into(),
        title: format!("Gift {name}"),
        content: "Merry Christmas!".into(),
        items: format!("{GOLD}:100"),
        keep_days: 30,
        start_time: unix_now() - 60,
        end_time: None,
        max_uses: None,
        active: true,
    }
}

fn add(db: &Db, codes: impl IntoIterator<Item = RedeemCode>) {
    for c in codes {
        db.add_redeem_code(&c).unwrap();
    }
}

fn request(code: &str) -> pb::UseRedemptionCodeReq {
    pb::UseRedemptionCodeReq { code: code.into() }
}

async fn redeem(c: &mut Client, code: &str) -> pb::UseRedemptionCodeRsp {
    c.send(&request(code)).await;
    reply_named(c, pb::UseRedemptionCodeRsp::NAME).await.msg()
}

/// The mail the server tells the player of next, None when none comes.
async fn mail_told(c: &mut Client) -> Option<pb::MailBriefData> {
    let told = try_named(c, "ReceiveMailNotice", 2500).await?;
    told.msg::<pb::ReceiveMailNotice>().mail
}

/// The answer lists the rewards, the mail with the code's words holds them, and they are in the
/// bag once it is claimed. A second time is refused, also after a new login; another player has
/// a time of their own.
#[tokio::test]
async fn a_code_gives_its_mail_once_a_player() {
    let (srv, players) = server_with(&["a", "b"], |db, _| add(db, [code(CODE)])).await;
    let (mut c, before) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = redeem(&mut c, CODE).await;
    assert_eq!((r.status, r.code.as_str()), (OK, CODE));
    let shown = r.rewards[0].main_item.as_ref().unwrap();
    let Some(Kind::BaseItem(gold)) = &shown.item else {
        panic!("a stack: {shown:?}");
    };
    assert_eq!((r.rewards.len(), gold.item_id, gold.num), (1, GOLD, 100));

    let mail = mail_told(&mut c).await.expect("the mail");
    assert_eq!(
        (mail.title.as_str(), mail.content.as_str()),
        ("Gift XMAS2026", "Merry Christmas!")
    );
    assert_eq!((mail.sender.as_str(), mail.overdue_day), ("Bugfield", 30));
    c.send(&pb::OperateMailsReq {
        operate_type: Op::Claim as i32,
        mail_id: mail.mail_id,
    })
    .await;
    let claimed: pb::OperateMailsRsp = reply_named(&mut c, "OperateMailsRsp").await.msg();
    assert_eq!((claimed.status, claimed.claim_result.len()), (OK, 1));

    let used = Status::RedemptionCodeUsed as i32;
    let r = redeem(&mut c, CODE).await;
    assert_eq!(
        (r.status, r.code.as_str(), r.rewards.len()),
        (used, CODE, 0)
    );
    assert_eq!(mail_told(&mut c).await, None, "no second mail");
    drop(c);
    let (mut c, after) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&after, GOLD), held(&before, GOLD) + 100, "once");
    assert_eq!(redeem(&mut c, CODE).await.status, used);

    let (mut other, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(redeem(&mut other, CODE).await.status, OK);
    assert!(mail_told(&mut other).await.is_some());
}

/// Unknown, in other capitals, switched off, not started, ended, empty: all the same "Invalid
/// code", with the code as it was sent, and no mail. Spaces around a code do not count.
#[tokio::test]
async fn codes_that_do_not_work() {
    let now = unix_now();
    let (srv, players) = server_with(&["a"], |db, _| {
        add(
            db,
            [
                code("Right"),
                RedeemCode {
                    active: false,
                    ..code("Off")
                },
                RedeemCode {
                    start_time: now + 600,
                    ..code("Later")
                },
                RedeemCode {
                    end_time: Some(now - 1),
                    ..code("Ended")
                },
                RedeemCode {
                    end_time: Some(now + 600),
                    ..code("Still")
                },
            ],
        )
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for wrong in [
        "Nothing", "RIGHT", "right", "Off", "Later", "Ended", "", "  ",
    ] {
        let r = redeem(&mut c, wrong).await;
        assert_eq!(
            (r.status, r.code.as_str(), r.rewards.len()),
            (INVALID, wrong, 0),
            "{wrong:?}"
        );
    }
    assert_eq!(mail_told(&mut c).await, None);
    assert_eq!(redeem(&mut c, " Right ").await.status, OK);
    assert_eq!(redeem(&mut c, "Still").await.status, OK, "not ended yet");
}

/// A code for two players: the third is told that it is used up, one who had it that they did.
#[tokio::test]
async fn a_code_for_so_many_players() {
    let (srv, players) = server_with(&["a", "b", "late"], |db, _| {
        let two = RedeemCode {
            max_uses: Some(2),
            ..code(CODE)
        };
        add(db, [two]);
    })
    .await;
    let mut clients = Vec::new();
    for (p, token) in &players {
        clients.push(login(srv.gate, p, token).await.0);
    }
    for c in &mut clients[..2] {
        assert_eq!(redeem(c, CODE).await.status, OK);
    }
    let late = redeem(&mut clients[2], CODE).await;
    assert_eq!(late.status, Status::RedemptionCodeNumIsMax as i32);
    assert_eq!(mail_told(&mut clients[2]).await, None);
    let again = redeem(&mut clients[0], CODE).await;
    assert_eq!(again.status, Status::RedemptionCodeUsed as i32);
}

/// After WRONG_TRIES wrong codes no code works, not the right one and not after a new login.
/// Codes that exist do not count, and another player is not held back.
#[tokio::test]
async fn a_player_wrong_too_often_has_to_wait() {
    let (srv, players) = server_with(&["a", "b"], |db, _| {
        add(db, [code(CODE), code("Second")]);
    })
    .await;
    let failed = Status::RedemptionCodeFail as i32;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for i in 1..WRONG_TRIES {
        assert_eq!(redeem(&mut c, "Guess").await.status, INVALID, "{i}");
    }
    assert_eq!(redeem(&mut c, CODE).await.status, OK);
    for _ in 0..3 {
        let used = Status::RedemptionCodeUsed as i32;
        assert_eq!(redeem(&mut c, CODE).await.status, used);
    }
    assert_eq!(redeem(&mut c, "Guess").await.status, INVALID, "the last");
    let r = redeem(&mut c, "Second").await;
    assert_eq!((r.status, r.code.as_str()), (failed, "Second"));
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(redeem(&mut c, "Second").await.status, failed);

    let (mut other, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(redeem(&mut other, "Second").await.status, OK);
}

/// Sent together: the same code gives one mail, and wrong codes cannot pass the limit.
#[tokio::test]
async fn codes_sent_together() {
    let (srv, players) = server_with(&["a", "b"], |db, _| add(db, [code(CODE)])).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send_together(&vec![request(CODE); 5]).await;
    let mut given = 0;
    for _ in 0..5 {
        let r: pb::UseRedemptionCodeRsp = reply_named(&mut c, "UseRedemptionCodeRsp").await.msg();
        given += i32::from(r.status == OK);
    }
    assert_eq!(given, 1);

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    c.send_together(&vec![request("Guess"); WRONG_TRIES + 5])
        .await;
    let mut wrong = 0;
    for _ in 0..WRONG_TRIES + 5 {
        let r: pb::UseRedemptionCodeRsp = reply_named(&mut c, "UseRedemptionCodeRsp").await.msg();
        wrong += usize::from(r.status == INVALID);
    }
    assert_eq!(wrong, WRONG_TRIES);
}

/// A player who leaves right after the answer and comes straight back has the mail, however the
/// mail and the login fall together: once, and beside the ones before.
#[tokio::test]
async fn the_mail_reaches_a_player_who_left_and_came_back() {
    const TIMES: usize = 10;
    let name = |i: usize| format!("Code{i}");
    let (srv, players) = server_with(&["a"], |db, _| {
        add(db, (0..TIMES).map(|i| code(&name(i))));
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    for i in 0..TIMES {
        assert_eq!(redeem(&mut c, &name(i)).await.status, OK);
        drop(c);
        c = login(srv.gate, p, token).await.0;
        mail_titled(&mut c, &format!("Gift {}", name(i))).await;
    }
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::GetMailsReq::default()).await;
    let mails = next_named(&mut c, "GetMailsRsp").await;
    let mut titles: Vec<String> = (mails.msg::<pb::GetMailsRsp>().mails.into_iter())
        .map(|m| m.title)
        .filter(|t| t.starts_with("Gift "))
        .collect();
    titles.sort();
    let want: Vec<String> = (0..TIMES).map(|i| format!("Gift {}", name(i))).collect();
    assert_eq!(titles, want, "each once");
}

/// The reward window gets every kind of item as its own kind, and nothing is in the bag before
/// the mail is claimed.
#[tokio::test]
async fn the_answer_shows_every_kind_of_item() {
    const CAR: u32 = 1_009_002;
    const ARMOR: u32 = 2_111_001;
    const ATTACHMENT: u32 = 20_001;
    const POSTER: u32 = 1_001;
    let data = crate::common::game_data();
    let outfit = data.items.first_of_tag(pb::EBagItemTag::Fashion as i32);
    let poster = data.items.first_of_tag(pb::EBagItemTag::Poster as i32);
    let (outfit, poster) = (outfit.unwrap(), poster.unwrap_or(POSTER));
    let items = format!("{GOLD}:5,{CAR}:2,{ARMOR}:1,{ATTACHMENT}:2,{outfit}:1,{poster}:1,{CHAR}:1");
    let (srv, players) = server_with(&["a"], |db, _| {
        let all = RedeemCode {
            items: items.clone(),
            ..code(CODE)
        };
        add(db, [all]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = redeem(&mut c, CODE).await;
    assert_eq!(r.status, OK);
    let kinds: Vec<(u32, &str)> = (r.rewards.iter())
        .map(|d| d.main_item.as_ref().unwrap())
        .map(|m| {
            let kind = match m.item.as_ref().unwrap() {
                Kind::BaseItem(b) if b.num == 5 => "stack",
                Kind::Weapon(w) if w.weapon_id == m.item_id && w.instance_id == 0 => "weapon",
                Kind::Armor(a) if a.armor_id == m.item_id && a.instance_id == 0 => "armor",
                Kind::Inscription(x) if x.level == 2 => "attachment",
                Kind::Outfit(o) if o.outfit_id == m.item_id => "outfit",
                Kind::Poster(p) if p.poster_id == m.item_id && p.star == 1 => "poster",
                Kind::Character(ch) if ch.character_id == m.item_id => "character",
                other => panic!("item {}: {other:?}", m.item_id),
            };
            assert_eq!(data.items.tag(m.item_id), Some(m.item_tag));
            (m.item_id, kind)
        })
        .collect();
    assert_eq!(
        kinds,
        [
            (GOLD, "stack"),
            (CAR, "weapon"),
            (CAR, "weapon"),
            (ARMOR, "armor"),
            (ATTACHMENT, "attachment"),
            (outfit, "outfit"),
            (poster, "poster"),
            (CHAR, "character"),
        ]
    );
    let next = next_named(&mut c, "ReceiveMailNotice").await;
    let mail = next.msg::<pb::ReceiveMailNotice>().mail.unwrap();
    assert_eq!(mail.items.len(), 7);
    drop(c);
    let (_c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, CAR), 0, "still in the mail");
}
