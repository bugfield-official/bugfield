//! Login and the player's main data.
//!
//! Order: VerifyLoginTokenReq -> VerifyLoginTokenRsp (no packet id, no
//! seq), PlayerLoginReq -> PlayerLoginRsp (packet id, no seq), PlayerMainDataReq ->
//! PlayerMainDataRsp (packet id, no seq), then the login notices (seq 1, 2, ...).
//! PlayerPingReq -> PlayerPingRsp (no seq).
//! PlayerOfflineReq (Log Out in the settings) -> PlayerOfflineRsp{reason LOGOUT} with no packet
//! id and no seq, then the connection closes; the player leaves as at any disconnect (position
//! and logout time saved). The server sends the same message before closing a session itself:
//! ANOTHER_LOGIN to the one a newer login replaces, SERVER_SHUTDOWN to everyone when it stops
//! (both shaped as LOGOUT's).
//! Under maintenance (config::Settings::maintenance) a login is refused with
//! SERVERUNDERMAINTENANCE, is_server_open false and the maintenance text; players already
//! online stay. A banned player's is refused with ACCOUNT_BANNED (game::moderation).

use super::world::Known;
use super::{
    Ctx, Game, HandlerResult, PlayerState, SessionId, actions, bag, chat, gathering, items, life,
    likes, moderation, new_player, quests, regular_events, scene, sign_in, turntables,
};
use crate::auth::rules::new_token;
use crate::gamedata::TUTORIAL;
use crate::log;
use crate::log::unix_ms;
use crate::proto::Status;
use crate::proto::pb;
use crate::proto::pb::ChatChannelType as ChatKind;
use crate::store::{Penalty, PenaltyKind, PlayerData, PlayerRow};

pub fn ping(game: &mut Game, sid: SessionId, req: pb::PlayerPingReq, pkt: Option<u32>) {
    if let Some(s) = game.sessions.get_mut(&sid) {
        s.raw(
            &pb::PlayerPingRsp {
                status: Status::Ok as i32,
                client_time_ms: req.client_time_ms,
                server_time_ms: unix_ms(),
            },
            pkt,
        );
    }
}

enum Login {
    Ok(Box<(PlayerRow, PlayerData)>),
    BadToken,
    Banned(Penalty),
}

/// Refused logins after which a connection is closed (the client shows each refusal, so the
/// first ones keep the connection for their message).
pub const LOGIN_TRIES: u8 = 3;

/// How often the game logins of the players online are renewed, in milliseconds: a quarter of
/// a login's life ([auth] token_ttl seconds), at least each second, at most each minute.
pub fn renew_logins_every_ms(token_ttl: i64) -> u64 {
    u64::try_from(token_ttl)
        .unwrap_or(0)
        .saturating_mul(250)
        .clamp(1000, 60_000)
}

/// Renews the game login of everyone online ([`crate::store::Db::renew_tokens`]): each lasts
/// [auth] token_ttl past its player's leaving, however long the player stayed.
pub fn renew_logins(game: &mut Game) {
    let uids: Vec<i64> = game
        .sessions
        .values()
        .filter(|s| s.player_id.is_some())
        .map(|s| s.account_uid)
        .collect();
    if uids.is_empty() {
        return;
    }
    let (store, ttl) = (game.shared.store.clone(), game.shared.settings.token_ttl);
    game.defer(
        async move {
            store
                .call(move |db| db.transaction(|db| db.renew_tokens(&uids, ttl)))
                .await
        },
        |game, renewed| {
            if let Err(e) = renewed {
                log!(game.shared.log, "logins-not-renewed", error = e.to_string());
            }
        },
    );
}

