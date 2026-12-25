//! The Game Hall (gamedata::game_hall): a party gathers at its leader's beacon in a plaza and
//! plays a minigame together there (balloons, platform parkour, a collapsing floor).
//!
//! Parties
//!   The Game Hall opens with its unlock held (PlayerUnlock TeamGamePlayer, item 100000043):
//!     creating or joining a party without it is MP_MODE_LOCKED (after an empty create's
//!     BAD_REQ, a missing party's MP_TEAM_NOT_EXIST).
//!   MPTeamCreateReq{team_name, mode_id, sub_mode_id, character_id} -> {team_detail}: in a plaza
//!     only (NOT_IN_MAIN_CITY elsewhere); the name trimmed; team_id = the leader's id; the leader
//!     its first member, playing that character; max_members = the sub mode's most.
//!   MPTeamInfoReq{team_id} -> {team_detail}.
//!   MPTeamJoinReq{team_id, character_id} -> {team_detail}, from anywhere, unless the party's
//!     leader blocked the player (MP_LEADER_BLOCKED); then every member, the joiner included,
//!     MPTeamMemberNotice (every member), then the beacon's notices. MPTeamQuitReq -> {team_id},
//!     then the members left likewise.
//!   MPTeamInviteReq{target_id} -> OK; the invitee, in the same channel, MPTeamInviteNotice
//!     {inviter, team_base}.
//!   MPTeamKickMemberReq{target_id} -> {target_id}; the kicked MPTeamPlayerKickedNotice; they
//!     cannot join that party again for TeamKickRejoinCD seconds, or until it ends.
//!   MPTeamRenameReq{new_name} -> {new_name, team_id}; members MPTeamRenameNotice.
//!   MPTeamGameModeChangeReq{mode_id, sub_mode_id} -> {team_id, game_mode}; members
//!     MPTeamGameModeChangeNotice.
//!   MPSwapCharacterReq{character_id} -> {new_info}; members MPTeamMemberNotice.
//!   MPTeamDismissReq -> MPTeamDismissNotice to every member (the leader's first), then OK.
//!   A member who goes offline leaves; a leader who does ends the party.
//!
//! The beacon
//!   MPBeaconActionReq{action, position, rotation} (the leader): MOVE -> MOVING where the leader
//!     stands; PLACE -> PLACED where asked, and while CALLING_IN it cancels the call-in (PLACED,
//!     every answer cleared); RETRIVE -> no beacon; CALL_IN -> CALLING_IN, every answer cleared
//!     (the leader must hold the start's cost). Answered {beacon, team_id}; the
//!     party MPTeamBeaconNotice; the channel SceneMPBeaconNotice{beacons{leader: beacon}} without
//!     channel_label and scene_id ({leader: {}} once gone). The leader leaving the beacon's
//!     channel takes it back. Players entering a channel (or logging in to it) find its beacons
//!     in the scene data (SceneData.m_p_beacons, as the channel sees them).
//!   The call-in: each member answers MPBeaconPlayerReadyReq{team_id, is_ready} (the client
//!     sends it on entering BeaconRange and takes it back on leaving; where they stand is
//!     checked at the start, not here): shown to the party only. Once every member but the
//!     leader has answered, and there are enough players, the channel is shown the beacon, then
//!     the party MPBeaconCanStartNotice{team_id, can_start}. The leader confirms with
//!     GenericSceneAReq{3 MpBeaconPlayerReady, [team_id, true]}, answered with the same: the
//!     client sends it with the call-in, before anyone answered, and it holds for the whole
//!     call-in. The leader shows as ready, and the beacon's can_start, once everyone else is
//!     ready and the party was told so: after the confirm if that came last, after
//!     MPBeaconCanStartNotice if the confirm came first; to the party and the channel. Outside a
//!     call-in an answer taken back (is_ready / ready false) is OK and changes nothing: after a
//!     cancel the leader's client takes its confirm back, repeating it until answered OK; one
//!     given is MP_NOT_STARTING.
//!
//! The game (play.rs, room.rs)
//!   MPGameStartReq (the leader, everyone ready; fewer members than the mode's least
//!     MP_TEAM_MEMBER_NOT_ENOUGH; anyone, the leader too, in another channel or farther than
//!     BeaconRange from the beacon MP_MEMBERS_NOT_AROUND) -> the start's cost (1 Game Coin)
//!     taken, its PackNotice, {team_id}; the party MPRoomEnterNotice{room_info, game_mode_info
//!     with a map picked at random, of those no other party in the channel plays}; the beacon
//!     gone (MPTeamBeaconNotice{team_id}, the channel {leader: {}}).
//!   MPPlayRoomReadyReq{ready} -> OK; once every player is (or after TeamPlayReadyTimeout) event
//!     GameReady{time: the map's limit in seconds}, and 5 s later GameStart{game_start_time}. In a
//!     party but not in its game: MP_PLAYER_NOT_IN_ROOM.
//!   MPPlayRoomEventReq{events}: never answered. Each event of the course goes to the room, the
//!     sender included, with what it caused.
//!     Platforms 1..n (n the goal): EnterPlatform, LeavePlatform (with who), EnterMagicArea,
//!     LeaveMagicArea. A platform is held while someone stands on it or is in the magic area of
//!     the one before or after it; no longer held it starts to hide (StartHidePlatform), and goes
//!     (HidePlatform) once unheld for TeamPlayPlatformHideWaitTime; held again it is shown
//!     (ShowPlatform). The first and the goal are shown at the start, the goal never hides.
//!     Entering the goal's magic area finishes: GameFinish{time from the start, in tenths of a
//!     second, player_id}; the last finisher's with play_mode 1, and the results follow
//!     TeamPlayPlatformFinishDelay later.
//!     Balloons 0..n-1: DestroyObject{id} (with who), each balloon once; the results follow
//!     the last.
//!     A collapsing floor (collapse.rs): CollapseFailReq -> OK, and whoever is off the floor
//!     during the play, said so or seen there, is out for good: CollapseFailNotice{player_id}
//!     to the room; the results follow once one is left. Outside a game on one
//!     MP_PLAYER_NOT_IN_ROOM.
//!   The map's time limit ends a game anyway. MPPlayRoomSettlementNotice to each player still in
//!     the room: rank{star, finish times, balloons or seconds per player}, gameplayId, rewards and
//!     extraRewards (Game Points), total_consume_time; then its PackNotice. Stars: the map's
//!     thresholds, of balloons burst, of the percent of players who finished or of the percent
//!     of a collapsing floor's time everyone lasted. Game Points: 50 a star, at most GameCredits_WeekMax a week; the day's first game adds
//!     GameCredits_DayBonus.
//!   MPPlayRoomExitReq -> {team_id}: leaving the game leaves its party, forfeits the results and
//!     keeps the player out of parties until the game ends (MP_TEAM_GAME_STARTED); going offline
//!     also for TeamGameRestrictJoin seconds (MP_IN_CD). The rest MPPlayRoomExitNotice{team_id,
//!     player_id} and MPTeamMemberNotice; a leaving leader hands the party to the next player,
//!     under their id (MPRoomAssignHostNotice{room_id}).
//!   MPPlayRoomRewardInfoReq -> the Game Points left this week, and today's bonus.
//!   While a game runs, the party's own requests are refused MP_TEAM_GAME_STARTED.
//!
//! Outside a party: MPTeamCreate{} BAD_REQ, MPTeamInfo{} BAD_REQ, MPTeamJoin{} MP_TEAM_NOT_EXIST,
//! MPBeaconPlayerReady{} MP_TEAM_NOT_EXIST, Rename / GameModeChange / Quit / Dismiss
//! MP_NOT_IN_TEAM, MPGameStart MP_BEACON_NOT_EXIST; MPSwapCharacter, MPBeaconAction and the
//! room's requests get no reply but PlayerNotInMPTeamNotice{msg_id, packet_id}. Other refusals
//! use the code whose client text says so (MsgCodeTips). A party name with control characters
//! is MP_TEAM_NAME_INVALID, as player names are ILLEGAL_CHAR; one with a listed word BAD_WORD.

