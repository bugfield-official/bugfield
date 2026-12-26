//! Gaps (game::gaps): opened by who found them, joined by friends, and what they pay.

use std::net::SocketAddr;

use bugfield::log::{unix_ms, unix_now};
use bugfield::proto::{MsgId, Status, pb};
use bugfield::store::{Db, FoundGap, GapMember, OpenGap, PlayerRow};

use crate::common::{
    Client, befriend, game_day, game_day_start, give, held, login, next_named, reply_named,
    server_on_settings, server_with, settings, try_named,
};

const UNLOCK: u32 = 100_000_023;
const STAMINA: u32 = 10;
const STARSTONES: u32 = 102;
const GOLD: u32 = 101;
const TICKET: u32 = 104;
const EXP: u32 = 1;
const FELINE_TOKENS: u32 = 109;
const REWARD_MAIL: u32 = 6;
const HOUR_MS: i64 = 3_600_000;
const OK: i32 = Status::Ok as i32;

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn own(c: &mut Client) -> pb::SelfIntervalInitRsp {
    ask(c, &pb::SelfIntervalInitReq {}).await
}

async fn friends(c: &mut Client) -> pb::FriendIntervalInitRsp {
    ask(c, &pb::FriendIntervalInitReq {}).await
}

async fn open(c: &mut Client) -> pb::IntervalStartRsp {
    ask(c, &pb::IntervalStartReq {}).await
}

async fn join(c: &mut Client, friend_id: u32, opened: i64) -> pb::IntervalJoinRsp {
    let interval_param = opened.to_string();
    let req = pb::IntervalJoinReq {
        friend_id,
        interval_param,
    };
    ask(c, &req).await
}

async fn hurry(c: &mut Client) -> pb::IntervalQuickRsp {
    ask(c, &pb::IntervalQuickReq {}).await
}

async fn reward(c: &mut Client, friend_id: u32, opened: i64) -> pb::IntervalRewardRsp {
    let interval_param = opened.to_string();
    let req = pb::IntervalRewardReq {
        friend_id,
        interval_param,
    };
    ask(c, &req).await
}

async fn enter(gate: SocketAddr, p: &(PlayerRow, String)) -> Client {
    login(gate, &p.0, &p.1).await.0
}

async fn leave(c: Client) {
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
}

/// Everyone can use gaps and has the Stamina and Starstones for them.
fn ready(db: &Db, players: &[PlayerRow]) {
    for p in players {
        for (item, n) in [(UNLOCK, 1), (STAMINA, 100), (STARSTONES, 5000)] {
            give(db, p.player_id, item, n);
        }
    }
}

fn found(db: &Db, p: &PlayerRow, gap: u32, until: i64) {
    let player_id = p.player_id;
    db.put_found_gap(FoundGap {
        player_id,
        gap,
        until,
    })
    .unwrap();
}

/// A gap opened an hour before its end by the first of these, joined by the others.
fn opened(db: &Db, players: &[&PlayerRow], gap: u32, finish: i64) -> i64 {
    let opened = finish - HOUR_MS;
    let members = (players.iter())
        .map(|p| GapMember {
            player_id: p.player_id,
            joined: opened,
            rewarded: false,
        })
        .collect();
    db.put_open_gap(&OpenGap {
        owner: players[0].player_id,
        opened,
        gap,
        finish,
        members,
    })
    .unwrap();
    opened
}

fn gained(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let count = |d: &pb::ItemDetail| {
        let item = d.main_item.as_ref()?;
        match item.item.as_ref()? {
            pb::item_info::Item::BaseItem(b) => Some((item.item_id, b.num)),
            _ => None,
        }
    };
    items.iter().filter_map(count).collect()
}

/// (player, has their reward) of everyone in a gap.
fn members(gap: &pb::IntervalInfo) -> Vec<(u32, bool)> {
    let member = |m: &pb::FriendIntervalInfo| (m.player_id, m.is_reward);
    gap.member.iter().map(member).collect()
}