/// Check the token on the store thread, load the player there (an account's first login
/// creates its player: gamedata::new_player), then finish on the game task. A connection logs
/// in once, one check at a time: a login while one is checked or after one succeeded closes it.
pub fn verify_login_token(game: &mut Game, sid: SessionId, req: pb::VerifyLoginTokenReq) {
    let Some(s) = game.sessions.get_mut(&sid) else {
        return;
    };
    if s.player_id.is_some() || s.logging_in {
        log!(
            game.shared.log,
            "gate-login-again",
            sdk_uid = req.sdk_uid,
            logged_in = s.player_id.is_some()
        );
        return game.disconnect(sid, "login sent again");
    }
    if let Some(text) = game.shared.settings.maintenance() {
        let rsp = pb::VerifyLoginTokenRsp {
            status: Status::Serverundermaintenance as i32,
            is_server_open: false,
            text,
            ..Default::default()
        };
        return refuse_login(game, sid, &req, rsp, "under maintenance");
    }
    let Ok(uid) = req.sdk_uid.parse::<i64>() else {
        return refuse_login(
            game,
            sid,
            &req,
            refused(Status::InvalidToken),
            "sdkUid is not a number",
        );
    };
    let (store, token) = (game.shared.store.clone(), req.login_token.clone());
    let token_ttl = game.shared.settings.token_ttl;
    let start = &game.shared.data.new_player;
    let (start_scene, start_team) = (start.scene, start.team());
    if let Some(s) = game.sessions.get_mut(&sid) {
        s.logging_in = true;
    }
    game.defer(
        async move {
            store
                .call(move |db| {
                    if !db.token_valid(uid, &token)? {
                        return Ok(Login::BadToken);
                    }
                    db.renew_tokens(&[uid], token_ttl)?;
                    let row = match db.player_of_account(uid)? {
                        Some(row) => row,
                        None => {
                            db.transaction(|db| db.create_player(uid, start_scene, start_team))?
                        }
                    };
                    if let Some(ban) =
                        db.penalty(row.player_id, PenaltyKind::Ban, log::unix_now())?
                    {
                        return Ok(Login::Banned(ban));
                    }
                    let data = db.load_player_data(row.player_id)?;
                    Ok(Login::Ok(Box::new((row, data))))
                })
                .await
        },
        move |game, result| match result {
            Ok(Login::Ok(loaded)) => finish_login(game, sid, uid, req, loaded.0, loaded.1),
            Ok(Login::BadToken) => refuse_login(
                game,
                sid,
                &req,
                refused(Status::InvalidToken),
                "no such login token for this account",
            ),
            Ok(Login::Banned(ban)) => {
                let (ban_end_time, ban_reason) = moderation::shown(&ban);
                let rsp = pb::VerifyLoginTokenRsp {
                    ban_end_time,
                    ban_reason,
                    ..refused(Status::AccountBanned)
                };
                refuse_login(game, sid, &req, rsp, "banned")
            }
            Err(e) => refuse_login(game, sid, &req, refused(Status::Fail), &e.to_string()),
        },
    );
}

fn refused(status: Status) -> pb::VerifyLoginTokenRsp {
    let mut rsp = pb::VerifyLoginTokenRsp::default();
    rsp.set_status(status);
    rsp
}

/// Answers a refused login.
///
/// The log shows only the token's shape, never its value: the client may encode tokens
/// ("@158@186..."). The [`LOGIN_TRIES`]th refusal on a connection closes it, after the reply.
fn refuse_login(
    game: &mut Game,
    sid: SessionId,
    req: &pb::VerifyLoginTokenReq,
    rsp: pb::VerifyLoginTokenRsp,
    why: &str,
) {
    log!(
        game.shared.log,
        "gate-login-refused",
        sdk_uid = req.sdk_uid,
        why = why,
        token_len = req.login_token.len(),
        token_at_encoded = req.login_token.starts_with('@')
    );
    let Some(s) = game.sessions.get_mut(&sid) else {
        return;
    };
    s.raw(&rsp, None);
    s.logging_in = false;
    s.logins_refused += 1;
    if s.logins_refused >= LOGIN_TRIES {
        game.disconnect(sid, "logins refused");
    }
}

