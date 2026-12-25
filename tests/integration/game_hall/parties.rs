//! Parties, the beacon and the call-in.

use bugfield::proto::{MsgId, Status, pb};

use super::*;
use bugfield::store::{OutboxMail, System};

use crate::common::{
    CHAR, SECOND, enter_field, finish_story, game_data, next_named, story_last_quest,
};

// --- the tables -----------------------------------------------------------------------------

#[test]
fn the_tables_give_two_modes_and_the_party_rules() {
    let hall = &game_data().game_hall;
    for (mode, play_mode) in [(BALLOONS, 1), (PARKOUR, 2)] {
        let s = hall.sub_mode(mode.0, mode.1).expect("a Global mode");
        assert_eq!(
            (s.mode_id, s.sub_mode_id, s.play_mode),
            (mode.0, mode.1, play_mode)
        );
        assert_eq!((s.min_players, s.max_players), (3, 16));
        assert_eq!(s.cost, Some((117, 1)), "1 Game Coin");
        assert!(!s.maps.is_empty());
    }
    assert!(hall.sub_mode(SPEAR.0, SPEAR.1).is_none(), "no Global mode");
    assert!(
        hall.sub_mode(BALLOONS.0, PARKOUR.1).is_none(),
        "another mode's"
    );
    assert_eq!(hall.name_max, 20);
    assert_eq!(hall.beacon_reach, i64::from(REACH));
    assert_eq!(hall.kick_rejoin_s, 15_120);
}

// --- outside a party ------------------------------------------------------------------------

/// Empty requests from a player in no party: each refusal, and the requests answered with
/// PlayerNotInMPTeamNotice{msg_id, packet_id} instead of a reply.
#[tokio::test]
async fn outside_a_party_every_request_is_refused() {
    let mut h = hall(&["alone"], false).await;
    use Status as S;
    assert_eq!(
        h.status::<_, pb::MpTeamCreateRsp>(0, &pb::MpTeamCreateReq::default())
            .await,
        S::BadReq as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamInfoRsp>(0, &pb::MpTeamInfoReq::default())
            .await,
        S::BadReq as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(0, &pb::MpTeamJoinReq::default())
            .await,
        S::MpTeamNotExist as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamQuitRsp>(0, &pb::MpTeamQuitReq::default())
            .await,
        S::MpNotInTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamDismissRsp>(0, &pb::MpTeamDismissReq::default())
            .await,
        S::MpNotInTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamRenameRsp>(0, &pb::MpTeamRenameReq::default())
            .await,
        S::MpNotInTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamGameModeChangeRsp>(0, &pb::MpTeamGameModeChangeReq::default())
            .await,
        S::MpNotInTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpBeaconPlayerReadyRsp>(0, &pb::MpBeaconPlayerReadyReq::default())
            .await,
        S::MpTeamNotExist as i32
    );
    assert_eq!(
        h.status::<_, pb::GenericSceneARsp>(0, &pb::GenericSceneAReq::default())
            .await,
        S::BadReq as i32
    );
    let invite = pb::MpTeamInviteReq { target_id: 1 };
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite).await,
        S::MpInviterNotInTeam as i32
    );
    let kick = pb::MpTeamKickMemberReq { target_id: 1 };
    assert_eq!(
        h.status::<_, pb::MpTeamKickMemberRsp>(0, &kick).await,
        S::MpNotInTeam as i32
    );
    let swap = h.act(0, &pb::MpSwapCharacterReq::default()).await;
    not_in_party(&swap, pb::MpSwapCharacterReq::ID, h.cs[0].pkt);
    let beacon = h.act(0, &pb::MpBeaconActionReq::default()).await;
    not_in_party(&beacon, pb::MpBeaconActionReq::ID, h.cs[0].pkt);
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &pb::MpGameStartReq::default())
            .await,
        S::MpBeaconNotExist as i32
    );
    let ready = h.act(0, &pb::MpPlayRoomReadyReq::default()).await;
    not_in_party(&ready, pb::MpPlayRoomReadyReq::ID, h.cs[0].pkt);
    let event = h.act(0, &pb::MpPlayRoomEventReq::default()).await;
    not_in_party(&event, pb::MpPlayRoomEventReq::ID, h.cs[0].pkt);
    let exit = h.act(0, &pb::MpPlayRoomExitReq::default()).await;
    not_in_party(&exit, pb::MpPlayRoomExitReq::ID, h.cs[0].pkt);
}

// --- making a party -------------------------------------------------------------------------

/// The name trimmed, team_id = the leader's id, the leader its one member playing the
/// character asked, the mode's most players; anyone can look it up; one party at a time.
#[tokio::test]
async fn a_party_is_made() {
    let mut h = hall(&["leader", "other"], false).await;
    let r = h.create(0, PARKOUR).await;
    let d = r.team_detail.unwrap();
    let base = d.base.unwrap();
    assert_eq!(base.team_id, h.ids[0]);
    assert_eq!(base.team_name, "leader's", "trailing space dropped");
    assert_eq!((base.current_members, base.max_members), (1, 16));
    let mode = base.mode_info.unwrap();
    assert_eq!(
        (mode.mode_id, mode.sub_mode_id, mode.game_mode),
        (PARKOUR.0, PARKOUR.1, 2)
    );
    let members = d.members.unwrap();
    assert_eq!(members.leader, h.ids[0]);
    let me = &members.members[&h.ids[0]];
    assert_eq!(me.player_id, h.ids[0]);
    let character = me.player_info.as_ref().unwrap().character.as_ref().unwrap();
    assert_eq!(character.character_id, CHAR);
    assert_eq!(me.player_brief.as_ref().unwrap().player_id, h.ids[0]);

    let info = pb::MpTeamInfoReq { team_id: h.ids[0] };
    let got: pb::MpTeamInfoRsp = reply(&h.act(1, &info).await);
    assert_eq!(got.status, Status::Ok as i32);
    assert_eq!(got.team_detail.unwrap().base.unwrap().team_name, "leader's");
    let none = pb::MpTeamInfoReq { team_id: h.ids[1] };
    assert_eq!(
        h.status::<_, pb::MpTeamInfoRsp>(1, &none).await,
        Status::MpTeamNotExist as i32
    );

    let again = create_req("again", BALLOONS, CHAR);
    assert_eq!(
        h.status::<_, pb::MpTeamCreateRsp>(0, &again).await,
        Status::MpAlreadyInTeam as i32
    );
}

/// Every check of a new party: its mode, its name (empty, too long, only digits, control
/// characters; 20 characters, counted as characters, fit) and the character.
#[tokio::test]
async fn a_party_needs_a_global_mode_a_fair_name_and_an_owned_character() {
    let mut h = hall(&["leader"], false).await;
    use Status as S;
    let cases: [(&str, (u32, u32), u32, Status); 11] = [
        ("x", SPEAR, CHAR, S::MpInvalidTeamType),
        ("x", (BALLOONS.0, PARKOUR.1), CHAR, S::MpInvalidTeamType),
        ("x", (9_999, 999_999), CHAR, S::MpInvalidTeamType),
        ("", BALLOONS, CHAR, S::MpTeamNameEmpty),
        ("   ", BALLOONS, CHAR, S::MpTeamNameEmpty),
        (
            "abcdefghijklmnopqrstu",
            BALLOONS,
            CHAR,
            S::MpTeamNameTooLong,
        ),
        ("2024", BALLOONS, CHAR, S::MpTeamNamePureDigit),
        ("a\tb", BALLOONS, CHAR, S::MpTeamNameInvalid),
        ("a\u{7}", BALLOONS, CHAR, S::MpTeamNameInvalid),
        ("x", BALLOONS, NOT_OWNED, S::MpCharacterInvalid),
        ("x", BALLOONS, 0, S::MpCharacterInvalid),
    ];
    for (name, mode, ch, want) in cases {
        let got = h
            .status::<_, pb::MpTeamCreateRsp>(0, &create_req(name, mode, ch))
            .await;
        assert_eq!(got, want as i32, "{name:?} {mode:?} {ch}");
    }
    let fits = "光".repeat(20);
    let fits = fits.as_str();
    let long = "光".repeat(21);
    let got = h
        .status::<_, pb::MpTeamCreateRsp>(0, &create_req(&long, BALLOONS, CHAR))
        .await;
    assert_eq!(got, S::MpTeamNameTooLong as i32, "21 characters");
    let r: pb::MpTeamCreateRsp = reply(&h.act(0, &create_req(fits, BALLOONS, SECOND)).await);
    assert_eq!(r.status, Status::Ok as i32, "20 characters");
    let d = r.team_detail.unwrap();
    assert_eq!(d.base.unwrap().team_name, fits);
    let me = &d.members.unwrap().members[&h.ids[0]];
    assert_eq!(
        me.player_info
            .as_ref()
            .unwrap()
            .character
            .as_ref()
            .unwrap()
            .character_id,
        SECOND
    );
}

