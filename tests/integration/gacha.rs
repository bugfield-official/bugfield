//! Recruitment over the gate: costs, what a pull gives, pity, history, refusals.

use bugfield::proto::{Status, pb};
use bugfield::store::{PityRow, System};
use prost::Message;

use crate::common::{
    CHAR, RECRUITMENT, data_dir, default_outfit, give, held, login, next_named, outfits,
    reply_named, server_on_data, server_with, settings,
};

const TICKET: u32 = 104;
const REGULAR: u32 = 2000;
const BEGINNER: u32 = 1000;

fn totals(p: &pb::PackNotice) -> Vec<(u32, i64)> {
    p.items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .filter_map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some((i.item_id, b.num)),
            _ => None,
        })
        .collect()
}

fn is_card(d: &pb::ItemDetail) -> bool {
    d.main_item.as_ref().map(|i| i.item_tag) == Some(pb::EBagItemTag::Card as i32)
}

#[tokio::test]
async fn pulls_cost_tickets_and_give_items_with_their_extras() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, TICKET, 12)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    c.send(&pb::GachaReq {
        gacha_id: REGULAR,
        is_single: true,
    })
    .await;
    let got = c.recv(2).await;
    let rsp = got[0].msg::<pb::GachaRsp>();
    assert_eq!(rsp.status, Status::Ok as i32);
    assert_eq!(rsp.items.len(), 1);
    let d = &rsp.items[0];
    // The pity count drops by one, unless the pull was itself an SSR Salvager (1%), when it
    // restarts.
    let ssr_salvager = is_ssr_salvager(d);
    let info = rsp.info.unwrap();
    assert_eq!(
        (info.gacha_id, info.gacha_times, info.guarantee),
        (REGULAR, 1, if ssr_salvager { 70 } else { 69 })
    );
    let coupons: i64 = d
        .extras
        .iter()
        .filter(|e| e.item_id == 107)
        .filter_map(|e| match &e.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some(b.num),
            _ => None,
        })
        .sum();
    assert!(
        [50, 500, 1500].contains(&coupons),
        "Skin Coupons: {coupons}"
    );
    assert!(d.extra_quality >= 3);
    let pack = got[1].msg::<pb::PackNotice>();
    assert_eq!(pack.items[0], *d, "the pulled item first, with its extras");
    assert!(
        totals(&pack).contains(&(TICKET, 11)),
        "one ticket spent: {:?}",
        totals(&pack)
    );

    // A 10-pull: 10 tickets, at least one Salvager (the 10-pull guarantee).
    c.send(&pb::GachaReq {
        gacha_id: REGULAR,
        is_single: false,
    })
    .await;
    let rsp: pb::GachaRsp = reply_named(&mut c, "GachaRsp").await.msg();
    assert_eq!(rsp.items.len(), 10);
    // Pulls since the last SSR Salvager, of all 11 (the 10-pull's in the order pulled).
    let since_ssr = (std::iter::once(d).chain(&rsp.items).rev())
        .take_while(|i| !is_ssr_salvager(i))
        .count() as u32;
    assert!(
        rsp.items.iter().any(is_card) || is_card(d),
        "a Salvager in 11 pulls"
    );
    assert_eq!(rsp.info.unwrap().gacha_times, 11);
    let pack: pb::PackNotice = crate::common::next_named(&mut c, "PackNotice").await.msg();
    assert!(totals(&pack).contains(&(TICKET, 1)));

    // The history: 11 records, newest first, 5 a page.
    c.send(&pb::GachaRecordReq {
        gacha_id: REGULAR,
        page: 1,
    })
    .await;
    // An SSR pulled is announced to everyone online (SystemNotice): replies are read by name.
    let h: pb::GachaRecordRsp = reply_named(&mut c, "GachaRecordRsp").await.msg();
    assert_eq!((h.total_page, h.records.len()), (3, 5));
    assert!(h.records.iter().all(|r| r.gacha_id == REGULAR));

    // Out of tickets.
    c.send(&pb::GachaReq {
        gacha_id: REGULAR,
        is_single: false,
    })
    .await;
    let r: pb::GachaRsp = reply_named(&mut c, "GachaRsp").await.msg();
    assert_eq!(r.status, Status::ItemNotEnough as i32);

    // The list shows each banner's own pity: Regular's counted down, Beginners' untouched at 50.
    c.send(&pb::GachaListReq::default()).await;
    let l: pb::GachaListRsp = reply_named(&mut c, "GachaListRsp").await.msg();
    let g = |id| l.gachas.iter().find(|g| g.gacha_id == id).cloned().unwrap();
    assert_eq!(
        g(BEGINNER).guarantee,
        50,
        "Regular's pulls leave Beginners' pity"
    );
    assert_eq!(
        g(REGULAR).guarantee,
        70 - since_ssr,
        "Regular's pity: 70 less the pulls since its last SSR Salvager"
    );
    assert!(
        l.gachas.iter().any(|g| g.gacha_id == 4000),
        "Rota is listed"
    );
}

