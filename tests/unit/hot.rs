//! The hot channel (game::hot): which channel the Hot Channel button and Auto-Join Popular
//! Channel pick, on a world filled by hand.

use bugfield::config::WorldSettings;
use bugfield::game::hot::{self, CHAT_WINDOW_MS, Candidate, MIN_CHATTERS, MIN_PLAYERS};
use bugfield::game::session::{Outbox, Outgoing};
use bugfield::game::world::{Known, Member, World};
use bugfield::gamedata::{ChannelRules, Limits, PLAZA};
use bugfield::proto::pb;
use tokio::sync::mpsc::Receiver;

/// The time the tests ask at (unix ms).
const NOW: i64 = 1_800_000_000_000;
const FIELD: u32 = 1;
const STAGE: u32 = 1000;
/// The player asking; in no channel unless a test puts them there.
const ME: u32 = 1;
/// Players whose plazas the tests fill.
const ANN: u32 = 100;
const BEA: u32 = 101;
/// Matchmaking's fill in these rules (the stage's: 3).
const FILL: usize = 6;

/// Matchmaking fills a channel to 6, by number to 8, following to 10; the stage 3/4/5; five
/// public channels.
fn rules() -> ChannelRules {
    ChannelRules {
        normal: Limits {
            fill: FILL,
            buffer: 8,
            max: 10,
        },
        stage: Limits {
            fill: 3,
            buffer: 4,
            max: 5,
        },
        stage_scene: STAGE,
        max_public: 5,
        ..Default::default()
    }
}

/// A world and the players put into it (their outboxes kept open).
struct Place {
    w: World,
    next: u32,
    inboxes: Vec<Receiver<Outgoing>>,
}

impl Place {
    fn new() -> Self {
        let known = [ME, ANN, BEA].map(|player_id| Known {
            player_id,
            label: player_id + 5000,
            name: format!("p{player_id}"),
        });
        Self {
            w: World::new(WorldSettings::default(), rules(), known),
            next: 1000,
            inboxes: Vec::new(),
        }
    }

    fn join(&mut self, player_id: u32, key: (u32, u32)) {
        let (outbox, rx) = Outbox::new();
        let card = pb::ScenePlayer {
            player_id,
            ..Default::default()
        };
        self.w.join(
            player_id,
            key,
            Member::new(outbox, card, Some((0, 0, 0)), None),
        );
        self.inboxes.push(rx);
    }

    /// `n` new players into the channel; their ids.
    fn fill(&mut self, key: (u32, u32), n: usize) -> Vec<u32> {
        (0..n)
            .map(|_| {
                self.next += 1;
                let id = self.next;
                self.join(id, key);
                id
            })
            .collect()
    }

    /// A line by `who` in the channel's chat, `ago_ms` before NOW.
    fn say(&mut self, key: (u32, u32), who: u32, ago_ms: i64) {
        let msg = pb::ChatMsgData {
            player_id: who,
            text: "hi".into(),
            send_time: NOW - ago_ms,
            ..Default::default()
        };
        self.w.chat.keep_in_channel(key, msg);
    }

    /// `n` of the channel's players chat once each, a minute ago; the channel's players.
    fn lively(&mut self, key: (u32, u32), players: usize, chatters: usize) -> Vec<u32> {
        let ids = self.fill(key, players);
        for &id in &ids[..chatters] {
            self.say(key, id, 60_000);
        }
        ids
    }

    fn lock(&mut self, owner: u32, info: pb::GardenBaseInfo) {
        self.w.set_plaza_lock((PLAZA, owner), info);
    }

    fn open(&mut self, owner: u32) {
        let info = pb::GardenBaseInfo {
            is_open: true,
            ..Default::default()
        };
        self.lock(owner, info);
    }

    fn hot(&self, scene_id: u32) -> Option<u32> {
        hot::channel(&self.w, ME, scene_id, NOW, |_| true)
    }
}

fn plaza(owner: u32) -> (u32, u32) {
    (PLAZA, owner)
}

/// A lively plaza of Ann's, open: `players` and `chatters`.
fn with_ann(players: usize, chatters: usize) -> Place {
    let mut p = Place::new();
    p.lively(plaza(ANN), players, chatters);
    p.open(ANN);
    p
}

fn closed_until(s: i64) -> pb::GardenBaseInfo {
    pb::GardenBaseInfo {
        is_open: false,
        password_expire_time: s,
        ..Default::default()
    }
}