pub mod collapse;
mod party;
mod play;
pub mod room;

use party::{Beacon, Member, Party};
pub use party::{Lock, Parties};
pub use play::{collapse_fail, due, moved, reward_info, room_event, room_exit, room_ready, start};

use super::{Ctx, HandlerResult, Refused, friend, friendship, refuse, words, world};
use crate::ensure;
use crate::gamedata::PLAZA;
use crate::gamedata::game_hall::SubMode;
use crate::log;
use crate::log::unix_now;
use crate::proto::pb::{self, MpBeaconAction as Action, MpBeaconStatus as BeaconStatus};
use crate::proto::{MsgId, Status};

/// GenericSceneAReq's id for a beacon answer (GenericMsgId MpBeaconPlayerReady).
pub const GENERIC_READY: u32 = pb::GenericMsgId::MpBeaconPlayerReady as u32;

pub fn create(ctx: &mut Ctx, req: pb::MpTeamCreateReq) -> HandlerResult {
    ensure!(
        req.mode_id != 0 || req.sub_mode_id != 0,
        Status::BadReq,
        "no mode"
    );
    unlocked(ctx)?;
    let me = ctx.player.id();
    ensure!(
        ctx.world.halls.of(me).is_none(),
        Status::MpAlreadyInTeam,
        "already in a party"
    );
    ensure!(
        ctx.player.row.scene_id == PLAZA,
        Status::NotInMainCity,
        "in scene {}, not a plaza",
        ctx.player.row.scene_id
    );
    not_locked_out(ctx)?;
    let sub = sub_mode(ctx, req.mode_id, req.sub_mode_id, Status::MpInvalidTeamType)?;
    let name = checked_name(ctx, &req.team_name)?;
    let party = Party::new(member(ctx, req.character_id)?, name, &sub);
    let detail = party.detail();
    ctx.world.halls.create(party);
    ctx.reply(&pb::MpTeamCreateRsp {
        status: Status::Ok as i32,
        team_detail: Some(detail),
    });
    log!(
        ctx.shared.log,
        "game-hall-create",
        player = me,
        mode = req.sub_mode_id
    );
    Ok(())
}