#[tokio::test]
async fn banners_refuse_what_they_do_not_allow() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, TICKET, 30);
        give(db, pid, 107, 10_000);
        let done = pb::GachaInfo {
            gacha_id: BEGINNER,
            gacha_times: 45,
            ..Default::default()
        };
        db.put_record(
            pid,
            System::Gachas,
            0,
            BEGINNER.into(),
            &done.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (gacha_id, is_single, want) in [
        (BEGINNER, false, Status::GachaNumMax), // 45 done, 50 at most
        (4000, true, Status::BadReq),           // Rota Featured gives ten at once
        (99, true, Status::GachaTypeNotExist),
        (3000, true, Status::GachaTypeNotExist), // Closed in 2025
    ] {
        c.send(&pb::GachaReq {
            gacha_id,
            is_single,
        })
        .await;
        assert_eq!(
            c.recv_one().await.msg::<pb::GachaRsp>().status,
            want as i32,
            "banner {gacha_id}"
        );
    }
    // Beginners' single pulls still go until 50; its 10-pull would cost 8.
    c.send(&pb::GachaReq {
        gacha_id: BEGINNER,
        is_single: true,
    })
    .await;
    assert_eq!(
        c.recv(2).await[0].msg::<pb::GachaRsp>().status,
        Status::Ok as i32
    );
}

#[tokio::test]
async fn the_pity_pull_gives_a_new_character_whole() {
    // One pull left on the pity: an SSR Salvager from pool 400, none of which the stock
    // player owns, so it arrives as a new character.
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, TICKET, 1);
        db.put_gacha_pity(
            pid,
            &PityRow {
                grp: 2,
                ssr_left: 1,
                sr_since: 0,
            },
        )
        .unwrap();
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::GachaReq {
        gacha_id: REGULAR,
        is_single: true,
    })
    .await;
    let got = c.recv(2).await;
    let rsp = got[0].msg::<pb::GachaRsp>();
    let d = &rsp.items[0];
    assert!(is_card(d));
    assert_eq!(d.extra_quality, 4, "SSR");
    let Some(pb::item_info::Item::Character(ch)) = d.main_item.as_ref().unwrap().item.clone()
    else {
        panic!("a character");
    };
    assert_ne!(ch.character_id, CHAR);
    assert_eq!(
        (ch.level, ch.max_level, ch.character_skill_list.len()),
        (1, 20, 3)
    );
    assert_eq!(ch.equipment_presets.len(), 3);
    assert_ne!(ch.equipment_presets[0].weapon, 0, "the default weapon");
    assert_eq!(rsp.info.unwrap().guarantee, 70, "the pity starts over");

    // After a new login the character's default weapon is in the bag, worn by it.
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::GetAllCharacterEquipReq::default()).await;
    let eq = c.recv_one().await.msg::<pb::GetAllCharacterEquipRsp>();
    let worn_by_new = eq.items.iter().any(|d| {
        matches!(&d.main_item.as_ref().unwrap().item,
            Some(pb::item_info::Item::Weapon(w)) if w.wearer_id == ch.character_id
                && w.instance_id == ch.equipment_presets[0].weapon && w.level == 1)
    });
    assert!(worn_by_new, "{eq:?}");
}

#[tokio::test]
async fn an_owned_ssr_turns_into_its_fragments() {
    // The stock player owns every SSR Salvager pool 400 offers, at star 1: the pity pull is a
    // duplicate, answered with the character, its fragments as transformedItem (3 of them), and
    // stardust + Skin Coupons as extras. The client's duplicate animation shows the
    // transformedItem; without it the pull screen hangs.
    let now = bugfield::log::unix_now();
    let owned = crate::common::game_data().gacha.pool_items(400, now);
    assert!(!owned.is_empty());
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, TICKET, 1);
        for &id in &owned {
            let ch = pb::Character {
                character_id: id,
                star: 1,
                ..Default::default()
            };
            db.put_character(pid, id, &ch.encode_to_vec()).unwrap();
        }
        db.put_gacha_pity(
            pid,
            &PityRow {
                grp: 2,
                ssr_left: 1,
                sr_since: 0,
            },
        )
        .unwrap();
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::GachaReq {
        gacha_id: REGULAR,
        is_single: true,
    })
    .await;
    let rsp = c.recv(2).await[0].msg::<pb::GachaRsp>();
    let d = &rsp.items[0];
    assert!(is_card(d));
    assert_eq!(d.extra_quality, 4, "SSR");
    let tags = |v: &[pb::ItemInfo]| {
        v.iter()
            .map(|i| (i.item_tag, i.item_id))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        d.transformed_item.len(),
        1,
        "{:?}",
        tags(&d.transformed_item)
    );
    let frag = &d.transformed_item[0];
    assert_eq!(frag.item_tag, pb::EBagItemTag::Fragment as i32);
    assert!(
        matches!(&frag.item, Some(pb::item_info::Item::BaseItem(b)) if b.num == 3),
        "{frag:?}"
    );
    let extra_ids: Vec<u32> = d.extras.iter().map(|e| e.item_id).collect();
    assert!(
        !extra_ids.contains(&frag.item_id),
        "fragments only in transformedItem"
    );
    assert!(
        extra_ids.contains(&111) && extra_ids.contains(&107),
        "{extra_ids:?}"
    );
}