fn finish_login(
    game: &mut Game,
    sid: SessionId,
    uid: i64,
    req: pb::VerifyLoginTokenReq,
    row: PlayerRow,
    data: PlayerData,
) {
    if !game.sessions.contains_key(&sid) {
        return; // The client left while loading
    }
    let pid = row.player_id;
    // One session per player: the new one wins and keeps the old one's state (the newest); a
    // connection logs in once, so the old one is always another.
    let state = match game.session_of(pid).filter(|old| *old != sid) {
        Some(old) => {
            log!(game.shared.log, "gate-replaced", player = pid);
            if let Some(s) = game.sessions.get_mut(&old) {
                tell_offline(s, pb::PlayerOfflineReason::AnotherLogin);
            }
            game.take_over(old)
        }
        None => None,
    };
    let state = match state {
        Some(s) => s,
        None => match PlayerState::load(row, data) {
            Ok(s) => s,
            Err(e) => {
                let why = format!("player {pid}: stored state does not decode: {e}");
                return refuse_login(game, sid, &req, refused(Status::Fail), &why);
            }
        },
    };
    let label = state.row.label;
    let name = state.row.name.clone();
    // A player made at this login is not in the directory yet.
    game.world.add_known(Known {
        player_id: pid,
        label,
        name: name.clone(),
    });
    game.players.insert(pid, state);
    game.bind(sid, pid);
    // Checked above, and the session taken over was another.
    let s = game.sessions.get_mut(&sid).expect("checked above");
    s.player_id = Some(pid);
    s.account_uid = uid;
    s.logging_in = false;
    s.raw(
        &pb::VerifyLoginTokenRsp {
            status: Status::Ok as i32,
            user_id: pid,
            account_type: req.account_type,
            sdk_uid: req.sdk_uid,
            is_server_open: true,
            time_left: u32::MAX,
            os: req.os,
            device_uuid: req.device_uuid,
            ..Default::default()
        },
        None,
    );
    log!(
        game.shared.log,
        "gate-login",
        account = uid,
        player_id = pid,
        label = label,
        name = name
    );
    super::mail::arrived(game, sid, pid);
}

pub fn player_login(ctx: &mut Ctx, _req: pb::PlayerLoginReq) -> HandlerResult {
    if ctx.player.characters.is_empty() {
        new_player::start(ctx)?;
    }
    super::equipment::mend_tools(ctx);
    super::equipment::mend_gear(ctx);
    super::tools::mend_slots(ctx);
    super::ability::pay_crystals(ctx)?;
    let left_in = ctx.player.row.scene_id;
    // Online now: visitors in the player's plaza are shown it from the player's own state.
    ctx.world.drop_plaza_copy(ctx.player.id());
    let (scene_id, channel_id) = scene::login_location(ctx);
    if (scene_id, channel_id) != (left_in, ctx.player.row.channel_id) {
        ctx.player.set_location(scene_id, channel_id, &mut ctx.uow);
    }
    // Back soon in the scene they left: at the spot they left; else at the scene's spawn point
    // (a client told nothing stands where it pleases). The tutorial field keeps the client's own
    // start.
    if scene_id == left_in
        && scene::back_soon(ctx)
        && let Some(s) = ctx.player.scene(scene_id)
    {
        (ctx.session.pos, ctx.session.rot) = (s.pos, s.rot);
    } else if scene_id != TUTORIAL
        && let Some((pos, rot)) = ctx.data().scene_spawn(scene_id, false)
    {
        (ctx.session.pos, ctx.session.rot) = (Some(pos), Some(rot));
    }
    let st = &ctx.shared.settings;
    let p = &ctx.player.row;
    let rsp = pb::PlayerLoginRsp {
        status: Status::Ok as i32,
        server_time_ms: unix_ms(),
        region_name: st.region_name.clone(),
        register_time: p.created as u32,
        analysis_account_id: p.player_id.to_string(),
        server_time_zone: st.time_zone as u32,
        player_name: p.name.clone(),
        client_log_server_token: new_token(),
        scene_id: p.scene_id,
        channel_id: p.channel_id,
        ..Default::default()
    };
    ctx.session.raw(&rsp, ctx.pkt);
    ctx.session.logged_in = true;
    likes::report(ctx);
    Ok(())
}