/// A found gap waits to be opened, then runs its time, for the opener's Stamina; it is the same
/// after a login.
#[tokio::test]
async fn a_found_gap_is_opened() {
    let until = unix_ms() + HOUR_MS;
    let (srv, players) = server_with(&["a"], |db, p| {
        ready(db, p);
        found(db, &p[0], 102, until);
    })
    .await;
    let me = players[0].0.player_id;
    let mut c = enter(srv.gate, &players[0]).await;
    let r = own(&mut c).await;
    assert_eq!((r.interval_id, r.end_time, r.is_start), (102, until, false));
    assert!(r.interval.is_none());

    let before = unix_ms();
    let r = open(&mut c).await;
    assert_eq!((r.status, r.explore_id), (OK, 102));
    assert!((before..=unix_ms()).contains(&(r.finish_time - 6 * HOUR_MS)));
    let shown = own(&mut c).await;
    let gap = shown.interval.clone().expect("the open gap");
    assert_eq!((shown.is_start, shown.interval_id), (true, 0));
    assert_eq!((gap.player_id, gap.interval_id), (me, 102));
    assert_eq!(gap.finish_time, r.finish_time);
    assert_eq!(gap.create_time, r.finish_time - 6 * HOUR_MS);
    assert_eq!(members(&gap), [(me, false)]);
    assert_eq!(gap.member[0].nick_name, players[0].0.name);
    assert_eq!(gap.member[0].join_time, gap.create_time);
    assert_eq!(open(&mut c).await.status, Status::Fail as i32, "just one");
    leave(c).await;
    let (mut c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(own(&mut c).await, shown);
    assert_eq!(held(&frames, STAMINA), 75);
}

/// Friends who join, online or not at the time others look, take a tenth off the time left each,
/// and the others in the gap hear of it. It stands with each of the owner's friends.
#[tokio::test]
async fn friends_join_and_shorten_a_gap() {
    let finish = unix_ms() + 10 * HOUR_MS;
    let (srv, players) = server_with(&["owner", "b", "c", "stranger"], |db, p| {
        ready(db, p);
        befriend(db, p[0].player_id, p[1].player_id, 0);
        befriend(db, p[0].player_id, p[2].player_id, 0);
        opened(db, &[&p[0]], 103, finish);
    })
    .await;
    let id = |i: usize| players[i].0.player_id;
    let at = finish - HOUR_MS;
    let mut a = enter(srv.gate, &players[0]).await;
    let mut b = enter(srv.gate, &players[1]).await;
    let r = friends(&mut b).await;
    assert_eq!((r.friend_infos.len(), r.join_infos.len()), (1, 0));
    assert_eq!(members(&r.friend_infos[0]), [(id(0), false)]);

    let r = join(&mut b, id(0), at).await;
    assert_eq!((r.status, r.explore_id), (OK, 103));
    let left = (finish - unix_ms()) * 9 / 10;
    assert!((r.finish_time - unix_ms() - left).abs() < 2000);
    let n: pb::IntervalChangeNotice = next_named(&mut a, "IntervalChangeNotice").await.msg();
    let told = (n.player_id, n.interval_id, n.finish_time);
    assert_eq!((n.status, told), (OK, (id(0), 103, r.finish_time)));
    let first = r.finish_time;
    leave(b).await;

    let mut c = enter(srv.gate, &players[2]).await;
    let r = join(&mut c, id(0), at).await;
    assert!(r.finish_time < first - HOUR_MS / 2, "a tenth of the rest");
    let gaps = friends(&mut c).await.friend_infos;
    let want = [(id(0), false), (id(1), false), (id(2), false)];
    assert_eq!(members(&gaps[0]), want, "one of them offline");
    assert_eq!(gaps[0].member[1].nick_name, players[1].0.name);
    assert_eq!(gaps[0].finish_time, r.finish_time);
    assert_eq!(own(&mut a).await.interval.as_ref(), Some(&gaps[0]));
    let none = try_named(&mut c, "IntervalChangeNotice", 200).await;
    assert!(none.is_none(), "who joins has the reply");
    leave(c).await;
    let (_c, frames) = login(srv.gate, &players[2].0, &players[2].1).await;
    assert_eq!(held(&frames, STAMINA), 85);

    let mut other = enter(srv.gate, &players[3]).await;
    let r = friends(&mut other).await;
    assert_eq!((r.friend_infos.len(), r.join_infos.len()), (0, 0));
}

/// Every refusal of opening, joining, hurrying and claiming; none costs anything.
#[tokio::test]
async fn what_gaps_refuse() {
    let now = unix_ms();
    let names = ["a", "friend", "done", "late", "closed", "poor"];
    let (srv, players) = server_with(&names, |db, p| {
        ready(db, &p[..4]);
        give(db, p[5].player_id, UNLOCK, 1);
        give(db, p[5].player_id, STAMINA, 1);
        for friend in &p[1..3] {
            befriend(db, p[0].player_id, friend.player_id, 0);
        }
        befriend(db, p[5].player_id, p[1].player_id, 0);
        opened(db, &[&p[1]], 101, now + HOUR_MS);
        opened(db, &[&p[2]], 101, now - 1);
        found(db, &p[3], 101, now - 1);
        found(db, &p[5], 101, now + HOUR_MS);
    })
    .await;
    let id = |i: usize| players[i].0.player_id;
    let mut c = enter(srv.gate, &players[0]).await;
    let nothing = own(&mut c).await;
    assert_eq!((nothing.status, nothing.interval_id), (OK, 0));
    assert!(!nothing.is_start && nothing.interval.is_none());
    assert_eq!(open(&mut c).await.status, Status::Fail as i32);
    assert_eq!(hurry(&mut c).await.status, Status::Fail as i32);
    let none = Status::IntervalNotExists as i32;
    let no_friend = Status::FriendNotExist as i32;
    assert_eq!(join(&mut c, 0, 0).await.status, no_friend);
    assert_eq!(join(&mut c, id(3), now).await.status, no_friend);
    assert_eq!(join(&mut c, id(0), now).await.status, no_friend);
    assert_eq!(
        join(&mut c, id(1), now + 1).await.status,
        none,
        "another time"
    );
    let words = pb::IntervalJoinReq {
        friend_id: id(1),
        interval_param: "now".into(),
    };
    let words: pb::IntervalJoinRsp = ask(&mut c, &words).await;
    assert_eq!(words.status, none);
    let done = join(&mut c, id(2), now - 1 - HOUR_MS).await.status;
    assert_eq!(done, Status::IntervalFinish as i32);
    assert_eq!(reward(&mut c, 0, 0).await.status, none);
    assert_eq!(reward(&mut c, id(1), now).await.status, none, "not in it");
    assert_eq!(join(&mut c, id(1), now).await.status, OK);
    let twice = join(&mut c, id(1), now).await.status;
    assert_eq!(twice, Status::BadReq as i32);
    let early = reward(&mut c, id(1), now).await.status;
    assert_eq!(early, Status::IntervalNotFinish as i32);
    leave(c).await;
    let (_c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, STAMINA), 90, "one join paid");

    let mut c = enter(srv.gate, &players[2]).await;
    let done = hurry(&mut c).await.status;
    assert_eq!(done, Status::IntervalFinish as i32);
    let mut c = enter(srv.gate, &players[3]).await;
    assert_eq!(own(&mut c).await, nothing, "gone");
    assert_eq!(open(&mut c).await.status, Status::IntervalOverdue as i32);
    let mut c = enter(srv.gate, &players[4]).await;
    let closed = Status::FunctionUnlock as i32;
    assert_eq!(open(&mut c).await.status, closed);
    assert_eq!(join(&mut c, id(1), now).await.status, closed);
    let mut c = enter(srv.gate, &players[5]).await;
    let poor = Status::ItemNotEnough as i32;
    assert_eq!(open(&mut c).await.status, poor);
    assert_eq!(join(&mut c, id(1), now).await.status, poor);
    let gap = &friends(&mut c).await.friend_infos[0];
    assert_eq!(members(gap).len(), 2, "not joined");
    assert_eq!(own(&mut c).await.interval_id, 101, "still to be opened");
}