// --- joining, leaving -----------------------------------------------------------------------

/// The joiner gets the party, then like every member MPTeamMemberNotice (everyone, the joiner
/// included: their client shows the members from it), then the beacon with the joiner not
/// ready; the channel gets the beacon too.
#[tokio::test]
async fn a_joiner_is_shown_to_the_party_and_the_channel() {
    let mut h = hall(&["leader", "joiner", "bystander"], true).await;
    h.create(0, PARKOUR).await;
    h.placed(0, 100).await;
    let req = pb::MpTeamJoinReq {
        team_id: h.ids[0],
        character_id: SECOND,
    };
    let got = h.act(1, &req).await;
    assert_eq!(
        names(&got),
        [
            "MPTeamJoinRsp",
            "MPTeamMemberNotice",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice"
        ]
    );
    let r: pb::MpTeamJoinRsp = reply(&got);
    assert_eq!(r.status, Status::Ok as i32);
    let d = r.team_detail.unwrap();
    assert_eq!(d.base.unwrap().current_members, 2);
    assert_eq!(member_ids(&d.members), sorted(vec![h.ids[0], h.ids[1]]));
    let mine: Vec<pb::MpTeamMemberNotice> = notices(&got);
    assert_eq!(mine[0].team_id, h.ids[0]);
    assert_eq!(
        member_ids(&mine[0].members),
        sorted(vec![h.ids[0], h.ids[1]]),
        "the joiner among them"
    );
    let heard = h.heard().await;
    let leader = &heard[0];
    assert_eq!(
        names(leader),
        [
            "MPTeamMemberNotice",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice"
        ]
    );
    let m: Vec<pb::MpTeamMemberNotice> = notices(leader);
    assert_eq!(m[0].team_id, h.ids[0]);
    assert_eq!(member_ids(&m[0].members), sorted(vec![h.ids[0], h.ids[1]]));
    let b = team_beacon(leader)[0].clone().unwrap();
    assert_eq!(
        answers(&b),
        sorted_pairs(&[(h.ids[0], false), (h.ids[1], false)])
    );
    let seen = scene_beacons(&heard[2]);
    assert_eq!(seen.len(), 1, "the bystander");
    assert_eq!(answers(&seen[0].beacons[&h.ids[0]]), answers(&b));
    assert!(
        notices::<pb::MpTeamMemberNotice>(&heard[2]).is_empty(),
        "not the bystander's party"
    );

    // A party without a beacon: the reply and the members only.
    h.create(2, BALLOONS).await;
    h.quiet().await;
    let got = h.act(1, &pb::MpTeamQuitReq::default()).await;
    assert_eq!(names(&got)[0], "MPTeamQuitRsp");
    h.quiet().await;
    let req = pb::MpTeamJoinReq {
        team_id: h.ids[2],
        character_id: SECOND,
    };
    let got = h.act(1, &req).await;
    assert_eq!(names(&got), ["MPTeamJoinRsp", "MPTeamMemberNotice"]);
    let heard = h.heard().await;
    assert_eq!(names(&heard[2]), ["MPTeamMemberNotice"], "the leader");
}

fn sorted_pairs(v: &[(u32, bool)]) -> Vec<(u32, bool)> {
    let mut v = v.to_vec();
    v.sort();
    v
}

/// Refused joins: no such party, the party one is in, another party, a character not owned,
/// a party calling in.
#[tokio::test]
async fn joins_are_refused_when_they_cannot_be() {
    let mut h = hall(&["a", "b", "c", "d"], true).await;
    use Status as S;
    h.create(0, BALLOONS).await;
    h.create(1, BALLOONS).await;
    let join = |team_id: u32, character_id: u32| pb::MpTeamJoinReq {
        team_id,
        character_id,
    };
    let (a, b) = (h.ids[0], h.ids[1]);
    h.quiet().await;
    let got = h.act(2, &join(h.ids[3], CHAR)).await;
    assert_eq!(
        reply::<pb::MpTeamJoinRsp>(&got).status,
        S::MpTeamNotExist as i32
    );
    assert_eq!(
        names(&got),
        ["MPTeamJoinRsp"],
        "a refused join: the reply only"
    );
    let got = h.act(2, &join(a, NOT_OWNED)).await;
    assert_eq!(names(&got), ["MPTeamJoinRsp"]);
    let told: Vec<_> = h.heard().await.iter().map(|f| names(f)).collect();
    assert!(told.iter().all(|f| f.is_empty()), "no one told: {told:?}");
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(0, &join(a, CHAR)).await,
        S::MpPlayerAlreadyInTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(1, &join(a, CHAR)).await,
        S::MpAlreadyInTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(2, &join(a, NOT_OWNED))
            .await,
        S::MpCharacterInvalid as i32
    );
    h.join(2, 1).await;
    h.join(3, 1).await;
    h.placed(1, 0).await;
    let r = h.beacon(1, pb::MpBeaconAction::CallIn, None).await;
    assert_eq!(r.status, Status::Ok as i32);
    let quit = pb::MpTeamQuitReq::default();
    assert_eq!(
        h.status::<_, pb::MpTeamQuitRsp>(3, &quit).await,
        Status::Ok as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(3, &join(b, CHAR)).await,
        S::MpTeamCannotJoin as i32
    );
}

/// The Game Hall opens with its unlock (PlayerUnlock TeamGamePlayer, the item the client checks
/// before joining a party), whatever the story: without it creating or joining a party is
/// MP_MODE_LOCKED (an empty create is still BAD_REQ, a missing party MP_TEAM_NOT_EXIST); the
/// unlock alone opens both; received while online, it opens them at once.
#[tokio::test]
async fn the_game_hall_opens_with_its_unlock() {
    // Main Story Chapter 1 - Story 6: finished or not, it opens nothing here.
    const STORY: u32 = 1_000_106;
    let mut h = hall_with(&["opened", "new", "story", "unlock"], false, |db, rows| {
        take_unlock(db, rows[1].player_id);
        take_unlock(db, rows[2].player_id);
        finish_story(db, rows[2].player_id, STORY);
        let last = story_last_quest(STORY);
        let _ = db.delete_record(rows[3].player_id, System::Quests, 0, last.into());
    })
    .await;
    use Status as S;
    let locked = S::MpModeLocked as i32;
    let create = || create_req("x", BALLOONS, CHAR);
    let join = |team_id| pb::MpTeamJoinReq {
        team_id,
        character_id: CHAR,
    };
    let empty = pb::MpTeamCreateReq::default();
    assert_eq!(
        h.status::<_, pb::MpTeamCreateRsp>(1, &empty).await,
        S::BadReq as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(1, &join(h.ids[0])).await,
        S::MpTeamNotExist as i32,
        "no party yet"
    );
    h.create(0, BALLOONS).await;
    for (i, who) in [(1, "neither"), (2, "the story without the unlock")] {
        assert_eq!(
            h.status::<_, pb::MpTeamCreateRsp>(i, &create()).await,
            locked,
            "{who}: create"
        );
        assert_eq!(
            h.status::<_, pb::MpTeamJoinRsp>(i, &join(h.ids[0])).await,
            locked,
            "{who}: join"
        );
    }

    // The unlock without the story: a party of its own, and another's after dismissing it.
    assert_eq!(
        h.status::<_, pb::MpTeamCreateRsp>(3, &create()).await,
        S::Ok as i32,
        "the unlock alone: create"
    );
    let dismiss = pb::MpTeamDismissReq::default();
    assert_eq!(
        h.status::<_, pb::MpTeamDismissRsp>(3, &dismiss).await,
        S::Ok as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(3, &join(h.ids[0])).await,
        S::Ok as i32,
        "the unlock alone: join"
    );

    // The unlock received while online (by mail): open at once.
    let mail = OutboxMail {
        player_id: Some(h.ids[1]),
        sender: "Bugfield".into(),
        title: "Game Hall".into(),
        content: String::new(),
        items: format!("{}:1", hall_unlock()),
        keep_days: 30,
        template: None,
    };
    h.srv
        .store
        .call(move |db| db.queue_mail(&mail))
        .await
        .unwrap();
    let got = next_named(&mut h.cs[1], "ReceiveMailNotice")
        .await
        .msg::<pb::ReceiveMailNotice>()
        .mail
        .unwrap();
    h.cs[1]
        .send(&pb::OperateMailsReq {
            operate_type: pb::MailOperateType::Claim as i32,
            mail_id: got.mail_id,
        })
        .await;
    let claimed = next_named(&mut h.cs[1], "OperateMailsRsp")
        .await
        .msg::<pb::OperateMailsRsp>();
    assert_eq!(claimed.status, S::Ok as i32);
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(1, &join(h.ids[0])).await,
        S::Ok as i32,
        "joins once the unlock is held"
    );
}