pub fn info(ctx: &mut Ctx, req: pb::MpTeamInfoReq) -> HandlerResult {
    ensure!(req.team_id != 0, Status::BadReq, "no party named");
    let team_detail = Some(existing(ctx, req.team_id)?.detail());
    ctx.reply(&pb::MpTeamInfoRsp {
        status: Status::Ok as i32,
        team_detail,
    });
    Ok(())
}

pub fn join(ctx: &mut Ctx, req: pb::MpTeamJoinReq) -> HandlerResult {
    let me = ctx.player.id();
    let party = existing(ctx, req.team_id)?;
    let team_id = party.id;
    unlocked(ctx)?;
    ensure!(
        !party.has(me),
        Status::MpPlayerAlreadyInTeam,
        "in party {team_id} already"
    );
    let leader = party.leader;
    ensure!(
        !(ctx.others.get(&leader)).is_some_and(|l| friendship::has_blocked(l, me)),
        Status::MpLeaderBlocked,
        "party {team_id}'s leader {leader} blocked the player"
    );
    ensure!(
        ctx.world.halls.of(me).is_none(),
        Status::MpAlreadyInTeam,
        "in another party"
    );
    not_locked_out(ctx)?;
    not_playing(party)?;
    ensure!(
        !ctx.world.halls.kept_out(team_id, me, unix_now()),
        Status::MpInTeamKickCd,
        "kicked from party {team_id} lately"
    );
    ensure!(
        !party.calling_in(),
        Status::MpTeamCannotJoin,
        "party {team_id} is calling in"
    );
    ensure!(
        !party.is_full(),
        Status::MpTeamFull,
        "party {team_id} is full"
    );
    let member = member(ctx, req.character_id)?;
    ctx.world.halls.join(team_id, member);
    let detail = party_of(ctx, team_id).detail();
    ctx.reply(&pb::MpTeamJoinRsp {
        status: Status::Ok as i32,
        team_detail: Some(detail),
    });
    // The joiner too: their client shows the members (names, the party window) from the notice.
    members_changed(ctx, team_id, None);
    log!(
        ctx.shared.log,
        "game-hall-join",
        player = me,
        party = team_id
    );
    Ok(())
}

pub fn quit(ctx: &mut Ctx, _req: pb::MpTeamQuitReq) -> HandlerResult {
    let me = ctx.player.id();
    let Some(party) = ctx.world.halls.of(me) else {
        return refuse(Status::MpNotInTeam, "not in a party");
    };
    ensure!(
        party.leader != me,
        Status::MpLeaderCannotQuit,
        "the leader dismisses instead"
    );
    not_playing(party)?;
    let team_id = party.id;
    ctx.world.halls.remove(team_id, me);
    ctx.reply(&pb::MpTeamQuitRsp {
        status: Status::Ok as i32,
        team_id,
    });
    members_changed(ctx, team_id, None);
    Ok(())
}

pub fn kick(ctx: &mut Ctx, req: pb::MpTeamKickMemberReq) -> HandlerResult {
    let me = ctx.player.id();
    let party = leading(ctx, me)?;
    not_playing(party)?;
    let (team_id, target) = (party.id, req.target_id);
    ensure!(
        target != me && party.has(target),
        Status::PlayerNotInMpTeam,
        "{target} is no other member"
    );
    ctx.world.halls.remove(team_id, target);
    let until = unix_now() + ctx.data().game_hall.kick_rejoin_s;
    ctx.world.halls.kick_until(team_id, target, until);
    ctx.reply(&pb::MpTeamKickMemberRsp {
        status: Status::Ok as i32,
        target_id: target,
    });
    let kicked = pb::MpTeamPlayerKickedNotice {
        status: Status::Ok as i32,
        team_id,
    };
    ctx.world.tell(target, &kicked);
    members_changed(ctx, team_id, None);
    Ok(())
}