pub fn main_data(ctx: &Ctx) -> pb::PlayerMainDataRsp {
    let p = &ctx.player.row;
    let mut rsp = ctx.player.profile.clone();
    rsp.status = Status::Ok as i32;
    rsp.player_id = p.player_id;
    rsp.player_name = p.name.clone();
    (rsp.level, rsp.exp, rsp.head, rsp.sign) = (p.level, p.exp, p.head, p.sign.clone());
    rsp.placed_characters = super::garden::placed(ctx.player)
        .iter()
        .map(|c| c.character_id)
        .collect();
    rsp.furniture_item_info = super::furniture::down(ctx.player);
    rsp.create_time = p.created as u32;
    rsp.player_drop_rate_info = Some(super::fatigue::rates(ctx));
    rsp.un_save_outfit_dye_scheme = super::dye::unsaved(ctx);
    rsp.total_guarantee_dye_num = super::dye::count(ctx);
    rsp.player_label = p.label;
    rsp.channel_label = scene::channel_label(ctx, p.channel_id);
    (rsp.scene_id, rsp.channel_id) = (p.scene_id, p.channel_id);
    rsp.team = Some(pb::Team {
        char1: p.team[0],
        char2: p.team[1],
        char3: p.team[2],
    });
    rsp.characters = ctx.player.characters.clone();
    let bonuses = Some(super::side_jobs::bonus_left(ctx));
    rsp.quest_detail = Some(pb::QuestDetail {
        daily_quest_bonus_day_left: bonuses,
        daily_quest_bonus_week_left: bonuses,
        ..quests::shown(ctx)
    });
    // Sent to every account, empty when there is nothing (appearance {}, questionnaire_info {}).
    // The client reads them without a null check, so a new player without them crashed opening
    // the costume menu and the player card (NullReferenceException in
    // UIFashionSystem.SetPlayerAppearanceList and UIMainSystem.UpdateSkin).
    rsp.appearance.get_or_insert_default();
    rsp.questionnaire_info.get_or_insert_default();
    rsp.daily_task = Some(super::wishing::main_data(ctx));
    rsp.player_buffs = super::buffs::main_data(ctx);
    rsp.month_card_over_due_time = super::month_card::until(ctx);
    rsp.month_card_reward_days = super::month_card::days_paid(ctx);
    rsp
}

/// The notices after the bag, in order. Those built from nothing carry the status only.
fn login_notices(ctx: &mut Ctx) {
    moderation::login_notices(ctx);
    ctx.notify(&pb::ShopInitNotice {
        status: Status::Ok as i32,
        ..Default::default()
    });
    let (stickers, actions) = actions::login_notices(ctx.player);
    ctx.notify(&stickers);
    ctx.notify(&chat::offline_notice(ctx.player));
    ctx.notify(&actions);
    // The sign-ins right after the action unlocks.
    let sign_ins = sign_in::data_notice(ctx);
    ctx.notify(&sign_ins);
    let events = super::activity_quests::data_notice(ctx);
    ctx.notify(&events);
    ctx.notify(&pb::ActivityRecallNotice {
        status: Status::Ok as i32,
        ..Default::default()
    });
    ctx.notify(&pb::ActivitySandbagNotice {
        status: Status::Ok as i32,
        ..Default::default()
    });
    ctx.notify(&pb::ActivityKoiNotice {
        status: Status::Ok as i32,
        ..Default::default()
    });
    // The regular events (Daily Dessert) among the event notices.
    let regular = regular_events::data_notice(ctx);
    ctx.notify(&regular);
    let turntables = turntables::data_notice(ctx.player, ctx.data());
    ctx.notify(&turntables);
    let pass = super::battle_pass::info_notice(ctx);
    ctx.notify(&pass);
    // The wishing trees after the event notices, then the day's gift count.
    let trees = super::bless_trees::notice(ctx);
    ctx.notify(&trees);
    let gifts = items::gift_count_notice(ctx);
    ctx.notify(&gifts);
    let rank = super::abyss::title(ctx);
    ctx.notify(&pb::AbyssServerRankNotice {
        status: Status::Ok as i32,
        rank,
    });
    let storage = super::pets::storage_notice(ctx);
    ctx.notify(&storage);
    ctx.notify(&pb::ModuleCloseNotice {
        status: Status::Ok as i32,
        ..Default::default()
    });
}

pub fn offline(ctx: &mut Ctx, _req: pb::PlayerOfflineReq) -> HandlerResult {
    tell_offline(ctx.session, pb::PlayerOfflineReason::Logout);
    ctx.session.closing = Some("logged out");
    Ok(())
}