/// A player the party's leader blocked cannot join it (MP_LEADER_BLOCKED); one who blocked the
/// leader can, as can anyone else.
#[tokio::test]
async fn a_player_the_leader_blocked_cannot_join() {
    let mut h = hall_with(&["leader", "blocked", "blocker"], false, |db, rows| {
        block(db, rows[0].player_id, rows[1].player_id);
        block(db, rows[2].player_id, rows[0].player_id);
    })
    .await;
    h.create(0, BALLOONS).await;
    let join = pb::MpTeamJoinReq {
        team_id: h.ids[0],
        character_id: CHAR,
    };
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(1, &join).await,
        Status::MpLeaderBlocked as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(2, &join).await,
        Status::Ok as i32
    );
}

/// `player` blocked `other` (in `hall_with`'s prepare).
fn block(db: &bugfield::store::Db, player: u32, other: u32) {
    use prost::Message;
    let entry = pb::FriendBriefInfo::default().encode_to_vec();
    let black = pb::FriendListType::Black as i64;
    db.put_record(player, System::Friends, black, other.into(), &entry)
        .unwrap();
}

/// A party of its most (16) takes no one more, by joining or by invite.
#[tokio::test]
async fn a_full_party_takes_no_one_more() {
    let names: Vec<String> = (0..17).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let mut h = hall(&names, false).await;
    h.create(0, BALLOONS).await;
    for i in 1..16 {
        h.join(i, 0).await;
    }
    let info: pb::MpTeamInfoRsp = reply(&h.act(16, &pb::MpTeamInfoReq { team_id: h.ids[0] }).await);
    assert_eq!(info.team_detail.unwrap().base.unwrap().current_members, 16);
    let join = pb::MpTeamJoinReq {
        team_id: h.ids[0],
        character_id: CHAR,
    };
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(16, &join).await,
        Status::MpTeamFull as i32
    );
    // The last player in the leader's plaza, so only fullness refuses the invite.
    h.visit(16, 0).await;
    h.quiet().await;
    let invite = pb::MpTeamInviteReq {
        target_id: h.ids[16],
    };
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite).await,
        Status::MpTeamFull as i32
    );
}

/// A member quits: answered with the party, the rest shown the members left; the leader cannot
/// quit; a quitter may join another party.
#[tokio::test]
async fn members_quit_but_the_leader_cannot() {
    let mut h = hall(&["leader", "member", "third", "other"], false).await;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.create(3, BALLOONS).await;
    let got = h.act(1, &pb::MpTeamQuitReq::default()).await;
    let r: pb::MpTeamQuitRsp = reply(&got);
    assert_eq!((r.status, r.team_id), (Status::Ok as i32, h.ids[0]));
    assert!(
        notices::<pb::MpTeamMemberNotice>(&got).is_empty(),
        "not to the quitter"
    );
    let heard = h.heard().await;
    for i in [0, 2] {
        let m: Vec<pb::MpTeamMemberNotice> = notices(&heard[i]);
        assert_eq!(m.len(), 1);
        assert_eq!(member_ids(&m[0].members), sorted(vec![h.ids[0], h.ids[2]]));
    }
    assert!(heard[3].is_empty(), "another party");
    let quit = pb::MpTeamQuitReq::default();
    assert_eq!(
        h.status::<_, pb::MpTeamQuitRsp>(0, &quit).await,
        Status::MpLeaderCannotQuit as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamQuitRsp>(1, &quit).await,
        Status::MpNotInTeam as i32
    );
    h.join(1, 3).await;
}

/// The leader kicks a member: answered with them, they are told, the rest shown the members
/// left; they cannot join again while the party lasts (TeamKickRejoinCD), but can a new one.
/// Only the leader kicks, and only another member.
#[tokio::test]
async fn the_leader_kicks_and_the_kicked_stay_out() {
    let mut h = hall(&["leader", "kicked", "third", "outsider"], false).await;
    use Status as S;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    let kick = |target_id: u32| pb::MpTeamKickMemberReq { target_id };
    assert_eq!(
        h.status::<_, pb::MpTeamKickMemberRsp>(2, &kick(h.ids[1]))
            .await,
        S::MpTeamNotLeader as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamKickMemberRsp>(0, &kick(h.ids[0]))
            .await,
        S::PlayerNotInMpTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamKickMemberRsp>(0, &kick(h.ids[3]))
            .await,
        S::PlayerNotInMpTeam as i32
    );
    let got = h.act(0, &kick(h.ids[1])).await;
    let r: pb::MpTeamKickMemberRsp = reply(&got);
    assert_eq!((r.status, r.target_id), (Status::Ok as i32, h.ids[1]));
    let m: Vec<pb::MpTeamMemberNotice> = notices(&got);
    assert_eq!(member_ids(&m[0].members), sorted(vec![h.ids[0], h.ids[2]]));
    let heard = h.heard().await;
    let told: Vec<pb::MpTeamPlayerKickedNotice> = notices(&heard[1]);
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].team_id, h.ids[0]);
    assert!(notices::<pb::MpTeamMemberNotice>(&heard[1]).is_empty());
    assert_eq!(notices::<pb::MpTeamMemberNotice>(&heard[2]).len(), 1);
    let join = pb::MpTeamJoinReq {
        team_id: h.ids[0],
        character_id: CHAR,
    };
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(1, &join).await,
        S::MpInTeamKickCd as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamQuitRsp>(1, &pb::MpTeamQuitReq::default())
            .await,
        S::MpNotInTeam as i32
    );
    let dismissed: pb::MpTeamDismissRsp = reply(&h.act(0, &pb::MpTeamDismissReq::default()).await);
    assert_eq!(dismissed.status, Status::Ok as i32);
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
}