pub fn invite(ctx: &mut Ctx, req: pb::MpTeamInviteReq) -> HandlerResult {
    let me = ctx.player.id();
    let Some(party) = ctx.world.halls.of(me) else {
        return refuse(Status::MpInviterNotInTeam, "not in a party");
    };
    not_playing(party)?;
    let target = req.target_id;
    ensure!(
        target != 0 && target != me,
        Status::BadReq,
        "invite {target}"
    );
    ensure!(
        ctx.world.halls.of(target).is_none(),
        Status::MpInviteeInTeam,
        "{target} is in a party"
    );
    let here = ctx.world.location(me);
    ensure!(
        here.is_some() && ctx.world.location(target) == here,
        Status::MpInviteeNotSameChannel,
        "{target} is not in this channel"
    );
    ensure!(
        !party.is_full(),
        Status::MpTeamFull,
        "party {} is full",
        party.id
    );
    let notice = pb::MpTeamInviteNotice {
        status: Status::Ok as i32,
        inviter: me,
        team_base: Some(party.base()),
    };
    ctx.world.tell(target, &notice);
    ctx.reply(&pb::MpTeamInviteRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

pub fn rename(ctx: &mut Ctx, req: pb::MpTeamRenameReq) -> HandlerResult {
    let me = ctx.player.id();
    let party = leading(ctx, me)?;
    not_playing(party)?;
    let (team_id, old) = (party.id, party.name.clone());
    let name = checked_name(ctx, &req.new_name)?;
    ensure!(name != old, Status::MpTeamNameUnchanged, "same name");
    party_of_mut(ctx, team_id).name = name.clone();
    ctx.reply(&pb::MpTeamRenameRsp {
        status: Status::Ok as i32,
        new_name: name.clone(),
        team_id,
    });
    let notice = pb::MpTeamRenameNotice {
        status: Status::Ok as i32,
        team_id,
        team_name: name,
    };
    tell_party(ctx, team_id, &notice, Some(me));
    show_beacon(ctx, team_id, Shown::PartyAndChannel);
    Ok(())
}

pub fn change_mode(ctx: &mut Ctx, req: pb::MpTeamGameModeChangeReq) -> HandlerResult {
    let me = ctx.player.id();
    let party = leading(ctx, me)?;
    not_playing(party)?;
    let (team_id, members) = (party.id, party.members.len() as u32);
    ensure!(
        (party.mode_id, party.sub_mode_id) != (req.mode_id, req.sub_mode_id),
        Status::MpPlayInfoUnchanged,
        "same mode"
    );
    ensure!(
        !party.calling_in(),
        Status::MpCannotChangeMode,
        "calling in"
    );
    let sub = sub_mode(
        ctx,
        req.mode_id,
        req.sub_mode_id,
        Status::MpCannotChangeMode,
    )?;
    ensure!(
        members <= sub.max_players,
        Status::MpCannotChangeMode,
        "{members} members, the mode takes {}",
        sub.max_players
    );
    let p = party_of_mut(ctx, team_id);
    p.set_mode(&sub);
    let game_mode = Some(p.mode_info());
    ctx.reply(&pb::MpTeamGameModeChangeRsp {
        status: Status::Ok as i32,
        team_id,
        game_mode,
    });
    let notice = pb::MpTeamGameModeChangeNotice {
        status: Status::Ok as i32,
        team_id,
        game_mode,
    };
    tell_party(ctx, team_id, &notice, Some(me));
    show_beacon(ctx, team_id, Shown::PartyAndChannel);
    Ok(())
}

pub fn swap_character(ctx: &mut Ctx, req: pb::MpSwapCharacterReq) -> HandlerResult {
    let me = ctx.player.id();
    let Some(party) = ctx.world.halls.of(me) else {
        return not_in_party::<pb::MpSwapCharacterReq>(ctx);
    };
    not_playing(party)?;
    let team_id = party.id;
    let playing = (party.members.iter())
        .find(|m| m.player_id == me)
        .map(|m| m.character.character_id);
    ensure!(
        playing != Some(req.character_id),
        Status::MpCharacterUnchanged,
        "playing {} already",
        req.character_id
    );
    let member = member(ctx, req.character_id)?;
    let new_info = member.mp_player().player_info;
    let p = party_of_mut(ctx, team_id);
    if let Some(m) = p.members.iter_mut().find(|m| m.player_id == me) {
        *m = member;
    }
    ctx.reply(&pb::MpSwapCharacterRsp {
        status: Status::Ok as i32,
        new_info,
    });
    members_changed(ctx, team_id, Some(me));
    Ok(())
}

pub fn dismiss(ctx: &mut Ctx, _req: pb::MpTeamDismissReq) -> HandlerResult {
    let me = ctx.player.id();
    let party = leading(ctx, me)?;
    not_playing(party)?;
    let team_id = party.id;
    end_party(ctx, team_id);
    ctx.reply(&pb::MpTeamDismissRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

pub fn beacon_action(ctx: &mut Ctx, req: pb::MpBeaconActionReq) -> HandlerResult {
    let me = ctx.player.id();
    let Some(party) = ctx.world.halls.of(me) else {
        return not_in_party::<pb::MpBeaconActionReq>(ctx);
    };
    ensure!(
        party.leader == me,
        Status::MpTeamNotLeader,
        "not the leader"
    );
    not_playing(party)?;
    let (team_id, min) = (party.id, party.min_members);
    let mode = (party.mode_id, party.sub_mode_id);
    let status = party.beacon.as_ref().map(|b| b.status);
    let members = party.members.len() as u32;
    match Action::try_from(req.action).unwrap_or(Action::None) {
        Action::Move => {
            ensure!(
                matches!(status, None | Some(BeaconStatus::Placed)),
                Status::MpBeaconCannotMove,
                "beacon {status:?}"
            );
            let Some(pos) = ctx.session.pos else {
                return refuse(Status::MpBeaconCannotMove, "the leader stands nowhere");
            };
            let rot = ctx.session.rot.unwrap_or_default();
            let (scene_id, channel_id) = (ctx.player.row.scene_id, ctx.player.row.channel_id);
            let channel_label = super::scene::channel_label(ctx, channel_id);
            let old = party_of_mut(ctx, team_id).beacon.replace(Beacon {
                status: BeaconStatus::Moving,
                pos,
                rot,
                scene_id,
                channel_id,
                channel_label,
                ready: Default::default(),
                told_others_ready: false,
            });
            if let Some(old) = old.filter(|b| (b.scene_id, b.channel_id) != (scene_id, channel_id))
            {
                gone_from_channel(ctx, me, &old);
            }
        }
        Action::Place if status == Some(BeaconStatus::CallingIn) => {
            // The call-in cancelled: the beacon stays where it stands.
            let b = beacon_mut(ctx, team_id);
            (b.status, b.told_others_ready) = (BeaconStatus::Placed, false);
            b.ready.clear();
        }
        Action::Place => {
            ensure!(
                status == Some(BeaconStatus::Moving),
                Status::MpBeaconCannotPlace,
                "beacon {status:?}"
            );
            let Some(pos) = req.position.as_ref() else {
                return refuse(Status::BadReq, "no position");
            };
            let v = |p: &pb::Vector3| (p.x, p.y, p.z);
            let rot = req.rotation.as_ref().map(v);
            let b = beacon_mut(ctx, team_id);
            (b.status, b.pos) = (BeaconStatus::Placed, v(pos));
            b.rot = rot.unwrap_or(b.rot);
        }
        Action::Retrive => {
            ensure!(status.is_some(), Status::MpBeaconNotExist, "no beacon");
            ensure!(
                status != Some(BeaconStatus::CallingIn),
                Status::MpBeaconCannotRetrieve,
                "calling in"
            );
            let b = party_of_mut(ctx, team_id).beacon.take();
            ctx.reply(&pb::MpBeaconActionRsp {
                status: Status::Ok as i32,
                beacon: None,
                team_id,
            });
            tell_party(ctx, team_id, &beacon_notice(team_id, None), None);
            if let Some(b) = b {
                gone_from_channel(ctx, me, &b);
            }
            return Ok(());
        }
        Action::CallIn => {
            ensure!(
                matches!(status, Some(BeaconStatus::Placed | BeaconStatus::CallingIn)),
                Status::MpBeaconNotPlaced,
                "beacon {status:?}"
            );
            ensure!(
                status != Some(BeaconStatus::CallingIn),
                Status::MpBeaconCannotCallIn,
                "calling in already"
            );
            ensure!(
                members >= min,
                Status::MpMembersNotEnough,
                "{members} members, the mode needs {min}"
            );
            play::can_pay(ctx, mode.0, mode.1)?;
            let b = beacon_mut(ctx, team_id);
            (b.status, b.told_others_ready) = (BeaconStatus::CallingIn, false);
            b.ready.clear();
        }
        Action::None => return refuse(Status::BadReq, "no action"),
    }
    let beacon = party_of(ctx, team_id).beacon_info();
    ctx.reply(&pb::MpBeaconActionRsp {
        status: Status::Ok as i32,
        beacon,
        team_id,
    });
    show_beacon(ctx, team_id, Shown::PartyAndChannel);
    Ok(())
}

/// A member's answer to the call-in (is_ready false takes it back).
pub fn player_ready(ctx: &mut Ctx, req: pb::MpBeaconPlayerReadyReq) -> HandlerResult {
    let changed = answer(ctx, req.team_id, req.is_ready)?;
    ctx.reply(&pb::MpBeaconPlayerReadyRsp {
        status: Status::Ok as i32,
    });
    answered(ctx, req.team_id, changed);
    Ok(())
}

/// GenericSceneAReq{MpBeaconPlayerReady, [team_id, ready]}: the leader's confirm, answered
/// with what it carried.
pub fn generic_ready(ctx: &mut Ctx, req: pb::GenericSceneAReq) -> HandlerResult {
    let (team, ready) = match &req.params[..] {
        [team, ready, ..] => (team.int_value, ready.bool_value),
        _ => return refuse(Status::BadReq, format!("params {:?}", req.params)),
    };
    let Ok(team_id) = u32::try_from(team) else {
        return refuse(Status::BadReq, format!("party {team}"));
    };
    let changed = answer(ctx, team_id, ready)?;
    ctx.reply(&pb::GenericSceneARsp {
        status: Status::Ok as i32,
        generic_msg_id: req.generic_msg_id,
        params: req.params,
        param_map: req.param_map,
    });
    answered(ctx, team_id, changed);
    Ok(())
}

/// A player gone offline leaves their party; a leader's party ends. In a game, they leave it as
/// by MPPlayRoomExitReq, and are kept out of parties for TeamGameRestrictJoin too.
pub fn gone(ctx: &mut Ctx) {
    let me = ctx.player.id();
    let Some(party) = ctx.world.halls.of(me) else {
        return;
    };
    let team_id = party.id;
    if party.playing() {
        play::leave_game(ctx, team_id, true);
    } else if party.leader == me {
        end_party(ctx, team_id);
    } else {
        ctx.world.halls.remove(team_id, me);
        members_changed(ctx, team_id, None);
    }
}

/// The player is leaving their channel for (scene_id, channel_id): a leader's beacon elsewhere is
/// taken back (the client's tip: "The beacon will be automatically retrieved after you leave the
/// scene").
pub fn leaving(ctx: &mut Ctx, scene_id: u32, channel_id: u32) {
    let me = ctx.player.id();
    let Some(party) = ctx.world.halls.of(me).filter(|p| p.leader == me) else {
        return;
    };
    let team_id = party.id;
    let Some(b) =
        (party.beacon.as_ref()).filter(|b| (b.scene_id, b.channel_id) != (scene_id, channel_id))
    else {
        return;
    };
    let b = b.clone();
    party_of_mut(ctx, team_id).beacon = None;
    tell_party(ctx, team_id, &beacon_notice(team_id, None), None);
    gone_from_channel(ctx, me, &b);
}

/// The beacons of a channel as the scene data carries them (SceneData.m_p_beacons, as the
/// channel sees them): the client draws a scene's beacons anew from its scene data.
pub fn beacons_in(ctx: &Ctx, scene_id: u32, channel_id: u32) -> Vec<pb::MpBeacon> {
    let mut beacons: Vec<pb::MpBeacon> = (ctx.world.halls.beacons_in(scene_id, channel_id))
        .into_iter()
        .filter_map(|p| p.scene_beacon())
        .collect();
    beacons.sort_by_key(|b| b.owner_id);
    beacons
}

// --- the call-in ----------------------------------------------------------------------------

/// The player's answer to their party's call-in, checked and kept; whether it changed anything.
/// Where the player stands is not checked here: the client answers as its player enters the
/// beacon's range and takes the answer back on leaving it; starting checks positions.
/// Outside a call-in nobody is ready, so taking an answer back changes nothing and is OK (the
/// leader's client takes its confirm back after cancelling, and repeats it until answered OK).
fn answer(ctx: &mut Ctx, team_id: u32, ready: bool) -> Result<bool, Refused> {
    let me = ctx.player.id();
    let party = existing(ctx, team_id)?;
    ensure!(
        party.has(me),
        Status::PlayerNotInMpTeam,
        "not in party {team_id}"
    );
    let Some(b) = party.beacon.as_ref().filter(|_| party.calling_in()) else {
        if !ready {
            return Ok(false);
        }
        return refuse(Status::MpNotStarting, "the beacon is not calling in");
    };
    let was = b.ready.contains(&me);
    let b = beacon_mut(ctx, team_id);
    if ready {
        b.ready.insert(me);
    } else {
        b.ready.remove(&me);
    }
    Ok(was != ready)
}

/// After an answer that changed something: a change in whether everyone else is ready is told
/// (`tell_turnover`). Otherwise a member's answer is shown to the party, and the leader's
/// confirm to the party and the channel once everyone else is ready (before that it shows
/// nothing).
fn answered(ctx: &mut Ctx, team_id: u32, changed: bool) {
    if !changed || tell_turnover(ctx, team_id) {
        return;
    }
    let party = party_of(ctx, team_id);
    if party.leader != ctx.player.id() {
        show_beacon(ctx, team_id, Shown::Party);
    } else if party.others_ready() {
        show_beacon(ctx, team_id, Shown::PartyAndChannel);
    }
}

/// Tells of a change in whether everyone but the leader is ready, since the party was last told.
///
/// The party and the channel are shown the beacon, then the party gets MPBeaconCanStartNotice.
/// When everyone else is now ready, the beacon is shown before the leader's confirm counts,
/// and again after it if the leader has confirmed; when they no longer are, the leader is no
/// longer shown ready from the first showing. Returns whether it told anything.
fn tell_turnover(ctx: &mut Ctx, team_id: u32) -> bool {
    let party = party_of(ctx, team_id);
    let now = party.others_ready();
    let Some(b) = (party.beacon.as_ref()).filter(|b| b.told_others_ready != now) else {
        return false;
    };
    let confirmed = b.ready.contains(&party.leader);
    if !now {
        beacon_mut(ctx, team_id).told_others_ready = false;
    }
    show_beacon(ctx, team_id, Shown::PartyAndChannel);
    tell_can_start(ctx, team_id, now);
    if now {
        beacon_mut(ctx, team_id).told_others_ready = true;
        if confirmed {
            show_beacon(ctx, team_id, Shown::PartyAndChannel);
        }
    }
    true
}

fn tell_can_start(ctx: &mut Ctx, team_id: u32, can_start: bool) {
    let notice = pb::MpBeaconCanStartNotice {
        status: Status::Ok as i32,
        team_id,
        can_start,
    };
    tell_party(ctx, team_id, &notice, None);
}

// --- helpers --------------------------------------------------------------------------------

/// Refused until the player holds the Game Hall's unlock (PlayerUnlock TeamGamePlayer, the one
/// the client checks before joining a party).
fn unlocked(ctx: &Ctx) -> HandlerResult {
    let item = (ctx.data().items).unlock_item(pb::EUnlockFunctionType::TeamGamePlayer);
    ensure!(
        item.is_some_and(|i| ctx.player.count(i) > 0),
        Status::MpModeLocked,
        "the Game Hall's unlock ({item:?}) not held"
    );
    Ok(())
}

/// Refused while the player is kept out of parties for leaving a game early.
fn not_locked_out(ctx: &Ctx) -> HandlerResult {
    match ctx.world.halls.lock(ctx.player.id(), unix_now()) {
        Some(Lock::GameGoesOn) => refuse(Status::MpTeamGameStarted, "left a game that goes on"),
        Some(Lock::Until(t)) => refuse(
            Status::MpInCd,
            format!("left a game by going offline: kept out until {t}"),
        ),
        None => Ok(()),
    }
}

/// Refused while the party plays (MP_TEAM_GAME_STARTED: "please wait until it ends").
fn not_playing(party: &Party) -> HandlerResult {
    ensure!(
        !party.playing(),
        Status::MpTeamGameStarted,
        "party {} is playing",
        party.id
    );
    Ok(())
}

/// A sub mode of the tables, else `refused`.
fn sub_mode(
    ctx: &Ctx,
    mode_id: u32,
    sub_mode_id: u32,
    refused: Status,
) -> Result<SubMode, Refused> {
    match ctx.data().game_hall.sub_mode(mode_id, sub_mode_id) {
        Some(s) => Ok(s.clone()),
        None => refuse(refused, format!("no sub mode {mode_id}/{sub_mode_id}")),
    }
}

/// A party name as kept: trimmed, not empty, at most TeamNameMaxLen characters, not only
/// digits, no control characters (as player names).
fn checked_name(ctx: &Ctx, name: &str) -> Result<String, Refused> {
    let name = name.trim();
    ensure!(!name.is_empty(), Status::MpTeamNameEmpty, "empty name");
    let max = ctx.data().game_hall.name_max;
    let n = name.chars().count();
    ensure!(
        n <= max,
        Status::MpTeamNameTooLong,
        "{n} characters, at most {max}"
    );
    ensure!(
        !name.chars().all(|c| c.is_ascii_digit()),
        Status::MpTeamNamePureDigit,
        "only digits"
    );
    ensure!(
        !name.chars().any(char::is_control),
        Status::MpTeamNameInvalid,
        "control characters"
    );
    words::allowed(ctx, "party's name", name)?;
    Ok(name.to_owned())
}

/// The player as a party member playing one of their characters.
fn member(ctx: &Ctx, character_id: u32) -> Result<Member, Refused> {
    let Some(character) = ctx.player.character(character_id).cloned() else {
        return refuse(
            Status::MpCharacterInvalid,
            format!("no character {character_id}"),
        );
    };
    Ok(Member {
        player_id: ctx.player.id(),
        character,
        brief: friend::brief(ctx.player),
    })
}

/// A party by id (MP_TEAM_NOT_EXIST when there is none).
fn existing<'a>(ctx: &'a Ctx<'_>, team_id: u32) -> Result<&'a Party, Refused> {
    match ctx.world.halls.get(team_id) {
        Some(p) => Ok(p),
        None => refuse(Status::MpTeamNotExist, format!("no party {team_id}")),
    }
}

/// The party the player leads (refused when in none or not its leader).
fn leading<'a>(ctx: &'a Ctx<'_>, me: u32) -> Result<&'a Party, Refused> {
    let Some(party) = ctx.world.halls.of(me) else {
        return refuse(Status::MpNotInTeam, "not in a party");
    };
    ensure!(
        party.leader == me,
        Status::MpTeamNotLeader,
        "not the leader"
    );
    Ok(party)
}

fn party_of<'a>(ctx: &'a Ctx, team_id: u32) -> &'a Party {
    ctx.world.halls.get(team_id).expect("checked by the caller")
}

fn party_of_mut<'a>(ctx: &'a mut Ctx, team_id: u32) -> &'a mut Party {
    ctx.world
        .halls
        .get_mut(team_id)
        .expect("checked by the caller")
}

