//! Mails that come by themselves (game::daily_mails and mail::send_template): birthdays, what a
//! past abyss season and yesterday's wishing tasks still owe, and a character's gift at their
//! last star. A look back over a year has every birthday in it once, whatever day it is.

use bugfield::gamedata::abyss::Season;
use bugfield::gamedata::shop::days_from_civil;
use bugfield::log::{civil, unix_now};
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, PlayerRow, System};

use crate::abyss::cleared;
use crate::common::{
    CHAR, Client, calendar_day, daily_tasks, game_data, game_day_start, give, login, next_named,
    reply_named, server_with,
};

/// Fey (January 1), Molly (November 1) and Sage, whose birthday nobody knows.
const FEY: u32 = CHAR;
const MOLLY: u32 = 202_002;
const SAGE: u32 = 202_003;
const PLAYER_BIRTHDAY: u32 = 16;
const SEASON_REWARDS: u32 = 19;
const TASK_REWARDS: u32 = 20;
const HEADBAND: u32 = 4_610_161;
const DAY: i64 = 86_400;
const YEAR: i64 = 365;

/// The day of the last look, `days` before today.
fn last_look(db: &Db, player_id: u32, days: i64) {
    let day = calendar_day() - days;
    db.put_counter(player_id, "daily_mails_day", day).unwrap();
}

fn character(db: &Db, player_id: u32, character_id: u32, star: u32) {
    let ch = pb::Character {
        character_id,
        level: 1,
        max_level: 20,
        star,
        ..Default::default()
    };
    let ch = ch.encode_to_vec();
    db.put_character(player_id, character_id, &ch).unwrap();
}

/// The player's birthday, `days` before today, in the year 2000.
fn born(db: &Db, player_id: u32, days: i64) {
    let (_, month, day) = civil(calendar_day() - days);
    let profile = pb::PlayerMainDataRsp {
        birthday: format!("2000-{month:02}-{day:02}"),
        ..Default::default()
    };
    db.set_profile(player_id, &profile.encode_to_vec()).unwrap();
}

async fn mailbox(c: &mut Client) -> Vec<pb::MailBriefData> {
    c.send(&pb::GetMailsReq::default()).await;
    let r: pb::GetMailsRsp = next_named(c, "GetMailsRsp").await.msg();
    let mut mails = r.mails;
    mails.sort_unstable_by_key(|m| m.model_id);
    mails
}

/// The mailbox after a login.
async fn mails_at_login(
    gate: std::net::SocketAddr,
    p: &(PlayerRow, String),
) -> Vec<pb::MailBriefData> {
    let (mut c, _) = login(gate, &p.0, &p.1).await;
    mailbox(&mut c).await
}

fn models(mails: &[pb::MailBriefData]) -> Vec<u32> {
    mails.iter().map(|m| m.model_id).collect()
}

fn items(m: &pb::MailBriefData) -> Vec<(u32, i64)> {
    m.items.iter().map(|i| (i.item_id, i.num)).collect()
}

/// After a year away each character the player has sent one Promotion Certificate of theirs, on
/// their day; those the player lacks, and Sage, nothing. The next login brings none again.
#[tokio::test]
async fn characters_write_on_their_birthday() {
    let (srv, players) = server_with(&["a", "newer"], |db, p| {
        for owner in p {
            character(db, owner.player_id, FEY, 1);
        }
        character(db, p[0].player_id, MOLLY, 1);
        character(db, p[0].player_id, SAGE, 1);
        last_look(db, p[0].player_id, YEAR);
        last_look(db, p[1].player_id, 10 * YEAR);
    })
    .await;
    let mails = mails_at_login(srv.gate, &players[0]).await;
    assert_eq!(models(&mails), [FEY, MOLLY]);
    for (mail, (month, day)) in mails.iter().zip([(1, 1), (11, 1)]) {
        let certificate = game_data().characters[&mail.model_id].repeat_item;
        assert_eq!(items(mail), [(certificate, 1)]);
        assert_eq!(mail.content_type, pb::MailContentType::TextId as i32);
        assert_eq!(mail.overdue_day, 0, "kept until deleted");
        let sent = mail.send_time + 8 * 3600;
        assert_eq!(sent % DAY, 0, "00:00 on the server's clock");
        let (_, m, d) = civil(sent / DAY);
        assert_eq!((m, d), (month, day));
    }
    assert_eq!(mails_at_login(srv.gate, &players[0]).await, mails);
    let long_away = mails_at_login(srv.gate, &players[1]).await;
    assert_eq!(models(&long_away), [FEY, MOLLY], "one year is made up for");
}