/// Invites reach a player in the inviter's channel who is in no party; refused otherwise.
#[tokio::test]
async fn invites_reach_players_in_the_channel() {
    let mut h = hall(&["leader", "invitee", "partied", "elsewhere"], true).await;
    use Status as S;
    h.create(0, PARKOUR).await;
    h.create(2, BALLOONS).await;
    h.go_home(3).await;
    let invite = |target_id: u32| pb::MpTeamInviteReq { target_id };
    let got = h.act(0, &invite(h.ids[1])).await;
    assert_eq!(reply::<pb::MpTeamInviteRsp>(&got).status, Status::Ok as i32);
    let heard = h.heard().await;
    let n: Vec<pb::MpTeamInviteNotice> = notices(&heard[1]);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].inviter, h.ids[0]);
    let base = n[0].team_base.clone().unwrap();
    assert_eq!(
        (base.team_id, base.team_name.as_str(), base.current_members),
        (h.ids[0], "leader's", 1)
    );
    assert_eq!(base.mode_info.unwrap().mode_id, PARKOUR.0);
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite(h.ids[2]))
            .await,
        S::MpInviteeInTeam as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite(h.ids[3]))
            .await,
        S::MpInviteeNotSameChannel as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite(4_000_000))
            .await,
        S::MpInviteeNotSameChannel as i32,
        "no one"
    );
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite(h.ids[0]))
            .await,
        S::BadReq as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamInviteRsp>(0, &invite(0)).await,
        S::BadReq as i32
    );
    assert!(
        h.heard()
            .await
            .iter()
            .all(|f| notices::<pb::MpTeamInviteNotice>(f).is_empty())
    );
}

// --- the leader's changes -------------------------------------------------------------------

/// Renaming: answered with the new name, the members told, the beacon shown renamed to the party
/// and the channel; the same name, a bad name or a member's rename refused.
#[tokio::test]
async fn the_leader_renames_the_party() {
    let mut h = hall(&["leader", "member", "bystander"], true).await;
    use Status as S;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    h.placed(0, 100).await;
    let rename = |name: &str| pb::MpTeamRenameReq {
        new_name: name.into(),
    };
    let got = h.act(0, &rename(" Balloon party ")).await;
    let r: pb::MpTeamRenameRsp = reply(&got);
    assert_eq!(
        (r.status, r.new_name.as_str(), r.team_id),
        (Status::Ok as i32, "Balloon party", h.ids[0])
    );
    assert!(
        notices::<pb::MpTeamRenameNotice>(&got).is_empty(),
        "the leader has the reply"
    );
    assert_eq!(team_beacon(&got)[0].as_ref().unwrap().name, "Balloon party");
    let heard = h.heard().await;
    let n: Vec<pb::MpTeamRenameNotice> = notices(&heard[1]);
    assert_eq!(
        (n[0].team_id, n[0].team_name.as_str()),
        (h.ids[0], "Balloon party")
    );
    assert_eq!(
        scene_beacons(&heard[2])[0].beacons[&h.ids[0]].name,
        "Balloon party"
    );
    let info: pb::MpTeamInfoRsp = reply(&h.act(2, &pb::MpTeamInfoReq { team_id: h.ids[0] }).await);
    assert_eq!(
        info.team_detail.unwrap().base.unwrap().team_name,
        "Balloon party"
    );
    assert_eq!(
        h.status::<_, pb::MpTeamRenameRsp>(0, &rename("Balloon party"))
            .await,
        S::MpTeamNameUnchanged as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamRenameRsp>(0, &rename("  ")).await,
        S::MpTeamNameEmpty as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamRenameRsp>(0, &rename("123")).await,
        S::MpTeamNamePureDigit as i32
    );
    let long = "x".repeat(21);
    assert_eq!(
        h.status::<_, pb::MpTeamRenameRsp>(0, &rename(&long)).await,
        S::MpTeamNameTooLong as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamRenameRsp>(1, &rename("mine")).await,
        S::MpTeamNotLeader as i32
    );
}

/// Changing the mode (balloons to parkour): answered with the new mode, the members
/// told, the beacon shown in it; unchanged, unknown, a member's change or one during a call-in
/// refused (the mode kept, no one told); once the call-in is cancelled the mode changes again.
#[tokio::test]
async fn the_leader_changes_the_mode() {
    let mut h = hall(&["leader", "member", "third"], true).await;
    use Status as S;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    let change = |(mode_id, sub_mode_id): (u32, u32)| pb::MpTeamGameModeChangeReq {
        mode_id,
        sub_mode_id,
    };
    let got = h.act(0, &change(PARKOUR)).await;
    let r: pb::MpTeamGameModeChangeRsp = reply(&got);
    assert_eq!((r.status, r.team_id), (Status::Ok as i32, h.ids[0]));
    let m = r.game_mode.unwrap();
    assert_eq!(
        (m.mode_id, m.sub_mode_id, m.game_mode),
        (PARKOUR.0, PARKOUR.1, 2)
    );
    let b = team_beacon(&got)[0].clone().unwrap();
    assert_eq!(b.mode_info.unwrap().mode_id, PARKOUR.0);
    let heard = h.heard().await;
    let n: Vec<pb::MpTeamGameModeChangeNotice> = notices(&heard[1]);
    assert_eq!(n[0].game_mode.unwrap().sub_mode_id, PARKOUR.1);
    assert_eq!(
        h.status::<_, pb::MpTeamGameModeChangeRsp>(0, &change(PARKOUR))
            .await,
        S::MpPlayInfoUnchanged as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamGameModeChangeRsp>(0, &change(SPEAR))
            .await,
        S::MpCannotChangeMode as i32
    );
    assert_eq!(
        h.status::<_, pb::MpTeamGameModeChangeRsp>(1, &change(BALLOONS))
            .await,
        S::MpTeamNotLeader as i32
    );
    assert_eq!(
        h.beacon(0, pb::MpBeaconAction::CallIn, None).await.status,
        Status::Ok as i32
    );
    h.quiet().await;
    let got = h.act(0, &change(BALLOONS)).await;
    assert_eq!(
        reply::<pb::MpTeamGameModeChangeRsp>(&got).status,
        S::MpCannotChangeMode as i32,
        "during a call-in"
    );
    assert_eq!(names(&got), ["MPTeamGameModeChangeRsp"]);
    let told: Vec<_> = h.heard().await.iter().map(|f| names(f)).collect();
    assert!(told.iter().all(|f| f.is_empty()), "no one told: {told:?}");

    // Cancelled, the mode changes again (it was still parkour).
    h.beacon(0, pb::MpBeaconAction::Place, Some(100)).await;
    h.quiet().await;
    let got = h.act(0, &change(BALLOONS)).await;
    let r: pb::MpTeamGameModeChangeRsp = reply(&got);
    assert_eq!(r.status, Status::Ok as i32, "after the cancel");
    let m = r.game_mode.unwrap();
    assert_eq!((m.mode_id, m.sub_mode_id), BALLOONS);
    let heard = h.heard().await;
    let n: Vec<pb::MpTeamGameModeChangeNotice> = notices(&heard[1]);
    let m = n[0].game_mode.unwrap();
    assert_eq!((m.mode_id, m.sub_mode_id), BALLOONS);
}

/// A member changes character: answered with it, the others shown the members; the same one or
/// one not owned refused.
#[tokio::test]
async fn members_swap_characters() {
    let mut h = hall(&["leader", "member"], false).await;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    let swap = |character_id: u32| pb::MpSwapCharacterReq { character_id };
    let got = h.act(1, &swap(SECOND)).await;
    let r: pb::MpSwapCharacterRsp = reply(&got);
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(r.new_info.unwrap().character.unwrap().character_id, SECOND);
    let heard = h.heard().await;
    let m: Vec<pb::MpTeamMemberNotice> = notices(&heard[0]);
    let them = &m[0].members.as_ref().unwrap().members[&h.ids[1]];
    assert_eq!(
        them.player_info
            .as_ref()
            .unwrap()
            .character
            .as_ref()
            .unwrap()
            .character_id,
        SECOND
    );
    assert_eq!(
        h.status::<_, pb::MpSwapCharacterRsp>(1, &swap(SECOND))
            .await,
        Status::MpCharacterUnchanged as i32
    );
    assert_eq!(
        h.status::<_, pb::MpSwapCharacterRsp>(1, &swap(NOT_OWNED))
            .await,
        Status::MpCharacterInvalid as i32
    );
    assert_eq!(
        h.status::<_, pb::MpSwapCharacterRsp>(0, &swap(SECOND))
            .await,
        Status::Ok as i32,
        "the leader too"
    );
}