/// Recruitment is locked until the tutorial opens it: its unlock item, or the quest that gives it
/// done, or the tutorial's pull before the player. Locked, nothing is spent.
#[tokio::test]
async fn recruitment_is_locked_until_the_tutorial_opens_it() {
    use pb::QuestStatus::{Finish, InProgress};
    let quests = [
        ("nothing", None, false),
        ("unlock quest taken", Some((100_012, InProgress, 0)), false),
        ("unlock quest done", Some((100_012, Finish, 1)), true),
        ("the tutorial's pull", Some((100_013, InProgress, 0)), true),
    ];
    let names = quests.map(|q| q.0);
    let (srv, players) = server_with(&names, |db, ps| {
        for (p, (_, quest, _)) in ps.iter().zip(&quests) {
            let pid = p.player_id;
            let rows = db.load_player_data(pid).unwrap().items;
            let unlock = rows.iter().find(|i| i.item_id == RECRUITMENT).unwrap().id;
            db.delete_items(pid, &[unlock]).unwrap();
            give(db, pid, TICKET, 10);
            if let Some((quest_id, status, complete_count)) = *quest {
                let q = pb::Quest {
                    quest_id,
                    status: status as i32,
                    complete_count,
                    ..Default::default()
                };
                db.put_record(pid, System::Quests, 0, quest_id.into(), &q.encode_to_vec())
                    .unwrap();
            }
        }
    })
    .await;
    for ((player, token), (name, _, open)) in players.iter().zip(quests) {
        let (mut c, _) = login(srv.gate, player, token).await;
        let want = if open {
            Status::Ok
        } else {
            Status::GachaUnlock
        };
        // Rota Featured is as locked as the others.
        for gacha_id in if open {
            vec![REGULAR]
        } else {
            vec![REGULAR, BEGINNER, 4000]
        } {
            c.send(&pb::GachaReq {
                gacha_id,
                is_single: gacha_id != 4000,
            })
            .await;
            let r: pb::GachaRsp = next_named(&mut c, "GachaRsp").await.msg();
            assert_eq!(r.status, want as i32, "{name}, banner {gacha_id}");
        }
        drop(c);
        let (_, frames) = login(srv.gate, player, token).await;
        let left = if open { 9 } else { 10 };
        assert_eq!(held(&frames, TICKET), left, "{name}");
    }
}