/// The player's birthday mail, today, days ago, or too long ago for its 60 days; a player seen
/// for the first time gets today's only.
#[tokio::test]
async fn players_get_a_gift_on_their_birthday() {
    let cases = [
        ("today", 0, Some(1), true),
        ("lately", 30, Some(40), true),
        ("expired", 70, Some(100), false),
        ("seen since", 30, Some(20), false),
        ("first look", 0, None, true),
        ("first look late", 1, None, false),
    ];
    let names = cases.map(|c| c.0);
    let (srv, players) = server_with(&names, |db, p| {
        for (p, (_, born_ago, looked_ago, _)) in p.iter().zip(cases) {
            born(db, p.player_id, born_ago);
            match looked_ago {
                Some(days) => last_look(db, p.player_id, days),
                None => db.put_counter(p.player_id, "daily_mails_day", 0).unwrap(),
            }
        }
    })
    .await;
    for (p, (name, _, _, comes)) in players.iter().zip(cases) {
        let mails = mails_at_login(srv.gate, p).await;
        let gift = mails.iter().find(|m| m.model_id == PLAYER_BIRTHDAY);
        assert_eq!(gift.is_some(), comes, "{name}");
        if let Some(gift) = gift {
            assert_eq!(items(gift), [(HEADBAND, 1)], "{name}");
            assert_eq!(gift.overdue_day, 60, "{name}");
        }
    }
}

/// A dated season that is over.
fn past_season() -> &'static Season {
    let over = |s: &&Season| s.end.is_some_and(|end| end < unix_now() - DAY);
    let seasons = game_data().abyss.seasons.values().filter(over);
    seasons.max_by_key(|s| s.end).expect("a season is over")
}

/// Goals met in a season that ended since the last look come in one mail and are claimed with it;
/// a season that ended before stays as it was, and so does one without a clear.
#[tokio::test]
async fn a_season_sends_what_was_not_claimed() {
    let season = past_season();
    let end = season.end.unwrap();
    let ended = calendar_day() - (end + 8 * 3600).div_euclid(DAY);
    let (srv, players) = server_with(&["owed", "looked since", "idle"], |db, p| {
        let stages = season.stages.iter().filter(|s| !s.challenge);
        let runs: Vec<_> = stages.map(|s| (season.id, 0, s.dungeon, 1000)).collect();
        cleared(db, p[0].player_id, &runs);
        cleared(db, p[1].player_id, &runs);
        last_look(db, p[0].player_id, ended + 1);
        last_look(db, p[1].player_id, ended - 1);
        last_look(db, p[2].player_id, ended + 1);
    })
    .await;
    let is_rewards = |m: &&pb::MailBriefData| m.model_id == SEASON_REWARDS;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mails = mailbox(&mut c).await;
    let [rewards] = mails.iter().filter(is_rewards).collect::<Vec<_>>()[..] else {
        panic!("{:?}", models(&mails));
    };
    assert_eq!(rewards.send_time, end);
    assert!(!rewards.items.is_empty() && rewards.items.iter().all(|i| i.num > 0));
    for goal in &season.goals {
        let ask = pb::AbyssQuestRewardReq {
            season_id: season.id,
            condition_id: goal.condition,
        };
        c.send(&ask).await;
        let r: pb::AbyssQuestRewardRsp = reply_named(&mut c, "AbyssQuestRewardRsp").await.msg();
        assert_ne!(r.status, Status::Ok as i32, "goal {}", goal.condition);
    }
    drop(c);
    assert_eq!(mails_at_login(srv.gate, &players[0]).await, mails, "once");
    for p in &players[1..] {
        let mails = mails_at_login(srv.gate, p).await;
        assert!(!mails.iter().any(|m| is_rewards(&m)), "{}", p.0.name);
    }
}