fn beacon_mut<'a>(ctx: &'a mut Ctx, team_id: u32) -> &'a mut Beacon {
    (party_of_mut(ctx, team_id).beacon.as_mut()).expect("checked by the caller")
}

/// The members of `party` not by its beacon: in another scene or channel, or farther from it
/// than BeaconRange (where they last moved to). None without a beacon.
fn away_from_beacon(ctx: &Ctx, party: &Party) -> Vec<u32> {
    let Some(b) = party.beacon.as_ref() else {
        return Vec::new();
    };
    let reach = ctx.data().game_hall.beacon_reach;
    let by_it = |id: u32| {
        ctx.world.location(id) == Some((b.scene_id, b.channel_id))
            && (ctx.world.member(id))
                .is_some_and(|m| m.pos.is_some_and(|p| world::within(p, b.pos, reach)))
    };
    party.ids().into_iter().filter(|&id| !by_it(id)).collect()
}

/// No reply to a request from outside a party: PlayerNotInMPTeamNotice naming it.
fn not_in_party<R: MsgId>(ctx: &mut Ctx) -> HandlerResult {
    ctx.notify(&pb::PlayerNotInMpTeamNotice {
        status: Status::Ok as i32,
        msg_id: R::ID,
        packet_id: ctx.pkt.unwrap_or(0),
    });
    Ok(())
}