/// Dismissing: every member MPTeamDismissNotice, the leader's before the reply; the
/// beacon gone from the channel ({leader: {}}); the party gone and its members free.
#[tokio::test]
async fn the_leader_dismisses_the_party() {
    let mut h = hall(&["leader", "member", "bystander"], true).await;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    h.placed(0, 100).await;
    let dismiss = pb::MpTeamDismissReq::default();
    assert_eq!(
        h.status::<_, pb::MpTeamDismissRsp>(1, &dismiss).await,
        Status::MpTeamNotLeader as i32
    );
    let got = h.act(0, &dismiss).await;
    assert_eq!(
        names(&got),
        [
            "MPTeamDismissNotice",
            "SceneMPBeaconNotice",
            "MPTeamDismissRsp"
        ]
    );
    let n: Vec<pb::MpTeamDismissNotice> = notices(&got);
    assert_eq!(n[0].team_id, h.ids[0]);
    let heard = h.heard().await;
    assert_eq!(notices::<pb::MpTeamDismissNotice>(&heard[1]).len(), 1);
    for i in [1, 2] {
        let gone = scene_beacons(&heard[i]);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].beacons[&h.ids[0]], pb::MpBeacon::default());
    }
    let info = pb::MpTeamInfoReq { team_id: h.ids[0] };
    assert_eq!(
        h.status::<_, pb::MpTeamInfoRsp>(2, &info).await,
        Status::MpTeamNotExist as i32
    );
    h.create(1, PARKOUR).await;
    h.create(0, PARKOUR).await;
}

// --- the beacon -----------------------------------------------------------------------------

/// MOVE puts it where the leader stands, MOVING; PLACE where asked, PLACED; it may be moved
/// again; RETRIVE takes it away. The party is shown it all, the channel too but without where
/// (no channel_label or scene_id).
#[tokio::test]
async fn the_beacon_is_moved_placed_and_retrieved() {
    let mut h = hall(&["leader", "bystander"], true).await;
    h.create(0, PARKOUR).await;
    stand(&mut h.cs[0], 250).await;
    h.quiet().await;
    let got = h.act(0, &beacon_req(pb::MpBeaconAction::Move, None)).await;
    assert_eq!(
        names(&got),
        [
            "MPBeaconActionRsp",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice"
        ]
    );
    let r: pb::MpBeaconActionRsp = reply(&got);
    assert_eq!((r.status, r.team_id), (Status::Ok as i32, h.ids[0]));
    let b = r.beacon.unwrap();
    assert_eq!((b.owner_id, b.name.as_str()), (h.ids[0], "leader's"));
    assert_eq!(b.status, pb::MpBeaconStatus::Moving as i32);
    assert_eq!(b.position, Some(pos(250)), "where the leader stands");
    assert_eq!((b.scene_id, b.channel_label), (PLAZA, h.labels[0]));
    assert_eq!(answers(&b), [(h.ids[0], false)]);
    assert!(!b.can_start);
    assert_eq!(team_beacon(&got), [Some(b.clone())]);
    let seen = &scene_beacons(&h.heard().await[1])[0].beacons[&h.ids[0]];
    assert_eq!(seen.position, b.position);
    assert_eq!(
        (seen.scene_id, seen.channel_label),
        (0, 0),
        "not where it is"
    );
    assert_eq!(seen.mode_info, b.mode_info);

    let r = h.beacon(0, pb::MpBeaconAction::Place, Some(400)).await;
    let b = r.beacon.unwrap();
    assert_eq!(b.status, pb::MpBeaconStatus::Placed as i32);
    assert_eq!(b.position, Some(pos(400)));
    assert_eq!(b.rotation.unwrap().y, 26_280);
    let seen = scene_beacons(&h.heard().await[1]);
    assert_eq!(
        seen[0].beacons[&h.ids[0]].status,
        pb::MpBeaconStatus::Placed as i32
    );

    let r = h.beacon(0, pb::MpBeaconAction::Move, None).await;
    assert_eq!(
        r.beacon.unwrap().status,
        pb::MpBeaconStatus::Moving as i32,
        "moved again"
    );
    h.beacon(0, pb::MpBeaconAction::Place, Some(300)).await;
    h.quiet().await;

    let got = h
        .act(0, &beacon_req(pb::MpBeaconAction::Retrive, None))
        .await;
    assert_eq!(
        names(&got),
        [
            "MPBeaconActionRsp",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice"
        ]
    );
    let r: pb::MpBeaconActionRsp = reply(&got);
    assert_eq!(
        (r.status, r.beacon, r.team_id),
        (Status::Ok as i32, None, h.ids[0])
    );
    assert_eq!(team_beacon(&got), [None]);
    let gone = scene_beacons(&h.heard().await[1]);
    assert_eq!(gone[0].beacons[&h.ids[0]], pb::MpBeacon::default());
}

/// Every refused beacon action: not the leader, no action, moving twice, placing without a
/// beacon or a position or twice, retrieving none, calling in an unplaced beacon or with fewer
/// than the mode's least players (3), and once calling in: moving, retrieving, calling in again
/// (placing then cancels the call-in: `cancelling_a_call_in`).
#[tokio::test]
async fn beacon_actions_are_refused_out_of_turn() {
    let mut h = hall(&["leader", "member", "third"], true).await;
    use Status as S;
    use pb::MpBeaconAction as A;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    let member: pb::MpBeaconActionRsp = reply(&h.act(1, &beacon_req(A::Move, None)).await);
    assert_eq!(member.status, S::MpTeamNotLeader as i32);
    tried(&mut h, A::None, None, S::BadReq).await;
    tried(&mut h, A::Place, Some(0), S::MpBeaconCannotPlace).await;
    tried(&mut h, A::Retrive, None, S::MpBeaconNotExist).await;
    tried(&mut h, A::CallIn, None, S::MpBeaconNotPlaced).await;
    tried(&mut h, A::Move, None, S::Ok).await;
    tried(&mut h, A::Move, None, S::MpBeaconCannotMove).await;
    tried(&mut h, A::CallIn, None, S::MpBeaconNotPlaced).await;
    tried(&mut h, A::Place, None, S::BadReq).await;
    tried(&mut h, A::Place, Some(0), S::Ok).await;
    tried(&mut h, A::Place, Some(0), S::MpBeaconCannotPlace).await;
    tried(&mut h, A::CallIn, None, S::MpMembersNotEnough).await;
    h.join(2, 0).await;
    tried(&mut h, A::CallIn, None, S::Ok).await;
    tried(&mut h, A::CallIn, None, S::MpBeaconCannotCallIn).await;
    tried(&mut h, A::Move, None, S::MpBeaconCannotMove).await;
    tried(&mut h, A::Retrive, None, S::MpBeaconCannotRetrieve).await;
}

/// The leader tries a beacon action: its reply's status is `want`.
async fn tried(h: &mut Hall, action: pb::MpBeaconAction, at: Option<i32>, want: Status) {
    let r: pb::MpBeaconActionRsp = reply(&h.act(0, &beacon_req(action, at)).await);
    assert_eq!(r.status, want as i32, "{action:?}");
}

/// Logging in to a channel with beacons finds them all in the login's scene data, by leader.
#[tokio::test]
async fn logging_in_to_a_channel_finds_its_beacons() {
    let mut h = hall(&["owner", "first", "second"], false).await;
    for (i, x) in [(1, 0), (2, 300)] {
        h.visit(i, 0).await;
        stand(&mut h.cs[i], x).await;
    }
    h.quiet().await;
    h.create(1, PARKOUR).await;
    h.placed(1, 100).await;
    h.create(2, BALLOONS).await;
    h.placed(2, 300).await;
    h.offline(0).await;
    h.quiet().await;
    let got = h.relogin(0).await;
    let owners: Vec<u32> = data_beacons(&got).iter().map(|b| b.owner_id).collect();
    assert_eq!(owners, sorted(vec![h.ids[1], h.ids[2]]));
    assert!(scene_beacons(&got).is_empty(), "no notice of its own");
}