/// A banner whose tables are broken says what is missing, and nothing is spent: no items at all,
/// or none of the tier drawn.
#[tokio::test]
async fn banners_without_items_are_refused() {
    for (rota, keep_one, want) in [
        (false, false, Status::GachaCardPoolFail),
        (false, true, Status::GachaCardRewardFail),
        (true, false, Status::GachaCardPoolFail),
        (true, true, Status::GachaCardRewardFail),
    ] {
        let mut data = bugfield::gamedata::GameData::load(&data_dir().join("cfg"), 28800).unwrap();
        let (id, cost) = if rota { (4000, 107) } else { (REGULAR, TICKET) };
        let pools = data.gacha.banner(id).unwrap().pools.clone();
        // Only the pool of the rarest items (1% and 2%): no ten is made of those alone.
        let rarest = (pools.iter().copied())
            .find(|p| {
                let first = data.gacha.pool(*p).first().unwrap().item_id;
                if rota {
                    data.items.tag(first) == Some(pb::EBagItemTag::Fashion as i32)
                } else {
                    data.characters.contains_key(&first) && data.items.quality(first) >= 4
                }
            })
            .unwrap();
        for p in pools.iter().filter(|p| !keep_one || **p != rarest) {
            data.gacha.reward_pools.remove(p);
        }
        let db = bugfield::store::Db::open_in_memory().unwrap();
        let (srv, players) = server_on_data(
            db,
            &["a"],
            settings(),
            std::sync::Arc::new(data),
            |db, ps| give(db, ps[0].player_id, cost, 3600),
        )
        .await;
        let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
        let before = held(&frames, cost);
        c.send(&pb::GachaReq {
            gacha_id: id,
            is_single: false,
        })
        .await;
        let r: pb::GachaRsp = next_named(&mut c, "GachaRsp").await.msg();
        assert_eq!(r.status, want as i32, "banner {id}, one pool: {keep_one}");
        drop(c);
        let (_, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
        assert_eq!(held(&frames, cost), before, "banner {id}");
    }
}

/// The tutorial's pull (Regular Recruitment while quest 100013 is in progress) gives Shiika
/// (102001); a pull on another banner is an ordinary one.
#[tokio::test]
async fn the_tutorial_pull_gives_shiika() {
    const SHIIKA: u32 = 102_001;
    const TUTORIAL_QUEST: u32 = 100_013;
    let quest = |status: pb::QuestStatus| pb::Quest {
        quest_id: TUTORIAL_QUEST,
        status: status as i32,
        ..Default::default()
    };
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, TICKET, 30);
        let q = quest(pb::QuestStatus::InProgress);
        db.put_record(
            pid,
            System::Quests,
            0,
            TUTORIAL_QUEST.into(),
            &q.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for pull in 0..3 {
        c.send(&pb::GachaReq {
            gacha_id: REGULAR,
            is_single: true,
        })
        .await;
        let rsp: pb::GachaRsp = next_named(&mut c, "GachaRsp").await.msg();
        let bag: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        assert_eq!(rsp.status, Status::Ok as i32);
        let item = rsp.items[0].main_item.as_ref().unwrap().item_id;
        assert_eq!(item, SHIIKA, "while the tutorial quest is in progress");
        // A new character brings its default outfit and only that, slot 0 open; a duplicate none.
        let want: Vec<(u32, Vec<u32>)> = match pull {
            0 => default_outfit(SHIIKA)
                .into_iter()
                .map(|o| (o, vec![0]))
                .collect(),
            _ => vec![],
        };
        assert_eq!(outfits(&bag), want, "pull {pull}");
    }
    // The beginners' banner is no tutorial pull.
    c.send(&pb::GachaReq {
        gacha_id: BEGINNER,
        is_single: false,
    })
    .await;
    let rsp: pb::GachaRsp = next_named(&mut c, "GachaRsp").await.msg();
    assert_eq!(rsp.status, Status::Ok as i32);
    assert!(
        rsp.items
            .iter()
            .filter(|d| d.main_item.as_ref().unwrap().item_id == SHIIKA)
            .count()
            < 10,
        "ordinary pulls there"
    );
}

/// Story Footage (the 26 commemorative imprints the main story mails) comes from a pull only
/// once the player has had it: none in 300 pulls for a new player; for one who has had 11200,
/// 11200 and no other. It is about 3% of the pulls, so the pulls go on after 300 until it has
/// come: none in 1000 happens less than once in 10^12.
#[tokio::test]
async fn story_footage_is_pulled_only_once_earned() {
    let story = &crate::common::game_data().items.story_footage;
    let (srv, players) = server_with(&["new", "earned"], |db, p| {
        for r in p {
            give(db, r.player_id, TICKET, 1000);
        }
        db.put_record(p[1].player_id, System::CollectedItems, 0, 11_200, &[])
            .unwrap();
    })
    .await;
    for (i, earned) in [(0, None), (1, Some(11_200))] {
        let (mut c, _) = login(srv.gate, &players[i].0, &players[i].1).await;
        let mut got = pulls(&mut c, REGULAR, 300).await;
        while got.len() < 1000 && earned.is_some_and(|e| !got.contains(&e)) {
            got.extend(pulls(&mut c, REGULAR, 10).await);
        }
        let pulled: std::collections::BTreeSet<u32> =
            got.into_iter().filter(|i| story.contains(i)).collect();
        assert_eq!(pulled, earned.into_iter().collect(), "player {i}");
    }
}

/// Banners in the tables, by kind (gamedata::gacha); the limited ones open now and the newest
/// closed / next upcoming one (they rotate by date, so the tests pick them at run time).
fn banners() -> &'static [bugfield::gamedata::gacha::Banner] {
    &crate::common::game_data().gacha.banners
}

fn limited_open_now() -> u32 {
    let now = bugfield::log::unix_now();
    (banners().iter())
        .find(|b| b.kind == bugfield::gamedata::gacha::LIMITED && b.open_at(now))
        .expect("a limited banner is open today")
        .id
}

/// `n` pulls on a banner (10 at a time, the rest single): the items' ids.
async fn pulls(c: &mut crate::common::Client, gacha_id: u32, n: usize) -> Vec<u32> {
    let mut got = Vec::new();
    while got.len() < n {
        let is_single = n - got.len() < 10;
        c.send(&pb::GachaReq {
            gacha_id,
            is_single,
        })
        .await;
        let r: pb::GachaRsp = reply_named(c, "GachaRsp").await.msg();
        assert_eq!(
            r.status,
            Status::Ok as i32,
            "banner {gacha_id} after {}",
            got.len()
        );
        got.extend((r.items.iter().filter_map(|d| d.main_item.as_ref())).map(|m| m.item_id));
    }
    got
}

fn story_ones(got: &[u32]) -> std::collections::BTreeSet<u32> {
    let story = &crate::common::game_data().items.story_footage;
    got.iter().copied().filter(|i| story.contains(i)).collect()
}