/// Why the session is about to close (PlayerOfflineRsp, no packet id, no seq).
pub fn tell_offline(session: &mut super::Session, reason: pb::PlayerOfflineReason) {
    session.raw(
        &pb::PlayerOfflineRsp {
            status: Status::Ok as i32,
            reason: reason as i32,
            ..Default::default()
        },
        None,
    );
}

pub fn player_main_data(ctx: &mut Ctx, _req: pb::PlayerMainDataReq) -> HandlerResult {
    super::fatigue::refill(ctx)?; // The day's points in the bag right after main data
    super::quests::owed_unlocks(ctx)?; // Features a quest finished before should have opened
    super::atlas::owed(ctx)?; // What bought boxes did not give before
    super::quests::open_doors(ctx); // The fields' doors that past events' quests hold shut
    super::attachments::owed(ctx)?; // Weapon attachments quests finished before should have given
    super::challenge::owed(ctx); // Challenge times an imported account kept in its scenes
    super::puzzles::owed(ctx); // Puzzles won there, likewise
    super::poster_book::owed(ctx); // Catalog entries of posters had before it was kept
    super::certificates::owed(ctx)?; // Promotion Certificates past a last star
    actions::owed(ctx); // Stickers whose items came before getting one unlocked it
    super::world_level::owed(ctx); // The world-level goals as they stand, untold
    super::stamina::refill_energy(ctx)?; // The game: energy fully recovers daily
    super::stamina::recover(ctx); // And the vitality that came while away
    super::game_coins::refill(ctx); // Game Coins back at login, on a 3 h clock
    super::wishing::new_day(ctx); // The day's wishing tasks, in main data and its QuestNotice
    super::side_jobs::new_day(ctx); // The day's Side Jobs, likewise
    super::activity_quests::start_running(ctx); // The events' quests, in main data too
    super::battle_pass::refresh(ctx); // The pass's quests for today and this week, likewise
    super::buffs::end(ctx, false); // Buffs that ended while away, and when the next one ends
    super::daily_mails::settle(ctx); // Birthdays and what a past season owes, into the mailbox
    sign_in::owed(ctx); // Today as day 1 of a sign-in an update brought since the day's login
    super::dungeon::new_events(ctx); // An event's dungeon that runs again starts over
    super::character_achievements::mark_bought_sets(ctx); // Bought paid sets on their characters
    let rsp = main_data(ctx);
    ctx.session.raw(&rsp, ctx.pkt); // No seq: the notices start at 1
    ctx.session.main_data_sent = true;
    // The wishing state first (seq 2), then the bag (3).
    let wish = super::wishing::update_notice(ctx);
    ctx.notify(&wish);
    let pack = bag::pack_notice(ctx);
    ctx.notify(&pack);
    std::mem::take(&mut ctx.bag); // The whole bag was just sent: no second notice for the refill
    login_notices(ctx);
    let (scene_id, channel_id) = (ctx.player.row.scene_id, ctx.player.row.channel_id);
    let plaza = scene::plaza_in(ctx, scene_id, channel_id);
    let others = scene::join_world(ctx, scene_id, channel_id);
    scene::count_visit(ctx, scene_id, channel_id, plaza.as_ref());
    let scene = scene::scene_data_notice(ctx, scene_id, channel_id, plaza, others);
    ctx.notify(&scene);
    let room = chat::join_room(ctx, chat::login_room(ctx));
    let room_id = room.channel_id;
    ctx.notify(&room);
    let near = ctx.world.chat.channel((scene_id, channel_id));
    ctx.notify(&chat::record(ChatKind::ChatChannelDefault, near));
    ctx.notify(&chat::record(
        ChatKind::ChatChannelChatRoom,
        ctx.world.chat.room(room_id),
    ));
    ctx.notify(&scene::tod_notice());
    // After the login notices, every scene's gather limits.
    let gather = gathering::limits_notice(ctx);
    ctx.notify(&gather);
    quests::announce_flags(ctx);
    // Conditions on what the player holds or has explored, met while away or before the
    // quest started (SceneExplore: game::explore).
    quests::holding(ctx);
    quests::settle(ctx);
    life::finish_studies(ctx);
    Ok(())
}