/// Players entering a channel find its beacons in the scene data (SceneData.m_p_beacons, the
/// channel's view: no channel_label or scene_id, every member), not in a notice of their own;
/// not those of another channel. The leader leaving the beacon's channel takes it back.
#[tokio::test]
async fn players_entering_a_channel_are_shown_its_beacons() {
    let mut h = hall(&["leader", "late", "member"], false).await;
    stand(&mut h.cs[0], 0).await;
    h.create(0, PARKOUR).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    let got = h.visit(1, 0).await;
    let here = data_beacons(&got);
    assert_eq!(here.len(), 1);
    let b = &here[0];
    assert_eq!(b.owner_id, h.ids[0]);
    assert_eq!(
        (b.status, b.position),
        (pb::MpBeaconStatus::Placed as i32, Some(pos(100)))
    );
    assert_eq!((b.scene_id, b.channel_label), (0, 0));
    assert_eq!(
        answers(b),
        sorted_pairs(&[(h.ids[0], false), (h.ids[2], false)])
    );
    assert!(scene_beacons(&got).is_empty(), "no notice of its own");
    // Their plaza has none.
    assert!(data_beacons(&h.visit(1, 1).await).is_empty());
    h.quiet().await;
    // The leader leaves: the beacon is taken back, from the party and the channel.
    let got = h.visit(0, 1).await;
    assert_eq!(team_beacon(&got), [None]);
    let heard = h.heard().await;
    assert_eq!(team_beacon(&heard[2]), [None], "the member");
    let shown = scene_beacons(&got);
    assert!(
        shown
            .iter()
            .any(|n| n.beacons.get(&h.ids[0]) == Some(&pb::MpBeacon::default())),
        "the old channel told"
    );
    let r = h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    assert_eq!(r.status, Status::MpBeaconNotPlaced as i32);
}

/// Parties are made in a plaza only; joining works from anywhere.
#[tokio::test]
async fn parties_are_made_in_a_plaza() {
    let mut h = hall(&["leader", "outside"], false).await;
    for i in [0, 1] {
        enter_field(&mut h.cs[i]).await;
    }
    h.quiet().await;
    let req = create_req("x", BALLOONS, CHAR);
    assert_eq!(
        h.status::<_, pb::MpTeamCreateRsp>(0, &req).await,
        Status::NotInMainCity as i32
    );
    h.go_home(0).await;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
}

// --- the call-in ----------------------------------------------------------------------------

/// A call-in with three, the leader confirming last: CALL_IN shows everyone unready; a member's
/// answer is shown to the party only; the last one's to the channel too, then
/// MPBeaconCanStartNotice; the leader's confirm (GenericSceneAReq 3, answered with what it
/// carried) shows the leader ready and can_start to the party and the channel. The client's
/// own order (the confirm with the call-in): `the_leaders_confirm_can_come_first`.
#[tokio::test]
async fn a_call_in_shows_answers_then_can_start() {
    let mut h = hall(&["leader", "first", "last", "bystander"], true).await;
    h.create(0, PARKOUR).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);

    let got = h
        .act(0, &beacon_req(pb::MpBeaconAction::CallIn, None))
        .await;
    let r: pb::MpBeaconActionRsp = reply(&got);
    let beacon = r.beacon.unwrap();
    assert_eq!(beacon.status, pb::MpBeaconStatus::CallingIn as i32);
    assert_eq!(
        answers(&beacon),
        sorted_pairs(&[(a, false), (b, false), (c, false)])
    );
    let heard = h.heard().await;
    assert_eq!(team_beacon(&heard[1]).len(), 1);
    assert_eq!(
        scene_beacons(&heard[3]).len(),
        1,
        "the channel sees the call-in"
    );

    let got = h.ready(1, 0).await;
    assert_eq!(
        names(&got),
        ["MPBeaconPlayerReadyRsp", "MPTeamBeaconNotice"]
    );
    let heard = h.heard().await;
    let shown = team_beacon(&heard[0])[0].clone().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(a, false), (b, true), (c, false)])
    );
    assert!(!shown.can_start);
    assert!(
        scene_beacons(&heard[3]).is_empty(),
        "one answer: the party only"
    );

    let again = h.ready(1, 0).await;
    assert_eq!(names(&again), ["MPBeaconPlayerReadyRsp"], "nothing new");

    let got = h.ready(2, 0).await;
    assert_eq!(
        names(&got),
        [
            "MPBeaconPlayerReadyRsp",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice",
            "MPBeaconCanStartNotice"
        ]
    );
    let heard = h.heard().await;
    assert_eq!(
        names(&heard[0]),
        [
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice",
            "MPBeaconCanStartNotice"
        ]
    );
    let shown = team_beacon(&heard[0])[0].clone().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(a, false), (b, true), (c, true)])
    );
    assert!(!shown.can_start, "until the leader confirms");
    let can: Vec<pb::MpBeaconCanStartNotice> = notices(&heard[0]);
    assert_eq!((can[0].team_id, can[0].can_start), (a, true));
    let seen = &scene_beacons(&heard[3])[0].beacons[&a];
    assert_eq!(answers(seen), answers(&shown));
    assert!(
        notices::<pb::MpBeaconCanStartNotice>(&heard[3]).is_empty(),
        "the party's"
    );

    let got = h.confirm(0, true).await;
    assert_eq!(
        names(&got),
        [
            "GenericSceneARsp",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice"
        ]
    );
    let r: pb::GenericSceneARsp = reply(&got);
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(r.generic_msg_id, 3);
    assert_eq!(
        (r.params[0].int_value, r.params[1].bool_value),
        (i64::from(a), true),
        "as sent"
    );
    let shown = team_beacon(&got)[0].clone().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(a, true), (b, true), (c, true)])
    );
    assert!(shown.can_start);
    let heard = h.heard().await;
    assert!(team_beacon(&heard[1])[0].as_ref().unwrap().can_start);
    assert!(scene_beacons(&heard[3])[0].beacons[&a].can_start);
    assert!(
        notices::<pb::MpBeaconCanStartNotice>(&heard[1]).is_empty(),
        "told once"
    );

    let got = h.confirm(0, false).await;
    assert_eq!(
        reply::<pb::GenericSceneARsp>(&got).status,
        Status::Ok as i32
    );
    assert!(
        !team_beacon(&got)[0].as_ref().unwrap().can_start,
        "taken back"
    );
    h.quiet().await;

    // A member taking theirs back: no longer can start, told so; answering again, can again.
    let got = h.answer(2, 0, false).await;
    assert_eq!(
        names(&got),
        [
            "MPBeaconPlayerReadyRsp",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice",
            "MPBeaconCanStartNotice"
        ]
    );
    let can: Vec<pb::MpBeaconCanStartNotice> = notices(&got);
    assert!(!can[0].can_start);
    let shown = team_beacon(&got)[0].clone().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(a, false), (b, true), (c, false)])
    );
    let got = h.answer(2, 0, false).await;
    assert_eq!(names(&got), ["MPBeaconPlayerReadyRsp"], "nothing new");
    let got = h.ready(2, 0).await;
    let can: Vec<pb::MpBeaconCanStartNotice> = notices(&got);
    assert!(can[0].can_start, "all ready again");
}