fn password_until(s: i64) -> pb::GardenBaseInfo {
    pb::GardenBaseInfo {
        password: "1234".into(),
        ..closed_until(s)
    }
}

const NOW_S: i64 = NOW / 1000;

// --- the ranking ---------------------------------------------------------------------------

fn c(channel: u32, players: usize, chatters: usize, public: bool) -> Candidate {
    Candidate {
        channel,
        players,
        chatters,
        public,
    }
}

#[test]
fn chatters_come_first_then_players_then_public_then_the_lower_number() {
    assert_eq!(hot::best([]), None);
    let cases = [
        (
            vec![c(2, 6, 0, true), c(5, 3, 1, true)],
            5,
            "more chatters beat more players",
        ),
        (
            vec![c(2, 3, 2, true), c(5, 4, 2, true)],
            5,
            "equal chatters: more players",
        ),
        (
            vec![c(2, 3, 2, true), c(5, 3, 2, true)],
            2,
            "all equal: the lower number",
        ),
        (
            vec![c(100, 5, 2, false), c(3, 5, 2, true)],
            3,
            "all equal: public before a plaza",
        ),
        (
            vec![c(3, 5, 0, true), c(100, 3, 2, false)],
            100,
            "a chatting plaza beats a quiet public one",
        ),
        (
            vec![c(3, 5, 3, true), c(100, 6, 2, false)],
            3,
            "more chatters in public",
        ),
        (
            vec![c(100, 4, 3, false), c(101, 6, 2, false)],
            100,
            "plaza against plaza: chatters",
        ),
        (
            vec![c(100, 4, 2, false), c(101, 6, 2, false)],
            101,
            "plaza against plaza: players",
        ),
        (
            vec![c(101, 4, 2, false), c(100, 4, 2, false)],
            100,
            "plaza against plaza: the lower UID",
        ),
    ];
    for (candidates, want, why) in cases {
        assert_eq!(hot::best(candidates), Some(want), "{why}");
    }
}

#[test]
fn a_plaza_is_lively_from_three_players_and_two_chatters() {
    assert_eq!((MIN_PLAYERS, MIN_CHATTERS), (3, 2));
    for (players, chatters, want) in [
        (3, 2, true),
        (10, 9, true),
        (2, 2, false),
        (3, 1, false),
        (30, 0, false),
        (0, 0, false),
    ] {
        assert_eq!(
            hot::lively(players, chatters),
            want,
            "{players} players, {chatters} chatters"
        );
    }
}

// --- public channels -----------------------------------------------------------------------

#[test]
fn nobody_anywhere_is_the_first_public_channel() {
    let p = Place::new();
    assert_eq!(p.hot(PLAZA), Some(1));
    assert_eq!(p.hot(FIELD), Some(1));
}

#[test]
fn the_busiest_public_channel_with_room() {
    let mut p = Place::new();
    p.fill((PLAZA, 4), 2);
    assert_eq!(p.hot(PLAZA), Some(4), "the players' channel, not the first");
    p.fill((PLAZA, 2), 3);
    assert_eq!(p.hot(PLAZA), Some(2), "the one with more players");
    p.fill((PLAZA, 4), 1);
    assert_eq!(p.hot(PLAZA), Some(2), "equal players: the lower number");
    let quiet = p.fill((PLAZA, 5), 1)[0];
    p.say((PLAZA, 5), quiet, 1000);
    assert_eq!(
        p.hot(PLAZA),
        Some(5),
        "one chatter beats three quiet players"
    );
    assert_eq!(
        p.hot(FIELD),
        Some(1),
        "another scene's channels do not count"
    );
}

#[test]
fn a_full_channel_never_counts_however_lively() {
    let mut p = Place::new();
    p.lively((PLAZA, 1), FILL, 4);
    assert_eq!(p.hot(PLAZA), Some(2), "at its fill: the lowest with room");
    p.fill((PLAZA, 3), 1);
    assert_eq!(p.hot(PLAZA), Some(3), "the busiest with room");
}

#[test]
fn past_the_fill_by_number_or_by_following_it_is_skipped_too() {
    let mut p = Place::new();
    p.fill((PLAZA, 1), FILL + 2);
    assert_eq!(p.hot(PLAZA), Some(2));
}