/// The owner ends a gap at once for ten Starstones a whole minute; then each in it has one reward,
/// shown to the others as had, and the gap goes with the last one's.
#[tokio::test]
async fn a_finished_gap_pays_everyone_in_it_once() {
    let finish = unix_ms() + HOUR_MS;
    let (srv, players) = server_with(&["owner", "b"], |db, p| {
        ready(db, p);
        befriend(db, p[0].player_id, p[1].player_id, 0);
        opened(db, &[&p[0], &p[1]], 101, finish);
    })
    .await;
    let (owner, at) = (players[0].0.player_id, finish - HOUR_MS);
    let mut a = enter(srv.gate, &players[0]).await;
    let mut b = enter(srv.gate, &players[1]).await;
    let r = hurry(&mut a).await;
    assert_eq!((r.status, r.explore_id), (OK, 101));
    assert!(r.finish_time <= unix_ms());
    let n: pb::IntervalChangeNotice = next_named(&mut b, "IntervalChangeNotice").await.msg();
    assert_eq!(n.finish_time, r.finish_time);

    let r = reward(&mut b, owner, at).await;
    assert_eq!((r.status, r.friend_id, r.explore_id), (OK, owner, 101));
    assert!(gained(&r.rewards).contains(&(FELINE_TOKENS, 160)));
    let twice = reward(&mut b, owner, at).await.status;
    assert_eq!(twice, Status::AlreadyGotReward as i32);
    let lists = friends(&mut b).await;
    assert_eq!((lists.friend_infos.len(), lists.join_infos.len()), (0, 0));

    let gap = own(&mut a).await.interval.expect("until claimed");
    assert!(members(&gap)[1].1, "had by who joined");
    let r = reward(&mut a, owner, at).await;
    assert!(gained(&r.rewards).contains(&(FELINE_TOKENS, 265)));
    assert!(!own(&mut a).await.is_start);
    let gone = reward(&mut a, owner, at).await.status;
    assert_eq!(gone, Status::IntervalNotExists as i32);
    leave(a).await;
    let (_a, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(held(&frames, STARSTONES), 5000 - 590, "59 whole minutes");
    let kept = srv.store.call(|db| db.open_gaps()).await.unwrap();
    assert_eq!(kept, []);
}

/// What each gap pays its owner and who joined: EXP, Feline Tokens and gold always; a season's key
/// and a Recruit Ticket by their chances.
#[tokio::test]
async fn gaps_pay_by_their_place_and_ones_part() {
    let done = unix_ms() - 1000;
    // Gap, (EXP, Feline Tokens, gold from .. to) of the owner and of who joined.
    let cases = [
        (101, [(200, 265, 2000, 3800), (100, 160, 1000, 1900)]),
        (102, [(250, 330, 2500, 4700), (120, 200, 1200, 2300)]),
        (103, [(300, 400, 3000, 5600), (150, 240, 1500, 2800)]),
    ];
    for chance in [100.0, 0.0] {
        let mut s = settings();
        (s.gaps.key_percent, s.gaps.ticket_percent) = (chance, chance);
        let names = ["1", "2", "3", "joiner"];
        let db = Db::open_in_memory().unwrap();
        let (srv, players) = server_on_settings(db, &names, s, |db, p| {
            ready(db, p);
            for (owner, (gap, _)) in p.iter().zip(cases) {
                opened(db, &[owner, &p[3]], gap, done);
            }
        })
        .await;
        for (owner, (gap, parts)) in players.iter().zip(cases) {
            for (player, part) in [owner, &players[3]].into_iter().zip(parts) {
                let mut c = enter(srv.gate, player).await;
                let r = reward(&mut c, owner.0.player_id, done - HOUR_MS).await;
                let items = gained(&r.rewards);
                let count = |item| items.iter().find(|i| i.0 == item).map(|i| i.1);
                let why = format!("gap {gap}, chance {chance}: {items:?}");
                assert_eq!(count(EXP), Some(part.0), "{why}");
                assert_eq!(count(FELINE_TOKENS), Some(part.1), "{why}");
                let gold = count(GOLD).expect("gold");
                assert!((part.2..=part.3).contains(&gold), "{why}");
                assert_eq!(count(TICKET), (chance > 0.0).then_some(1), "{why}");
                let keys = items.iter().filter(|i| (711..=714).contains(&i.0));
                assert_eq!(keys.count(), usize::from(chance > 0.0), "{why}");
                leave(c).await;
            }
        }
    }
}

/// A gap finished before the game day and not claimed pays by mail at the day's first login, once;
/// one finished since waits in the lists.
#[tokio::test]
async fn yesterdays_gaps_pay_by_mail() {
    let day = game_day_start() * 1000;
    let (srv, players) = server_with(&["a", "b"], |db, p| {
        ready(db, p);
        for p in p {
            db.put_counter(p.player_id, "sign_in_day", game_day() - 1)
                .unwrap();
        }
        opened(db, &[&p[0]], 101, day - 1);
        opened(db, &[&p[1], &p[0]], 103, day - HOUR_MS);
        opened(db, &[&p[1], &p[0]], 102, day);
    })
    .await;
    let mut counts = vec![];
    for (player, sums) in players.iter().zip([vec![240, 265], vec![400]]) {
        let mut c = enter(srv.gate, player).await;
        let r: pb::GetMailsRsp = ask(&mut c, &pb::GetMailsReq::default()).await;
        let sent = r.mails.iter().filter(|m| m.model_id == REWARD_MAIL);
        let mails: Vec<&pb::MailBriefData> = sent.collect();
        let items = mails.iter().flat_map(|m| &m.items);
        let mut tokens: Vec<i64> = (items.filter(|i| i.item_id == FELINE_TOKENS))
            .map(|i| i.num)
            .collect();
        tokens.sort_unstable();
        assert_eq!(tokens, sums, "{}", player.0.name);
        for m in &mails {
            assert_eq!(m.overdue_day, 30);
            assert!((unix_now() - m.send_time) < 10);
        }
        counts.push(mails.len());
        let (own, friends) = (own(&mut c).await, friends(&mut c).await);
        let waits: Vec<u32> = (own.interval.iter().chain(&friends.join_infos))
            .map(|g| g.interval_id)
            .collect();
        assert_eq!(waits, [102], "{}", player.0.name);
        leave(c).await;
    }
    for (player, count) in players.iter().zip(counts) {
        let mut c = enter(srv.gate, player).await;
        let r: pb::GetMailsRsp = ask(&mut c, &pb::GetMailsReq::default()).await;
        let again = r.mails.iter().filter(|m| m.model_id == REWARD_MAIL);
        assert_eq!(again.count(), count, "no second time");
        leave(c).await;
    }
}