/// Refused answers: no party, not a member, no call-in; through the generic request: an
/// outsider, bad params, an id not built. Outside a call-in (no beacon, or one only placed) a
/// member or the leader taking an answer back is OK and changes nothing; giving one is
/// MP_NOT_STARTING. Where a member stands is not checked (that is the start's): an answer from
/// 7.01 m or from another scene is kept.
#[tokio::test]
async fn answers_are_refused_outside_their_party_or_call_in() {
    let mut h = hall(&["leader", "edge", "far", "outsider"], true).await;
    use Status as S;
    h.create(0, PARKOUR).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    let ready = |team_id| pb::MpBeaconPlayerReadyReq {
        team_id,
        is_ready: true,
    };
    let unready = |team_id| pb::MpBeaconPlayerReadyReq {
        team_id,
        is_ready: false,
    };
    let a = h.ids[0];
    h.quiet().await;
    for placed in [false, true] {
        if placed {
            h.placed(0, 100).await;
            h.quiet().await;
        }
        assert_eq!(
            h.status::<_, pb::MpBeaconPlayerReadyRsp>(1, &ready(a))
                .await,
            S::MpNotStarting as i32,
            "placed {placed}"
        );
        assert_eq!(
            h.status::<_, pb::MpBeaconPlayerReadyRsp>(1, &unready(a))
                .await,
            S::Ok as i32,
            "placed {placed}"
        );
        assert_eq!(
            h.status::<_, pb::GenericSceneARsp>(0, &confirm_req(a, false))
                .await,
            S::Ok as i32,
            "placed {placed}"
        );
        assert_eq!(
            h.status::<_, pb::GenericSceneARsp>(0, &confirm_req(a, true))
                .await,
            S::MpNotStarting as i32,
            "placed {placed}"
        );
        let heard = h.heard().await;
        assert!(heard.iter().all(|f| f.is_empty()), "placed {placed}");
    }
    assert_eq!(
        h.status::<_, pb::MpBeaconPlayerReadyRsp>(3, &unready(a))
            .await,
        S::PlayerNotInMpTeam as i32,
        "taking back is still a member's"
    );
    assert_eq!(
        h.status::<_, pb::MpBeaconPlayerReadyRsp>(1, &unready(h.ids[3]))
            .await,
        S::MpTeamNotExist as i32
    );
    assert_eq!(
        h.beacon(0, pb::MpBeaconAction::CallIn, None).await.status,
        Status::Ok as i32
    );
    assert_eq!(
        h.status::<_, pb::MpBeaconPlayerReadyRsp>(1, &ready(h.ids[3]))
            .await,
        S::MpTeamNotExist as i32
    );
    assert_eq!(
        h.status::<_, pb::MpBeaconPlayerReadyRsp>(3, &ready(a))
            .await,
        S::PlayerNotInMpTeam as i32
    );
    stand(&mut h.cs[1], 100 + REACH + 1).await;
    h.quiet().await;
    let got = h.answer(1, 0, true).await;
    assert_eq!(
        reply::<pb::MpBeaconPlayerReadyRsp>(&got).status,
        S::Ok as i32,
        "7.01 m"
    );
    let shown = team_beacon(&got)[0].clone().unwrap();
    assert!(answers(&shown).contains(&(h.ids[1], true)), "kept");
    h.quiet().await;
    h.go_home(2).await;
    h.quiet().await;
    let got = h.answer(2, 0, true).await;
    assert_eq!(
        reply::<pb::MpBeaconPlayerReadyRsp>(&got).status,
        S::Ok as i32,
        "another scene"
    );
    h.quiet().await;
    let bad = pb::GenericSceneAReq {
        generic_msg_id: 3,
        ..Default::default()
    };
    assert_eq!(
        h.status::<_, pb::GenericSceneARsp>(0, &bad).await,
        S::BadReq as i32
    );
    let unknown = pb::GenericSceneAReq {
        generic_msg_id: 2,
        ..Default::default()
    };
    assert_eq!(
        h.status::<_, pb::GenericSceneARsp>(0, &unknown).await,
        S::ModuleClose as i32,
        "not built"
    );
    let via_generic = confirm_req(a, true);
    assert_eq!(
        h.status::<_, pb::GenericSceneARsp>(3, &via_generic).await,
        S::PlayerNotInMpTeam as i32
    );
}

/// While calling in, the members changing changes whether all are ready: the last unready member
/// quitting makes it so (MPBeaconCanStartNotice true), a member going below the least players
/// undoes it (false) and the leader's confirm no longer shows; no one joins meanwhile.
#[tokio::test]
async fn members_leaving_a_call_in_change_whether_it_can_start() {
    let mut h = hall(&["leader", "b", "c", "slow"], true).await;
    h.create(0, PARKOUR).await;
    for i in 1..4 {
        h.join(i, 0).await;
    }
    h.placed(0, 100).await;
    h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    h.quiet().await;
    h.ready(1, 0).await;
    h.ready(2, 0).await;
    h.quiet().await;
    let got = h.act(3, &pb::MpTeamQuitReq::default()).await;
    assert_eq!(reply::<pb::MpTeamQuitRsp>(&got).status, Status::Ok as i32);
    let heard = h.heard().await;
    assert_eq!(
        names(&heard[0]),
        [
            "MPTeamMemberNotice",
            "MPTeamBeaconNotice",
            "SceneMPBeaconNotice",
            "MPBeaconCanStartNotice"
        ]
    );
    let can: Vec<pb::MpBeaconCanStartNotice> = notices(&heard[0]);
    assert!(can[0].can_start, "the slow one left");
    let got = h.confirm(0, true).await;
    assert!(team_beacon(&got)[0].as_ref().unwrap().can_start);
    h.quiet().await;

    let got = h.act(2, &pb::MpTeamQuitReq::default()).await;
    assert_eq!(reply::<pb::MpTeamQuitRsp>(&got).status, Status::Ok as i32);
    let heard = h.heard().await;
    let can: Vec<pb::MpBeaconCanStartNotice> = notices(&heard[0]);
    assert_eq!(can.len(), 1);
    assert!(!can[0].can_start, "two left, the mode needs three");
    let shown = team_beacon(&heard[0])[0].clone().unwrap();
    assert!(!shown.can_start);
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(h.ids[0], false), (h.ids[1], true)]),
        "the confirm no longer shows"
    );
    let join = pb::MpTeamJoinReq {
        team_id: h.ids[0],
        character_id: CHAR,
    };
    assert_eq!(
        h.status::<_, pb::MpTeamJoinRsp>(2, &join).await,
        Status::MpTeamCannotJoin as i32
    );
}

/// The leader's client sends its confirm with the call-in, before anyone answered: answered OK
/// with what it carried, showing nothing yet. The last member's answer then shows the party and
/// the channel everyone else ready, MPBeaconCanStartNotice, and the beacon again with the leader
/// ready and can_start. The confirm holds for the whole call-in: a member taking their answer
/// back and giving it again needs no new one, and the game starts.
#[tokio::test]
async fn the_leaders_confirm_can_come_first() {
    let mut h = hall(&["leader", "first", "last", "bystander"], true).await;
    h.create(0, PARKOUR).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);
    h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    h.quiet().await;

    let got = h.confirm(0, true).await;
    assert_eq!(names(&got), ["GenericSceneARsp"]);
    let r: pb::GenericSceneARsp = reply(&got);
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        (r.params[0].int_value, r.params[1].bool_value),
        (i64::from(a), true),
        "as sent"
    );
    let heard = h.heard().await;
    assert!(heard.iter().all(|f| f.is_empty()), "nothing shown yet");

    let got = h.ready(1, 0).await;
    assert_eq!(
        names(&got),
        ["MPBeaconPlayerReadyRsp", "MPTeamBeaconNotice"]
    );
    let shown = team_beacon(&got)[0].clone().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(a, false), (b, true), (c, false)]),
        "the confirm not shown yet"
    );
    h.quiet().await;

    let got = h.ready(2, 0).await;
    let told = [
        "MPTeamBeaconNotice",
        "SceneMPBeaconNotice",
        "MPBeaconCanStartNotice",
        "MPTeamBeaconNotice",
        "SceneMPBeaconNotice",
    ];
    assert_eq!(names(&got)[0], "MPBeaconPlayerReadyRsp");
    assert_eq!(names(&got)[1..], told);
    let shown = team_beacon(&got);
    let (before, after) = (shown[0].clone().unwrap(), shown[1].clone().unwrap());
    assert_eq!(
        answers(&before),
        sorted_pairs(&[(a, false), (b, true), (c, true)])
    );
    assert!(!before.can_start);
    assert_eq!(
        answers(&after),
        sorted_pairs(&[(a, true), (b, true), (c, true)])
    );
    assert!(after.can_start);
    let can: Vec<pb::MpBeaconCanStartNotice> = notices(&got);
    assert_eq!((can[0].team_id, can[0].can_start), (a, true));
    let heard = h.heard().await;
    assert_eq!(names(&heard[0]), told, "the leader");
    let seen = scene_beacons(&heard[3]);
    assert_eq!(seen.len(), 2);
    assert!(seen[1].beacons[&a].can_start, "the channel sees it");

    // A member taking theirs back, then answering again: the confirm still holds.
    let got = h.answer(2, 0, false).await;
    let can: Vec<pb::MpBeaconCanStartNotice> = notices(&got);
    assert!(!can[0].can_start);
    let last = team_beacon(&got).last().cloned().unwrap().unwrap();
    assert_eq!(
        answers(&last),
        sorted_pairs(&[(a, false), (b, true), (c, false)])
    );
    assert!(!last.can_start);
    let got = h.ready(2, 0).await;
    let last = team_beacon(&got).last().cloned().unwrap().unwrap();
    assert!(last.can_start, "no new confirm needed");
    h.quiet().await;
    let start = pb::MpGameStartReq::default();
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        Status::Ok as i32
    );
}