#[test]
fn a_player_already_in_the_hot_channel_stays() {
    let mut p = Place::new();
    p.fill((PLAZA, 3), FILL - 1);
    p.join(ME, (PLAZA, 3));
    assert_eq!(
        p.hot(PLAZA),
        Some(3),
        "at its fill with the player in it: theirs counts"
    );
}

#[test]
fn the_stage_has_its_own_fill() {
    let mut p = Place::new();
    p.fill((STAGE, 1), 2);
    assert_eq!(p.hot(STAGE), Some(1), "below the stage's fill of 3");
    p.fill((STAGE, 1), 1);
    assert_eq!(p.hot(STAGE), Some(2), "at it");
}

#[test]
fn every_public_channel_full_and_no_plaza_is_none() {
    let mut p = Place::new();
    for n in 1..=5 {
        p.fill((PLAZA, n), FILL);
    }
    assert_eq!(p.hot(PLAZA), None);
    p.lively(plaza(ANN), 3, 2);
    p.open(ANN);
    assert_eq!(p.hot(PLAZA), Some(ANN), "a lively plaza still has room");
}

// --- when a plaza counts ---------------------------------------------------------------------

#[test]
fn an_open_plaza_with_three_players_and_two_chatters_is_hot() {
    assert_eq!(with_ann(3, 2).hot(PLAZA), Some(ANN));
}

#[test]
fn too_few_players_or_chatters_leave_a_plaza_out() {
    assert_eq!(with_ann(2, 2).hot(PLAZA), Some(1), "two players");
    assert_eq!(with_ann(3, 1).hot(PLAZA), Some(1), "one chatter");
    assert_eq!(with_ann(3, 0).hot(PLAZA), Some(1), "nobody chatting");
}

#[test]
fn lines_do_not_count_only_who_wrote_them() {
    let mut p = Place::new();
    let ids = p.fill(plaza(ANN), 3);
    for _ in 0..50 {
        p.say(plaza(ANN), ids[0], 1000);
    }
    p.open(ANN);
    assert_eq!(
        p.hot(PLAZA),
        Some(1),
        "fifty lines from one player: one chatter"
    );
}

#[test]
fn chat_counts_for_ten_minutes() {
    let mut p = Place::new();
    let ids = p.fill(plaza(ANN), 3);
    p.open(ANN);
    p.say(plaza(ANN), ids[0], CHAT_WINDOW_MS);
    p.say(plaza(ANN), ids[1], CHAT_WINDOW_MS + 60_000);
    assert_eq!(
        p.hot(PLAZA),
        Some(1),
        "one line at ten minutes, one at eleven"
    );
    p.say(plaza(ANN), ids[1], 5_000);
    assert_eq!(p.hot(PLAZA), Some(ANN), "both within ten minutes");
}

#[test]
fn a_chatter_who_left_no_longer_counts() {
    let mut p = with_ann(4, 2);
    let chatter = 1001;
    p.w.leave(chatter);
    assert_eq!(
        p.hot(PLAZA),
        Some(1),
        "one chatter left in, though three players are"
    );
    p.join(chatter, (PLAZA, 2));
    assert_eq!(
        p.hot(PLAZA),
        Some(2),
        "their line in Ann's plaza counts nowhere else"
    );
}

#[test]
fn the_owner_need_not_be_there_but_counts_when_chatting() {
    assert_eq!(
        with_ann(3, 2).hot(PLAZA),
        Some(ANN),
        "Ann is not in her plaza"
    );
    let mut p = Place::new();
    let visitors = p.fill(plaza(ANN), 2);
    p.join(ANN, plaza(ANN));
    p.say(plaza(ANN), ANN, 1000);
    p.say(plaza(ANN), visitors[0], 1000);
    p.open(ANN);
    assert_eq!(
        p.hot(PLAZA),
        Some(ANN),
        "Ann and a visitor chatting, three players"
    );
}

#[test]
fn a_closed_plaza_never_counts() {
    let mut p = with_ann(5, 4);
    p.lock(ANN, closed_until(NOW_S + 3600));
    assert_eq!(p.hot(PLAZA), Some(1));
    p.open(ANN);
    assert_eq!(p.hot(PLAZA), Some(ANN), "opened again");
}

#[test]
fn a_password_plaza_never_counts_until_the_password_runs_out() {
    let mut p = with_ann(5, 4);
    p.lock(ANN, password_until(NOW_S + 3600));
    assert_eq!(
        p.hot(PLAZA),
        Some(1),
        "friends may come in, matchmaking may not"
    );
    p.lock(ANN, password_until(NOW_S));
    assert_eq!(p.hot(PLAZA), Some(ANN), "the password ran out: open");
    p.lock(ANN, closed_until(NOW_S - 1));
    assert_eq!(p.hot(PLAZA), Some(ANN), "a closing that ran out: open");
}