/// No banner kind lets a new player pull Story Footage: Beginners' (all 50 of its pulls),
/// Regular and the limited banner open today (300 each; ~92% of pulls are SR Footage).
#[tokio::test]
async fn no_banner_gives_story_footage_before_it_is_had() {
    let limited = limited_open_now();
    let (srv, players) = server_with(&["a"], |db, p| {
        give(db, p[0].player_id, TICKET, 400);
        give(db, p[0].player_id, 110, 300); // Exclusive Tickets
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (banner, n) in [(BEGINNER, 50), (REGULAR, 300), (limited, 300)] {
        let got = pulls(&mut c, banner, n).await;
        assert_eq!(story_ones(&got), Default::default(), "banner {banner}");
    }
}

/// An imported account knows its imprints from its poster book (PosterIllustration records,
/// no "ever had" record): an imprint there counts as had.
#[tokio::test]
async fn an_imprint_in_the_poster_book_counts_as_had() {
    let (srv, players) = server_with(&["imported"], |db, p| {
        give(db, p[0].player_id, TICKET, 300);
        let page = pb::PosterIllustration {
            poster_illustration_id: 11_200,
            status: pb::RewardStatus::Reward as i32,
        };
        db.put_record(
            p[0].player_id,
            System::PosterBook,
            0,
            11_200,
            &page.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let got = pulls(&mut c, REGULAR, 300).await;
    assert_eq!(story_ones(&got), [11_200].into_iter().collect());
}

/// From the story to the pool: finishing story 1000008 (its last quest 100098, Mechanism
/// 1000981) mails Fireworks (11200); claiming it gives the imprint, and from then on pulls can
/// give it (and no other story imprint).
#[tokio::test]
async fn a_story_imprint_claimed_from_its_mail_joins_the_pool() {
    let (srv, players) = server_with(&["a"], |db, p| {
        give(db, p[0].player_id, TICKET, 300);
        let q = pb::Quest {
            quest_id: 100_098,
            conditions: vec![pb::Condition {
                condition_id: 11_000_981,
                status: pb::QuestStatus::InProgress as i32,
                ..Default::default()
            }],
            status: pb::QuestStatus::InProgress as i32,
            bonus_times: 1,
            ..Default::default()
        };
        db.put_record(
            p[0].player_id,
            System::Quests,
            0,
            100_098,
            &q.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let before = pulls(&mut c, REGULAR, 100).await;
    assert_eq!(story_ones(&before), Default::default(), "not had yet");

    c.send(&pb::NpcTalkReq {
        id: 1_000_981,
        talk_type: pb::npc_talk_req::NpcTalkType::Mechanism as i32,
    })
    .await;
    let mail = crate::common::next_named(&mut c, "ReceiveMailNotice")
        .await
        .msg::<pb::ReceiveMailNotice>()
        .mail
        .unwrap();
    assert_eq!((mail.model_id, mail.items.len()), (14, 1));
    c.send(&pb::OperateMailsReq {
        operate_type: pb::MailOperateType::Claim as i32,
        mail_id: mail.mail_id,
    })
    .await;
    let claim: pb::OperateMailsRsp = reply_named(&mut c, "OperateMailsRsp").await.msg();
    let claimed: Vec<u32> = (claim
        .claim_result
        .iter()
        .filter_map(|d| d.main_item.as_ref()))
    .map(|m| m.item_id)
    .collect();
    assert_eq!(claimed, [11_200]);

    let after = pulls(&mut c, REGULAR, 200).await;
    assert_eq!(story_ones(&after), [11_200].into_iter().collect());
}

/// The banners a GachaListReq lists.
async fn listed(c: &mut crate::common::Client) -> std::collections::BTreeSet<u32> {
    c.send(&pb::GachaListReq {}).await;
    let r: pb::GachaListRsp = reply_named(c, "GachaListRsp").await.msg();
    r.gachas.iter().map(|g| g.gacha_id).collect()
}

/// Banners not open now are refused and not listed: the newest limited one that closed and the
/// next one to open (GACHA_TYPE_NOT_EXIST, as for one long closed); the list holds exactly the
/// banners open now that are not used up (Beginners' after its 50).
#[tokio::test]
async fn only_banners_open_now_are_listed_and_pulled() {
    use bugfield::gamedata::gacha::LIMITED;
    let now = bugfield::log::unix_now();
    let limited = || banners().iter().filter(|b| b.kind == LIMITED);
    let closed = limited()
        .filter(|b| b.closes.is_some_and(|t| t < now))
        .max_by_key(|b| b.closes)
        .expect("a limited banner closed")
        .id;
    let upcoming = limited()
        .filter(|b| b.opens.is_some_and(|t| t > now))
        .min_by_key(|b| b.opens)
        .map(|b| b.id);
    let (srv, players) = server_with(&["fresh", "beginner_done"], |db, p| {
        for r in p {
            give(db, r.player_id, 110, 10);
        }
        let done = pb::GachaInfo {
            gacha_id: BEGINNER,
            gacha_times: 50,
            ..Default::default()
        };
        db.put_record(
            p[1].player_id,
            System::Gachas,
            0,
            BEGINNER.into(),
            &done.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for id in std::iter::once(closed).chain(upcoming) {
        c.send(&pb::GachaReq {
            gacha_id: id,
            is_single: true,
        })
        .await;
        let r: pb::GachaRsp = reply_named(&mut c, "GachaRsp").await.msg();
        assert_eq!(r.status, Status::GachaTypeNotExist as i32, "banner {id}");
    }
    let open: std::collections::BTreeSet<u32> = (banners().iter())
        .filter(|b| b.open_at(now))
        .map(|b| b.id)
        .collect();
    assert_eq!(
        listed(&mut c).await,
        open,
        "a new player: every open banner"
    );
    assert!(!open.contains(&closed));
    let (mut done, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let mut want = open.clone();
    want.remove(&BEGINNER);
    assert_eq!(listed(&mut done).await, want, "Beginners' used up");
}

/// Every item Regular Recruitment can give, with its bag tag and quality.
fn regular_items() -> Vec<(u32, i32, u32)> {
    let data = crate::common::game_data();
    let b = data.gacha.banner(REGULAR).expect("Regular Recruitment");
    let now = bugfield::log::unix_now();
    let mut ids: Vec<u32> = (b.pools.iter().chain(&b.guarantee_pool))
        .flat_map(|p| data.gacha.pool_items(*p, now))
        .collect();
    ids.sort();
    ids.dedup();
    (ids.into_iter())
        .filter_map(|id| Some((id, data.items.tag(id)?, data.items.quality(id))))
        .collect()
}

/// The amount of an item among a pull's extras (0: none).
fn extra(d: &pb::ItemDetail, item: u32) -> i64 {
    (d.extras.iter())
        .filter(|e| e.item_id == item)
        .filter_map(|e| match &e.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some(b.num),
            _ => None,
        })
        .sum()
}

async fn pull_one(c: &mut crate::common::Client, gacha_id: u32) -> pb::GachaRsp {
    c.send(&pb::GachaReq {
        gacha_id,
        is_single: true,
    })
    .await;
    reply_named(c, "GachaRsp").await.msg()
}

/// A Salvager the player has pays by its quality and star:
/// below 5 stars 3 Promotion Certificates (transformedItem) + Stardust 16 (SSR) / 3 (SR); at 5
/// stars no certificates, Stardust 40 / 12. Skin Coupons 1500 / 500 either way. The pity
/// forces the tier: an SSR at 1 pull left, then an SR Salvager as the 10th pull without one (an
/// SSR does not reset that count); the rare pull that guarantee does not replace (SSR Footage
/// 0.8%, an SSR Salvager 1%) is pulled past.
#[tokio::test]
async fn duplicate_salvagers_pay_by_quality_and_star() {
    let salvagers: Vec<u32> = (regular_items().into_iter())
        .filter(|(_, tag, _)| *tag == pb::EBagItemTag::Card as i32)
        .map(|(id, _, _)| id)
        .collect();
    assert!(!salvagers.is_empty());
    let (srv, players) = server_with(&["star1", "star5"], |db, p| {
        for (r, star) in p.iter().zip([1, 5]) {
            give(db, r.player_id, TICKET, 8);
            for &id in &salvagers {
                let ch = pb::Character {
                    character_id: id,
                    star,
                    ..Default::default()
                };
                db.put_character(r.player_id, id, &ch.encode_to_vec())
                    .unwrap();
            }
            let pity = PityRow {
                grp: 2,
                ssr_left: 1,
                sr_since: 8,
            };
            db.put_gacha_pity(r.player_id, &pity).unwrap();
        }
    })
    .await;
    // (player, [(quality, certificates, stardust, coupons)]): the SSR first, then the SR.
    let want = [
        ("star1", [(4, 3, 16, 1500), (3, 3, 3, 500)]),
        ("star5", [(4, 0, 40, 1500), (3, 0, 12, 500)]),
    ];
    for ((p, token), (name, pays)) in players.iter().zip(want) {
        let (mut c, _) = login(srv.gate, p, token).await;
        for (quality, certificates, stardust, coupons) in pays {
            let mut d = None;
            for _ in 0..4 {
                let rsp = pull_one(&mut c, REGULAR).await;
                assert_eq!(rsp.status, Status::Ok as i32);
                let got = rsp.items[0].clone();
                if is_card(&got) && got.extra_quality == quality {
                    d = Some(got);
                    break;
                }
            }
            let d = &d.unwrap_or_else(|| panic!("{name}: a quality {quality} Salvager"));
            let certs: i64 = (d.transformed_item.iter())
                .filter_map(|i| match &i.item {
                    Some(pb::item_info::Item::BaseItem(b)) => Some(b.num),
                    _ => None,
                })
                .sum();
            assert_eq!(
                certs, certificates,
                "{name}, quality {quality}: certificates"
            );
            assert_eq!(
                extra(d, 111),
                stardust,
                "{name}, quality {quality}: Stardust"
            );
            assert_eq!(
                extra(d, 107),
                coupons,
                "{name}, quality {quality}: Skin Coupons"
            );
            assert_eq!(extra(d, 112), 0, "{name}: no Footage Stardust");
        }
    }
}

/// Footage is a new poster every time; one the player had before also gives Stardust: 112 x15
/// for an SR, 111 x20 for an SSR (GlobalConfig Gacha_Poster_Quality4_Reward); a first one none.
/// A copy pulled earlier in the same 10-pull counts as had.
#[tokio::test]
async fn duplicate_footage_gives_stardust() {
    let posters: Vec<u32> = (regular_items().into_iter())
        .filter(|(_, tag, _)| *tag == pb::EBagItemTag::Poster as i32)
        .map(|(id, _, _)| id)
        .collect();
    assert!(!posters.is_empty());
    let (srv, players) = server_with(&["had", "fresh"], |db, p| {
        for r in p {
            give(db, r.player_id, TICKET, 30);
        }
        for (i, &id) in posters.iter().enumerate() {
            crate::common::give_poster(db, p[0].player_id, id, 5000 + i as u32);
        }
    })
    .await;
    let data = crate::common::game_data();
    for (p, token) in &players {
        let had_all = p.name == "had";
        let (mut c, _) = login(srv.gate, p, token).await;
        let mut seen = std::collections::HashSet::new();
        let mut footage = 0;
        for _ in 0..3 {
            c.send(&pb::GachaReq {
                gacha_id: REGULAR,
                is_single: false,
            })
            .await;
            let rsp: pb::GachaRsp = reply_named(&mut c, "GachaRsp").await.msg();
            assert_eq!(rsp.status, Status::Ok as i32);
            for d in rsp.items.iter().filter(|d| !is_card(d)) {
                footage += 1;
                let id = d.main_item.as_ref().unwrap().item_id;
                let ssr = data.items.quality(id) >= 4;
                let had = had_all || !seen.insert(id);
                let want = match (had, ssr) {
                    (false, _) => (0, 0),
                    (true, true) => (20, 0),
                    (true, false) => (0, 15),
                };
                assert_eq!(
                    (extra(d, 111), extra(d, 112)),
                    want,
                    "{}: poster {id}, had {had}, SSR {ssr}",
                    p.name
                );
                assert_eq!(extra(d, 107), if ssr { 500 } else { 50 }, "{}", p.name);
            }
        }
        assert!(footage > 0, "{}: Footage in 30 pulls", p.name);
    }
}

/// The Beginners' banner gives exactly 50 pulls: the 50th goes, the 51st is GACHA_NUM_MAX, and
/// from then on the banner is no longer listed (Regular stays).
#[tokio::test]
async fn the_beginners_banner_closes_after_its_fiftieth_pull() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, TICKET, 5);
        let at = pb::GachaInfo {
            gacha_id: BEGINNER,
            gacha_times: 49,
            ..Default::default()
        };
        db.put_record(pid, System::Gachas, 0, BEGINNER.into(), &at.encode_to_vec())
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(listed(&mut c).await.contains(&BEGINNER), "49 done: listed");
    let rsp = pull_one(&mut c, BEGINNER).await;
    assert_eq!(rsp.status, Status::Ok as i32, "the 50th");
    assert_eq!(rsp.info.unwrap().gacha_times, 50);
    let rsp = pull_one(&mut c, BEGINNER).await;
    assert_eq!(rsp.status, Status::GachaNumMax as i32, "the 51st");
    let now_listed = listed(&mut c).await;
    assert!(!now_listed.contains(&BEGINNER), "closed");
    assert!(now_listed.contains(&REGULAR), "Regular stays");
    drop(c);
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        crate::common::held(&frames, TICKET),
        4,
        "one ticket spent, the 51st none"
    );
    assert!(!listed(&mut c).await.contains(&BEGINNER), "still closed");
}

fn is_ssr_salvager(d: &pb::ItemDetail) -> bool {
    let item = d.main_item.as_ref().unwrap().item_id;
    is_card(d) && crate::common::game_data().items.quality(item) >= 4
}

/// A 10-pull's request as the client sends it.
async fn pull_ten(c: &mut crate::common::Client, gacha_id: u32) -> pb::GachaRsp {
    c.send(&pb::GachaReq {
        gacha_id,
        is_single: false,
    })
    .await;
    reply_named(c, "GachaRsp").await.msg()
}

/// The pity a banner shows in the list.
async fn shown_pity(c: &mut crate::common::Client, gacha_id: u32) -> u32 {
    c.send(&pb::GachaListReq::default()).await;
    let l: pb::GachaListRsp = reply_named(c, "GachaListRsp").await.msg();
    l.gachas
        .iter()
        .find(|g| g.gacha_id == gacha_id)
        .map(|g| g.guarantee)
        .unwrap()
}

/// Beginners' Backup: all 50 pulls as five 10-pulls (8 tickets each) hold an SSR Salvager
/// (its pity is 50, not Regular's 70), the pity shown after each 10-pull counts from the last
/// SSR, and the banner closes after the fiftieth.
#[tokio::test]
async fn the_beginners_banner_gives_an_ssr_within_its_fifty_pulls() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, TICKET, 40)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(shown_pity(&mut c, BEGINNER).await, 50, "a fresh 50");
    let regular_before = shown_pity(&mut c, REGULAR).await;
    let mut ssr = 0;
    let mut since_ssr = 0;
    for round in 1..=5 {
        let rsp = pull_ten(&mut c, BEGINNER).await;
        assert_eq!(rsp.status, Status::Ok as i32, "10-pull {round}");
        for d in &rsp.items {
            if is_ssr_salvager(d) {
                ssr += 1;
                since_ssr = 0;
            } else {
                since_ssr += 1;
            }
        }
        let info = rsp.info.unwrap();
        assert_eq!(
            (info.gacha_times, info.guarantee),
            (round * 10, 50 - since_ssr),
            "after 10-pull {round}"
        );
    }
    assert!(ssr >= 1, "an SSR Salvager within the 50 pulls");
    assert_eq!(
        shown_pity(&mut c, REGULAR).await,
        regular_before,
        "Beginners' pulls leave Regular's pity"
    );
    assert_eq!(
        pull_ten(&mut c, BEGINNER).await.status,
        Status::GachaNumMax as i32,
        "closed after 50"
    );
}

/// When the pity falls inside a 10-pull, that pull is the SSR Salvager and the count restarts
/// at 50 from it; Regular's counter (at 1 left) is not the one used, nor touched.
#[tokio::test]
async fn the_beginners_pity_falls_inside_a_ten_pull() {
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, TICKET, 8);
        for (grp, ssr_left) in [(1, 2), (2, 1)] {
            let row = PityRow {
                grp,
                ssr_left,
                sr_since: 0,
            };
            db.put_gacha_pity(pid, &row).unwrap();
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        (
            shown_pity(&mut c, BEGINNER).await,
            shown_pity(&mut c, REGULAR).await
        ),
        (2, 1)
    );
    let rsp = pull_ten(&mut c, BEGINNER).await;
    assert_eq!(rsp.status, Status::Ok as i32);
    // The second pull at the latest (the first may be a lucky one, 1%, which starts over).
    assert!(
        rsp.items[..2].iter().any(is_ssr_salvager),
        "an SSR Salvager by the pity's pull"
    );
    let last = rsp.items.iter().rposition(is_ssr_salvager).unwrap();
    assert_eq!(
        rsp.info.unwrap().guarantee,
        50 - (9 - last as u32),
        "counted from 50 again after the SSR"
    );
    assert_eq!(shown_pity(&mut c, REGULAR).await, 1, "Regular's untouched");
}

/// Each banner kind keeps its own pity: Regular's pulls move only Regular's, Beginners' only
/// Beginners', and both are kept across a relogin.
#[tokio::test]
async fn regular_and_beginners_pity_count_apart() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, TICKET, 3)).await;
    let (p, token) = (&players[0].0, &players[0].1);
    let (mut c, _) = login(srv.gate, p, token).await;
    let mut want = (50, 70);
    for (banner, step) in [(REGULAR, (0, 1)), (BEGINNER, (1, 0)), (REGULAR, (0, 1))] {
        let rsp = pull_one(&mut c, banner).await;
        assert_eq!(rsp.status, Status::Ok as i32);
        // An SSR Salvager by luck (1%) starts that banner's count over.
        let lucky = is_ssr_salvager(&rsp.items[0]);
        want = match (banner == BEGINNER, lucky) {
            (true, true) => (50, want.1),
            (false, true) => (want.0, 70),
            _ => (want.0 - step.0, want.1 - step.1),
        };
        assert_eq!(
            (
                shown_pity(&mut c, BEGINNER).await,
                shown_pity(&mut c, REGULAR).await
            ),
            want,
            "after a pull on {banner}"
        );
    }
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        (
            shown_pity(&mut c, BEGINNER).await,
            shown_pity(&mut c, REGULAR).await
        ),
        want,
        "kept across a relogin"
    );
}

/// What duplicates pay, from GlobalConfig: Salvagers 111 x16 / x3 (SSR / SR) below 5 stars and
/// x40 / x12 at 5, Footage 111 x20 (SSR) and 112 x15 (SR); lower qualities 112 x1.
#[test]
fn the_duplicate_pay_table() {
    use bugfield::gamedata::gacha::Duplicate::{Character, FullStarCharacter, Poster};
    let g = &crate::common::game_data().gacha;
    let pay = |kind, quality| g.duplicate_pay(kind, quality);
    assert_eq!(pay(Character, 4), Some((111, 16)));
    assert_eq!(pay(Character, 3), Some((111, 3)));
    assert_eq!(pay(FullStarCharacter, 4), Some((111, 40)));
    assert_eq!(pay(FullStarCharacter, 3), Some((111, 12)));
    assert_eq!(
        pay(Poster, 4),
        Some((111, 20)),
        "SSR Footage: the Salvagers' Stardust"
    );
    assert_eq!(pay(Poster, 3), Some((112, 15)));
    for kind in [Character, FullStarCharacter, Poster] {
        for quality in 0..=2 {
            assert_eq!(
                pay(kind, quality),
                Some((112, 1)),
                "{kind:?} quality {quality}"
            );
        }
        assert_eq!(pay(kind, 5), None, "no quality 5");
    }
}