/// The leader walking out of the beacon's range and back in: the client takes the confirm back
/// on leaving (OK; the party and the channel shown the leader unready, can_start false) and
/// gives it again on entering, while the server still has the leader outside (the client's
/// position reports trail it): OK, the leader ready and can_start again, nothing refused.
#[tokio::test]
async fn the_leader_walks_out_and_back_in() {
    let mut h = hall(&["leader", "b", "c"], true).await;
    h.create(0, PARKOUR).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);
    h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    h.confirm(0, true).await;
    h.ready(1, 0).await;
    h.ready(2, 0).await;
    h.quiet().await;

    stand(&mut h.cs[0], 100 + REACH + 300).await;
    h.quiet().await;
    let got = h.confirm(0, false).await;
    assert_eq!(
        reply::<pb::GenericSceneARsp>(&got).status,
        Status::Ok as i32
    );
    let shown = team_beacon(&got).last().cloned().unwrap().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(a, false), (b, true), (c, true)])
    );
    assert!(!shown.can_start);
    let heard = h.heard().await;
    let seen = scene_beacons(&heard[1]);
    assert!(
        !seen.last().unwrap().beacons[&a].can_start,
        "the channel too"
    );

    // Back in: the confirm comes before the server has the new position.
    stand(&mut h.cs[0], 100 + REACH + 1).await;
    h.quiet().await;
    let got = h.confirm(0, true).await;
    assert_eq!(
        reply::<pb::GenericSceneARsp>(&got).status,
        Status::Ok as i32
    );
    let shown = team_beacon(&got).last().cloned().unwrap().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(a, true), (b, true), (c, true)])
    );
    assert!(shown.can_start);
    let heard = h.heard().await;
    let seen = scene_beacons(&heard[2]);
    assert!(seen.last().unwrap().beacons[&a].can_start);
}

/// Placing the beacon while it calls in cancels the call-in (the client's cancel): PLACED where
/// it stood, every answer and the leader's confirm cleared, the party and the channel shown.
/// The leader's client then takes its confirm back (GenericSceneAReq 3 [team, false], repeated):
/// OK as sent, nothing shown; a member taking theirs back the same. Answers given are then
/// refused MP_NOT_STARTING and starting MP_BEACON_CANNOT_START; a new call-in needs every
/// answer and the confirm again, and the game starts.
#[tokio::test]
async fn cancelling_a_call_in() {
    use pb::MpBeaconAction as A;
    use pb::MpBeaconStatus::Placed;
    let mut h = hall(&["leader", "b", "c", "bystander"], true).await;
    h.create(0, PARKOUR).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);
    h.beacon(0, A::CallIn, None).await;
    h.confirm(0, true).await;
    h.ready(1, 0).await;
    h.ready(2, 0).await;
    h.quiet().await;

    let r = h.beacon(0, A::Place, Some(900)).await;
    assert_eq!(r.status, Status::Ok as i32);
    let beacon = r.beacon.unwrap();
    assert_eq!(beacon.status, Placed as i32);
    assert_eq!(beacon.position.unwrap().x, 100, "where it stood");
    assert_eq!(
        answers(&beacon),
        sorted_pairs(&[(a, false), (b, false), (c, false)])
    );
    assert!(!beacon.can_start);
    let heard = h.heard().await;
    let party = team_beacon(&heard[1]).last().cloned().unwrap().unwrap();
    assert_eq!(party.status, Placed as i32);
    let seen = scene_beacons(&heard[3]);
    assert_eq!(seen.last().unwrap().beacons[&a].status, Placed as i32);

    // The leader's client then takes its confirm back, and repeats it until answered OK.
    for _ in 0..2 {
        let got = h.confirm(0, false).await;
        assert_eq!(names(&got), ["GenericSceneARsp"]);
        let r: pb::GenericSceneARsp = reply(&got);
        assert_eq!(r.status, Status::Ok as i32);
        assert_eq!(
            (r.params[0].int_value, r.params[1].bool_value),
            (i64::from(a), false),
            "as sent"
        );
        let heard = h.heard().await;
        assert!(heard.iter().all(|f| f.is_empty()), "nothing changes");
    }
    let got = h.answer(1, 0, false).await;
    assert_eq!(names(&got), ["MPBeaconPlayerReadyRsp"]);
    assert_eq!(
        reply::<pb::MpBeaconPlayerReadyRsp>(&got).status,
        Status::Ok as i32,
        "a member taking theirs back"
    );
    let heard = h.heard().await;
    assert!(heard.iter().all(|f| f.is_empty()));

    let got = h.ready(1, 0).await;
    assert_eq!(
        reply::<pb::MpBeaconPlayerReadyRsp>(&got).status,
        Status::MpNotStarting as i32
    );
    let start = pb::MpGameStartReq::default();
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        Status::MpBeaconCannotStart as i32
    );

    // Calling in again.
    assert_eq!(h.beacon(0, A::CallIn, None).await.status, Status::Ok as i32);
    h.quiet().await;
    h.ready(1, 0).await;
    h.ready(2, 0).await;
    h.quiet().await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        Status::MpTeamNotReady as i32,
        "the confirm cleared with the call-in"
    );
    let got = h.confirm(0, true).await;
    assert!(team_beacon(&got)[0].as_ref().unwrap().can_start);
    h.quiet().await;
    assert_eq!(
        h.status::<_, pb::MpGameStartRsp>(0, &start).await,
        Status::Ok as i32
    );
}

// --- going offline --------------------------------------------------------------------------

/// A member who goes offline leaves (the rest shown the members left); a leader who does ends
/// the party (members told, the beacon gone from the channel).
#[tokio::test]
async fn going_offline_leaves_the_party() {
    let mut h = hall(&["leader", "member", "leaving", "bystander"], true).await;
    h.create(0, BALLOONS).await;
    h.join(1, 0).await;
    h.join(2, 0).await;
    h.placed(0, 100).await;
    drop(std::mem::replace(
        &mut h.cs[2],
        Client::connect(h.srv.gate).await,
    ));
    let heard = h.heard().await;
    let m: Vec<pb::MpTeamMemberNotice> = notices(&heard[0]);
    assert_eq!(m.len(), 1);
    assert_eq!(member_ids(&m[0].members), sorted(vec![h.ids[0], h.ids[1]]));
    let shown = team_beacon(&heard[1])[0].clone().unwrap();
    assert_eq!(
        answers(&shown),
        sorted_pairs(&[(h.ids[0], false), (h.ids[1], false)])
    );

    drop(std::mem::replace(
        &mut h.cs[0],
        Client::connect(h.srv.gate).await,
    ));
    let heard = h.heard().await;
    let n: Vec<pb::MpTeamDismissNotice> = notices(&heard[1]);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].team_id, h.ids[0]);
    for i in [1, 3] {
        assert_eq!(
            scene_beacons(&heard[i])[0].beacons[&h.ids[0]],
            pb::MpBeacon::default()
        );
    }
    let info = pb::MpTeamInfoReq { team_id: h.ids[0] };
    assert_eq!(
        h.status::<_, pb::MpTeamInfoRsp>(1, &info).await,
        Status::MpTeamNotExist as i32
    );
    h.create(1, BALLOONS).await;
}