#[test]
fn a_plaza_whose_lock_nobody_brought_never_counts() {
    let mut p = Place::new();
    p.lively(plaza(ANN), 3, 2);
    assert_eq!(p.hot(PLAZA), Some(1));
}

#[test]
fn a_full_plaza_never_counts() {
    assert_eq!(with_ann(FILL, 3).hot(PLAZA), Some(1));
}

#[test]
fn a_plaza_is_hot_only_in_the_plaza() {
    let mut p = Place::new();
    p.lively((FIELD, ANN), 5, 4);
    p.fill((FIELD, 3), 1);
    assert_eq!(
        p.hot(FIELD),
        Some(3),
        "a player's own field channel never counts"
    );
}

#[test]
fn a_plaza_that_cannot_be_entered_this_way_gives_the_next() {
    let mut p = with_ann(4, 3);
    p.lively(plaza(BEA), 3, 2);
    p.open(BEA);
    p.fill((PLAZA, 2), 1);
    let not_ann = |owner| owner != ANN;
    assert_eq!(hot::channel(&p.w, ME, PLAZA, NOW, not_ann), Some(BEA));
    let none = |_| false;
    assert_eq!(
        hot::channel(&p.w, ME, PLAZA, NOW, none),
        Some(2),
        "the best public"
    );
}

// --- a plaza against the public channels -----------------------------------------------------

#[test]
fn a_chatting_plaza_against_a_busier_quiet_public_channel() {
    let mut p = with_ann(3, 2);
    p.fill((PLAZA, 1), 5);
    assert_eq!(
        p.hot(PLAZA),
        Some(ANN),
        "five quiet against three with two chatting"
    );
}

#[test]
fn a_plaza_against_public_channels_by_chat_then_players() {
    let cases = [
        ((5, 1), (3, 2), ANN, "more chatters in the plaza"),
        ((5, 2), (3, 2), 1, "equal chatters, more players in public"),
        (
            (2, 2),
            (3, 2),
            ANN,
            "equal chatters, more players in the plaza",
        ),
        ((5, 2), (5, 2), 1, "all equal: public"),
        (
            (4, 3),
            (5, 2),
            1,
            "more chatters in public, more players in the plaza",
        ),
        ((5, 0), (2, 2), 1, "the plaza is not lively"),
    ];
    for ((public, public_chat), (players, chatters), want, why) in cases {
        let mut p = with_ann(players, chatters);
        p.lively((PLAZA, 1), public, public_chat);
        assert_eq!(p.hot(PLAZA), Some(want), "{why}");
    }
}

#[test]
fn plazas_against_each_other() {
    let two = |(a_players, a_chat), (b_players, b_chat)| {
        let mut p = with_ann(a_players, a_chat);
        p.lively(plaza(BEA), b_players, b_chat);
        p.open(BEA);
        p
    };
    assert_eq!(two((4, 3), (5, 2)).hot(PLAZA), Some(ANN), "chatters");
    assert_eq!(two((4, 2), (5, 2)).hot(PLAZA), Some(BEA), "then players");
    assert_eq!(
        two((4, 2), (4, 2)).hot(PLAZA),
        Some(ANN),
        "then the lower UID"
    );
    let mut p = two((4, 3), (5, 2));
    p.fill((PLAZA, 1), 5);
    assert_eq!(
        p.hot(PLAZA),
        Some(ANN),
        "and against a quiet public channel"
    );
}

#[test]
fn a_field_ranks_its_public_channels_the_same_way() {
    let mut p = Place::new();
    p.fill((FIELD, 2), 3);
    assert_eq!(p.hot(FIELD), Some(2), "the busiest");
    let one = p.fill((FIELD, 4), 1)[0];
    p.say((FIELD, 4), one, 1000);
    assert_eq!(p.hot(FIELD), Some(4), "one chatting beats three quiet");
    p.fill((FIELD, 4), FILL - 1);
    assert_eq!(p.hot(FIELD), Some(2), "full now: the next");
    p.lively((PLAZA, 3), 5, 4);
    assert_eq!(
        p.hot(FIELD),
        Some(2),
        "the plaza's channels count only in the plaza"
    );
}