/// A notice to every member of a party (but `except`).
fn tell_party<T: MsgId>(ctx: &mut Ctx, team_id: u32, msg: &T, except: Option<u32>) {
    let ids = party_of(ctx, team_id).ids();
    tell(ctx, ids.into_iter().filter(|id| Some(*id) != except), msg);
}

/// A notice to everyone in a channel.
fn tell_channel<T: MsgId>(ctx: &mut Ctx, scene_id: u32, channel_id: u32, msg: &T) {
    let ids: Vec<u32> = ctx.world.members((scene_id, channel_id)).collect();
    tell(ctx, ids, msg);
}

fn tell<T: MsgId>(ctx: &mut Ctx, ids: impl IntoIterator<Item = u32>, msg: &T) {
    let me = ctx.player.id();
    for id in ids {
        if id == me {
            ctx.notify(msg);
        } else {
            ctx.world.tell(id, msg);
        }
    }
}

/// The members changed: the members (but `except`) get MPTeamMemberNotice, then the beacon's
/// notices (with MPBeaconCanStartNotice if whether everyone else is ready changed,
/// `tell_turnover`).
fn members_changed(ctx: &mut Ctx, team_id: u32, except: Option<u32>) {
    let notice = pb::MpTeamMemberNotice {
        status: Status::Ok as i32,
        team_id,
        members: Some(party_of(ctx, team_id).members_info()),
    };
    tell_party(ctx, team_id, &notice, except);
    if !tell_turnover(ctx, team_id) {
        show_beacon(ctx, team_id, Shown::PartyAndChannel);
    }
}