/// Yesterday's wishing tasks done and not claimed: their rewards together in one mail. One left
/// undone gives nothing.
#[tokio::test]
async fn yesterdays_tasks_send_their_rewards() {
    const TASKS: [u32; 4] = [521_001, 522_001, 523_001, 524_001];
    let (srv, players) = server_with(&["two done", "none done"], |db, p| {
        for (p, done) in p.iter().zip([2, 0]) {
            daily_tasks(db, p.player_id, &TASKS);
            let yesterday = game_day_start() - DAY;
            db.put_counter(p.player_id, "wish_tasks_day", yesterday)
                .unwrap();
            for id in &TASKS[..done] {
                let quest = pb::Quest {
                    quest_id: *id,
                    status: pb::QuestStatus::Completed as i32,
                    bonus_times: 1,
                    ..Default::default()
                };
                let quest = quest.encode_to_vec();
                db.put_record(p.player_id, System::Quests, 0, (*id).into(), &quest)
                    .unwrap();
            }
        }
    })
    .await;
    let mails = mails_at_login(srv.gate, &players[0]).await;
    assert_eq!(models(&mails), [TASK_REWARDS]);
    let mut got = items(&mails[0]);
    got.sort_unstable();
    assert_eq!(
        got,
        [(102, 60), (125, 4)],
        "two tasks' Starstones and Wish Stones"
    );
    assert_eq!(mails_at_login(srv.gate, &players[0]).await, mails, "once");
    assert!(mails_at_login(srv.gate, &players[1]).await.is_empty());
}

/// At the last star the character's own gift comes before the reply, at no star before it.
#[tokio::test]
async fn a_character_at_their_last_star_sends_a_gift() {
    let (srv, players) = server_with(&["a"], |db, p| {
        character(db, p[0].player_id, MOLLY, 3);
        let certificate = game_data().characters[&MOLLY].repeat_item;
        give(db, p[0].player_id, certificate, 500);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let up = pb::CharacterStarUpReq { char_id: MOLLY };
    c.send(&up).await;
    assert_eq!(c.recv_one().await.name, "CharacterStarUpRsp", "star 4");
    c.send(&up).await;
    let told: pb::ReceiveMailNotice = next_named(&mut c, "ReceiveMailNotice").await.msg();
    let gift = told.mail.unwrap();
    assert_eq!((gift.model_id, items(&gift)), (2_020_021, vec![(114, 1)]));
    let r: pb::CharacterStarUpRsp = next_named(&mut c, "CharacterStarUpRsp").await.msg();
    assert_eq!((r.status, r.star), (Status::Ok as i32, 5));
    c.send(&up).await;
    let r: pb::CharacterStarUpRsp = next_named(&mut c, "CharacterStarUpRsp").await.msg();
    assert_eq!(r.status, Status::BadReq as i32);
    assert_eq!(models(&mailbox(&mut c).await), [2_020_021]);
}

/// Every mail the server sends by itself is a template the game has, and birthdays are real days.
#[test]
fn the_templates_are_there() {
    let data = game_data();
    for character in data.characters.keys() {
        for template in [*character, character * 10 + 1] {
            assert_eq!(data.mails.days_kept(template), Some(0), "{template}");
        }
    }
    let kept = [PLAYER_BIRTHDAY, SEASON_REWARDS, TASK_REWARDS, 14].map(|t| data.mails.days_kept(t));
    assert_eq!(kept, [Some(60), Some(0), Some(0), Some(0)]);
    assert_eq!(data.mails.days_kept(99), None);
    let year = days_from_civil(2025, 1, 1)..days_from_civil(2026, 1, 1);
    let born: usize = (year.map(civil))
        .map(|(_, month, day)| data.mails.born_on(month, day).len())
        .sum();
    assert_eq!(born, data.characters.len() - 1, "all but Sage");
}