/// Who is shown the beacon as it now is.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Party,
    PartyAndChannel,
}

fn beacon_notice(team_id: u32, beacon: Option<pb::MpBeacon>) -> pb::MpTeamBeaconNotice {
    pb::MpTeamBeaconNotice {
        status: Status::Ok as i32,
        beacon,
        team_id,
    }
}

/// The beacon as it now is, to its party (MPTeamBeaconNotice) and maybe its channel
/// (SceneMPBeaconNotice); nothing when the party has none.
fn show_beacon(ctx: &mut Ctx, team_id: u32, shown: Shown) {
    let party = party_of(ctx, team_id);
    let (Some(beacon), Some(seen), Some(b)) = (
        party.beacon_info(),
        party.scene_beacon(),
        party.beacon.as_ref(),
    ) else {
        return;
    };
    let (leader, scene_id, channel_id) = (party.leader, b.scene_id, b.channel_id);
    tell_party(ctx, team_id, &beacon_notice(team_id, Some(beacon)), None);
    if shown == Shown::PartyAndChannel {
        let to_channel = pb::SceneMpBeaconNotice {
            status: Status::Ok as i32,
            beacons: [(leader, seen)].into(),
        };
        tell_channel(ctx, scene_id, channel_id, &to_channel);
    }
}

/// A beacon gone from its channel: shown there as {leader: {}}.
fn gone_from_channel(ctx: &mut Ctx, leader: u32, b: &Beacon) {
    let to_channel = pb::SceneMpBeaconNotice {
        status: Status::Ok as i32,
        beacons: [(leader, pb::MpBeacon::default())].into(),
    };
    tell_channel(ctx, b.scene_id, b.channel_id, &to_channel);
}

/// A party ends: every member told (the leader first), its beacon taken from its channel.
fn end_party(ctx: &mut Ctx, team_id: u32) {
    let notice = pb::MpTeamDismissNotice {
        status: Status::Ok as i32,
        team_id,
    };
    tell_party(ctx, team_id, &notice, None);
    let party = party_of_mut(ctx, team_id);
    let (leader, beacon) = (party.leader, party.beacon.take());
    if let Some(b) = beacon {
        gone_from_channel(ctx, leader, &b);
    }
    ctx.world.halls.dismiss(team_id);
    log!(ctx.shared.log, "game-hall-dismiss", party = team_id);
}
