//! Scenes and channels: where a player is, entering a scene, and being seen there.
//!
//! Entering a scene (ChangeSceneChannelReq, or leaving a dungeon) is answered:
//! ChangeSceneChannelRsp, SceneDataNotice (the scene's state for this player and
//! the players they are shown), ChatMsgRecordInitNotice (the scene chat so far),
//! ServerSceneSyncDataNotice (ENTER: the player arrives). A scene the player has no stored
//! state for starts from the config tables (its areas, unlocked). Who sees whom, movement and
//! visible changes are the world's (world/).
//!
//! Channels: a player's own channel is their player id (shown as their UID); 1..=10000 are
//! public channels (1, 40, 8282...), shown as themselves; visiting another player's plaza uses
//! that player's channel and shows their garden and placed characters. Two requests lead to
//! another player: a plaza visit names the plaza scene and the owner's UID as channel
//! (owner online or not); a teleport names only target_player_label and goes where they are
//! (follow below). How full a channel may get is the game's own rule (GlobalConfig,
//! gamedata::ChannelRules): matchmaking fills a public channel to its default, a channel
//! chosen by number takes players up to its buffer, following a player up to its maximum; the
//! stage scene has larger ones. Either way in is refused SCENE_NOT_UNLOCK while the stage is
//! closed or the field's quest is not done (game::gates). Matchmaking (the Hot Channel button,
//! Auto-Join Popular Channel) puts a player in the scene's hot channel (game::hot), in the
//! plaza possibly another player's.

use prost::Message;

use super::world::{ChannelKey, Join, Member};
use super::{
    Ctx, Game, HandlerResult, Refused, areas, challenge, character, chat, chests, explore, fallen,
    fireworks, furniture, gates, hot, likes, music, puzzles, quests, refuse, temp_pack, vehicles,
    visits, weather,
};
use crate::ensure;
use crate::gamedata::spawns::Spot;
use crate::gamedata::{GameData, PLAZA, TUTORIAL};
use crate::log;
use crate::log::unix_ms;
use crate::proto::Status;
use crate::proto::pb::{self, SceneActionType, area_data::AreaState};
use crate::store::{self, SceneRow, System, Vec3};

/// The game clock: (48 x unix seconds) mod 86400: 48 game seconds a real second, a game day
/// every 30 real minutes, the same for everyone (TOD_UPDATE every 61 s moves it +2928).
const GAME_SECONDS_PER_SECOND: i64 = 48;

/// Seconds on the game clock at unix time `now_s`.
pub fn game_seconds(now_s: i64) -> i64 {
    now_s * GAME_SECONDS_PER_SECOND
}

pub fn tod_time() -> u32 {
    (unix_ms() * GAME_SECONDS_PER_SECOND / 1000).rem_euclid(86_400) as u32
}

/// Whether it is day at these seconds on the game clock: from 6:00 to 17:59, as the client
/// counts it.
pub fn is_day(tod_time: u32) -> bool {
    (6..18).contains(&(tod_time / 3600))
}

pub fn tod_notice() -> pb::ServerSceneSyncDataNotice {
    pb::ServerSceneSyncDataNotice {
        status: Status::Ok as i32,
        data: vec![pb::ServerSceneSyncData {
            server_data: vec![pb::SceneServerData {
                action_type: SceneActionType::TodUpdate as i32,
                tod_time: tod_time(),
                ..Default::default()
            }],
            ..Default::default()
        }],
    }
}

/// A protocol Vector3 as a tuple; None when unset or all zero.
pub fn vec(v: &Option<pb::Vector3>) -> Option<Vec3> {
    v.as_ref()
        .filter(|v| v.x != 0 || v.y != 0 || v.z != 0)
        .map(|v| (v.x, v.y, v.z))
}

// --- channels -------------------------------------------------------------------------------

pub fn channel_label(ctx: &Ctx, channel_id: u32) -> u32 {
    if channel_id == ctx.player.id() {
        return ctx.player.row.label;
    }
    ctx.world.known(channel_id).map_or(channel_id, |k| k.label)
}

/// Whether the stage scene (the game's SpecialSceneID) is open now.
pub fn stage_open(ctx: &Ctx) -> bool {
    ctx.world.settings.stage_always_open
        || ctx
            .world
            .rules
            .stage_open(unix_ms() / 1000, ctx.shared.settings.time_zone.into())
}

/// Whether the player may go into a scene now: the stage in its opening hours, a field once its
/// quest opens it.
fn open(ctx: &Ctx, scene_id: u32) -> bool {
    if scene_id == ctx.world.rules.stage_scene {
        stage_open(ctx)
    } else {
        gates::field_open(ctx.player, ctx.data(), scene_id)
    }
}

#[track_caller]
fn full(scene_id: u32, channel: u32) -> Refused {
    Refused::new(
        Status::SceneChannelIsFull,
        format!("channel {channel} of scene {scene_id} is full"),
    )
}

/// Counter: the player's "Auto-Join Popular Channel" setting (the settings screen, through
/// GenericGameAReq 8 / 9). On (POPULAR), a scene change that names no channel goes to the
/// scene's hot channel (game::hot), the plaza's too, and so does a login (login_location); off
/// (OWN), to the player's own channel. The values
/// are the client's: its toggle shows on only for 0 (UI_Setting_ViewCtrl.UpdateGameData:
/// Toggle.Set(value == 0)) and stores the flip as `isOn ^ 1` (OnSetChannel). Off until
/// changed.
pub const PREFER_CHANNEL: &str = "prefer_channel";
pub const POPULAR: i64 = 0;
pub const OWN: i64 = 1;

/// The player's setting (POPULAR or OWN).
pub fn channel_setting(ctx: &Ctx) -> i64 {
    ctx.player.counter_or(PREFER_CHANNEL, OWN)
}

pub fn prefers_popular(ctx: &Ctx) -> bool {
    channel_setting(ctx) == POPULAR
}

/// The story whose end opens channel switching: 1000002, "First Steps" (初入空间, quest group
/// 100021). SCENE_PUBLIC_CHANNEL_NOT_UNLOCK's text: "Channel switching unlocked after
/// completing the First Entry into the Field quest".
pub const SWITCHING_STORY: u32 = 1000002;

/// Choosing a channel (a number, a player's UID, the Hot Channel button) is open once the
/// player has finished SWITCHING_STORY; a teleport is not a switch.
fn may_switch(ctx: &Ctx) -> Result<(), Refused> {
    if quests::story_done(ctx.player, ctx.data(), SWITCHING_STORY) {
        return Ok(());
    }
    refuse(
        Status::ScenePublicChannelNotUnlock,
        "channel switching opens with the story First Steps",
    )
}

/// The channel to put a player in for `scene_id` and a requested channel label, by the game's
/// rules: matchmaking fills a channel to 30 (the stage 100), a channel picked by number takes
/// players while it has fewer than 50 (120), another player's channel while it has fewer than
/// 70 (150). No label: the channel window's Hot Channel button names the scene the player is in
/// and where they stand (`pos`) and goes to its hot channel (game::hot); any other scene change
/// (a teleport, back from a field or a dungeon, going home from another player's plaza) goes
/// there too while the player's setting is on (prefers_popular), else to their own channel.
/// Choosing a channel waits for may_switch. A hot plaza of another player is entered as a
/// visit (change_scene_channel).
pub fn pick_channel(
    ctx: &Ctx,
    scene_id: u32,
    label: u32,
    pos: Option<Vec3>,
) -> Result<u32, Refused> {
    let (me, w) = (ctx.player.id(), &*ctx.world);
    if label == ctx.player.row.label {
        return Ok(me);
    }
    if label == 0 {
        let button = pos.is_some() && w.location(me).is_some_and(|(s, _)| s == scene_id);
        if button {
            may_switch(ctx)?;
        } else if !prefers_popular(ctx) {
            return Ok(me);
        }
        return hot::channel(w, me, scene_id, unix_ms(), |_| true).ok_or_else(|| full(scene_id, 0));
    }
    may_switch(ctx)?;
    if w.is_public(label) {
        if !w.has_room(me, (scene_id, label), Join::Number) {
            return Err(full(scene_id, label));
        }
        return Ok(label);
    }
    // A number above the public channels (MaxPublicChannelId) is a player's UID, whatever its size.
    match w.by_label(label) {
        Some(k) => {
            if !w.has_room(me, (scene_id, k.player_id), Join::Follow) {
                return Err(full(scene_id, label));
            }
            Ok(k.player_id)
        }
        _ => refuse(Status::SceneChannelNotExist, format!("no channel {label}")),
    }
}

/// How long after leaving a player still logs back in where they left (at the spot they left);
/// later, they log in in their own plaza.
pub const RESUME_SECS: i64 = 10 * 60;
/// Counter: when the player's last session ended (unix seconds).
pub const LAST_LOGOUT: &str = "last_logout";

/// Where a player logs in: a player in the tutorial field stays there (they have not finished
/// it); others in the plaza, unless they left less than RESUME_SECS ago: its hot channel while
/// Auto-Join Popular Channel is on (a plaza of another player only when it is at hand,
/// plaza_at_hand), else their own; back sooner, where they left, except that a full public
/// channel becomes one with room, a closed stage or a shut field the plaza, and another
/// player's channel a public one (their plaza: their own).
pub fn login_location(ctx: &Ctx) -> (u32, u32) {
    let (scene_id, channel) = (ctx.player.row.scene_id, ctx.player.row.channel_id);
    let (me, w) = (ctx.player.id(), &*ctx.world);
    let home = (PLAZA, me);
    if scene_id == TUTORIAL {
        return (scene_id, channel);
    }
    if !back_soon(ctx) {
        if !prefers_popular(ctx) {
            return home;
        }
        let at_hand = |owner| plaza_at_hand(ctx, owner);
        return hot::channel(w, me, PLAZA, unix_ms(), at_hand).map_or(home, |c| (PLAZA, c));
    }
    if scene_id == PLAZA {
        let public = w.is_public(channel) && w.has_room(me, (PLAZA, channel), Join::Number);
        return if public { (PLAZA, channel) } else { home };
    }
    if !open(ctx, scene_id) {
        return home;
    }
    if channel == me || w.is_public(channel) && w.has_room(me, (scene_id, channel), Join::Number) {
        return (scene_id, channel);
    }
    w.open_channel(me, scene_id).map_or(home, |c| (scene_id, c))
}

/// Whether `owner`'s plaza can be shown without reading the database: the player's own, an
/// online owner's, or the copy its channel keeps of an offline owner's.
fn plaza_at_hand(ctx: &Ctx, owner: u32) -> bool {
    owner == ctx.player.id()
        || ctx.others.contains_key(&owner)
        || ctx.world.plaza_copy((PLAZA, owner)).is_some()
}

/// Another player's plaza for a player put in its channel without asking for it (a login into
/// a hot plaza): from its online owner, else from the copy its channel keeps. None in the
/// player's own plaza, a public channel or any other scene.
pub fn plaza_in(ctx: &Ctx, scene_id: u32, channel_id: u32) -> Option<pb::SceneData> {
    if scene_id != PLAZA || channel_id == ctx.player.id() || ctx.world.is_public(channel_id) {
        return None;
    }
    match ctx.others.get(&channel_id) {
        Some(owner) => owner.scene(PLAZA).and_then(plaza_of),
        None => decoded(ctx.world.plaza_copy((PLAZA, channel_id))?),
    }
}

fn plaza_of(row: &SceneRow) -> Option<pb::SceneData> {
    decoded(&row.data)
}

fn decoded(data: &[u8]) -> Option<pb::SceneData> {
    pb::SceneData::decode(data).ok()
}

/// A visit to another player's plaza counts (game::visits): `plaza` is theirs as shown, whose
/// stored count the channel starts from.
pub fn count_visit(ctx: &mut Ctx, scene_id: u32, channel_id: u32, plaza: Option<&pb::SceneData>) {
    if scene_id == PLAZA && channel_id != ctx.player.id() && ctx.world.known(channel_id).is_some() {
        let stored =
            (plaza.and_then(|d| d.scene_garden_data.as_ref())).map_or(0, |g| g.access_player_num);
        visits::count(ctx, channel_id, stored);
    }
}

/// Whether the player's last session ended less than RESUME_SECS ago.
pub fn back_soon(ctx: &Ctx) -> bool {
    unix_ms() / 1000 - ctx.player.counter(LAST_LOGOUT) < RESUME_SECS
}

// --- scene state ----------------------------------------------------------------------------

/// A scene's starting state from config: no area open (an area is listed once the player logs in
/// at its terminal, AreaUnlockReq); its chests, closed.
pub fn config_scene(data: &GameData, scene_id: u32) -> pb::SceneData {
    pb::SceneData {
        scene_id,
        treasure_boxes: config_chests(data, scene_id),
        ..Default::default()
    }
}

fn config_chests(data: &GameData, scene_id: u32) -> Vec<pb::TreasureBoxData> {
    data.chests
        .of_scene(scene_id)
        .iter()
        .map(|c| pb::TreasureBoxData {
            index: c.index,
            box_id: c.box_id,
            r#type: c.kind,
            state: pb::TreasureBoxState::Close as i32,
            ..Default::default()
        })
        .collect()
}

/// A scene the player has never been in starts from config; one saved without chests (before
/// Bugfield knew a field's chests) gets them, closed.
pub fn ensure_scene(ctx: &mut Ctx, scene_id: u32) {
    match ctx.player.scene(scene_id) {
        None => create_scene(ctx, scene_id),
        Some(row) => {
            let mut d = pb::SceneData::decode(row.data.as_slice()).unwrap_or_default();
            if !d.treasure_boxes.is_empty() {
                return;
            }
            d.treasure_boxes = config_chests(ctx.data(), scene_id);
            if d.treasure_boxes.is_empty() {
                return;
            }
            log!(
                ctx.shared.log,
                "scene-chests-added",
                player = ctx.player.id(),
                scene = scene_id,
                chests = d.treasure_boxes.len()
            );
            let row = SceneRow {
                data: d.encode_to_vec(),
                ..row.clone()
            };
            ctx.player.put_scene(row, &mut ctx.uow);
        }
    }
}

fn create_scene(ctx: &mut Ctx, scene_id: u32) {
    let d = config_scene(ctx.data(), scene_id);
    log!(
        ctx.shared.log,
        "scene-created",
        player = ctx.player.id(),
        scene = scene_id,
        areas = d.areas.len(),
        chests = d.treasure_boxes.len()
    );
    let row = SceneRow {
        scene_id,
        process: 0,
        pos: None,
        rot: None,
        data: d.encode_to_vec(),
        source: "config".into(),
    };
    ctx.player.put_scene(row, &mut ctx.uow);
}

/// How the others in a scene see the player: name, avatar frame (on every card),
/// phone case, team (no position) and who of it is dead, the vehicle the leader has out, the pet
/// that follows them, the abyss title.
pub fn card(ctx: &Ctx) -> pb::ScenePlayer {
    let p = &*ctx.player;
    let mut team = character::scene_team(p, ctx.data(), &p.team(), None, None);
    fallen::mark(&ctx.session.fallen, &mut team);
    let mut card = pb::ScenePlayer {
        player_id: p.id(),
        player_name: p.row.name.clone(),
        avatar_frame: p.profile.appearance.map_or(0, |a| a.avatar_frame),
        phone_case: p.profile.phone_case,
        vehicle_item_id: vehicles::in_hand(ctx.data(), &team),
        abyss_rank: super::abyss::shown_title(ctx),
        team: Some(team),
        food_buff_ids: super::buffs::food_buff_ids(ctx),
        global_buff_ids: super::buffs::global_buff_ids(ctx),
        ..super::pets::shown(p)
    };
    music::on_card(&mut card, &p.instrument);
    card
}

/// The player as a world member, standing where the session last saw them in `scene_id`.
fn member(ctx: &Ctx) -> Member {
    Member::new(
        ctx.session.outbox.clone(),
        card(ctx),
        ctx.session.pos,
        ctx.session.rot,
    )
}

/// The scene's state for this player and the others they are shown. In the plaza the garden and
/// placed characters are the channel owner's (none in a public channel); who sits where is the
/// channel's; progress is always the player's own.
pub fn scene_data_notice(
    ctx: &mut Ctx,
    scene_id: u32,
    channel_id: u32,
    plaza: Option<pb::SceneData>,
    others: Vec<pb::ScenePlayer>,
) -> pb::SceneDataNotice {
    ensure_scene(ctx, scene_id);
    let me = member(ctx).placed_card();
    let mine = ctx.player.scene(scene_id).expect("ensured");
    let mut data = pb::SceneData::decode(mine.data.as_slice()).unwrap_or_default();
    // A plaza shows its owner's garden, placed characters and room decor: the player's own only
    // in their own channel; another player's channel theirs, a public channel none (an empty
    // garden).
    if scene_id == PLAZA && channel_id != ctx.player.id() {
        let owner = plaza.unwrap_or_default();
        data.scene_garden_data = Some(owner.scene_garden_data.unwrap_or_default());
        data.placed_characters = owner.placed_characters;
        data.room_decor_list = owner.room_decor_list;
    }
    // A player's plaza is named after its owner (gardenName, own plaza too) and shows its
    // likes (game::likes).
    if scene_id == PLAZA
        && let Some(owner) = ctx.world.known(channel_id)
        && let Some(g) = data.scene_garden_data.as_mut()
    {
        g.garden_name = owner.name.clone();
        likes::show(ctx, channel_id, g);
        visits::show(ctx, channel_id, g);
    }
    let key = (scene_id, channel_id);
    if scene_id == PLAZA {
        let seats = data
            .placed_characters
            .iter()
            .map(|c| (c.furniture_id, c.seat_id));
        ctx.world.set_placed(key, seats);
        let furniture = (data.scene_garden_data.iter())
            .flat_map(|g| g.garden_furniture_info_map.values())
            .map(|f| (f.furniture_id, f.into()));
        ctx.world.set_furniture(key, furniture);
        furniture::show(ctx, key, data.scene_garden_data.get_or_insert_default());
    }
    list_dungeons(ctx, scene_id, &mut data.dungeons);
    data.chair_info_list = ctx.world.chairs(key);
    data.vehicle_info_list = ctx.world.vehicles(key);
    data.camp_fires = ctx.world.fires(key);
    // Open areas only: the client takes a terminal it is not told of as closed, and only then
    // asks on approach (AreaCloseReq) for its arrival line.
    data.areas
        .retain(|a| a.area_state == AreaState::Unlock as i32);
    for a in &mut data.areas {
        areas::dress(ctx.data(), a);
    }
    data.scene_id = scene_id;
    data.channel_id = channel_id;
    data.channel_label = channel_label(ctx, channel_id);
    ctx.shared
        .data
        .collection_levels
        .dress(scene_id, &mut data.collections);
    data.tod_time = tod_time();
    data.weather_type = weather::of_scene(&ctx.world.settings, scene_id, unix_ms() / 1000) as i32;
    data.fireworks_info = (scene_id == PLAZA)
        .then(|| fireworks::going_on(ctx.data(), &ctx.world.settings, unix_ms() / 1000))
        .flatten();
    chests::refresh(&mut data, unix_ms());
    quests::show_flags(ctx.player, ctx.data(), scene_id, &mut data.flag_ids);
    data.challenges = challenge::scene_list(ctx.player);
    data.riddles = puzzles::scene_list(ctx.player);
    data.m_p_beacons = super::game_hall::beacons_in(ctx, scene_id, channel_id);
    data.players = std::iter::once(me).chain(others).collect();
    pb::SceneDataNotice {
        status: Status::Ok as i32,
        data: Some(data),
    }
}

/// The map's dungeons as the player's own records have them: the client takes which stages are
/// cleared, and so which ones are open, from here alone each time a map is entered. One only
/// seen (an id without a record) stays listed.
fn list_dungeons(ctx: &Ctx, scene_id: u32, listed: &mut Vec<pb::DungeonData>) {
    let here =
        |id: &u32| (ctx.data().dungeons.get(id)).is_some_and(|d| d.world_id == Some(scene_id));
    listed.retain(|d| !ctx.player.dungeons.contains_key(&d.dungeon_id));
    listed.extend(
        (ctx.player.dungeons.iter())
            .filter(|(id, _)| here(id))
            .map(|(_, d)| d.clone()),
    );
    listed.sort_unstable_by_key(|d| d.dungeon_id);
}

/// Put the player into a scene channel of the world; returns the others they are shown.
pub fn join_world(ctx: &mut Ctx, scene_id: u32, channel_id: u32) -> Vec<pb::ScenePlayer> {
    ensure_scene(ctx, scene_id);
    let me = member(ctx);
    ctx.world.join(ctx.player.id(), (scene_id, channel_id), me)
}

// --- being seen -----------------------------------------------------------------------------

/// One team character as others see it, with only the fields `fill` copies, in its team slot
/// (char1..3, as the UPDATE_* notices carry it); None if the character is not in the team.
pub fn team_slot(
    ctx: &Ctx,
    char_id: u32,
    fill: impl FnOnce(&pb::SceneCharacter, &mut pb::SceneCharacter),
) -> Option<pb::SceneTeam> {
    let slot = ctx.player.team().iter().position(|c| *c == char_id)?;
    let full = character::scene_team(ctx.player, ctx.data(), &[char_id], None, None).char1?;
    let mut sc = pb::SceneCharacter {
        char_id,
        ..Default::default()
    };
    fill(&full, &mut sc);
    let mut t = pb::SceneTeam::default();
    match slot {
        0 => t.char1 = Some(sc),
        1 => t.char2 = Some(sc),
        _ => t.char3 = Some(sc),
    }
    Some(t)
}

/// Tell the player and everyone who sees them how their look changed (UPDATE_TEAM,
/// UPDATE_FASHION, UPDATE_EQUIP...), and keep the new look for later arrivals.
pub fn announce(ctx: &mut Ctx, t: SceneActionType, team: Option<pb::SceneTeam>) {
    match team {
        Some(mut team) => {
            fallen::mark(&ctx.session.fallen, &mut team);
            let changed = pb::ScenePlayer {
                vehicle_item_id: vehicles::in_hand(ctx.data(), &team),
                team: Some(team),
                ..Default::default()
            };
            announce_change(ctx, t, changed);
        }
        None => {
            let card = card(ctx);
            ctx.world.update(ctx.player.id(), card, vec![]);
        }
    }
}

/// As `announce`, with the changed part of the card (only those fields set).
pub fn announce_change(ctx: &mut Ctx, t: SceneActionType, changed: pb::ScenePlayer) {
    let card = card(ctx);
    let change = pb::SceneServerData {
        action_type: t as i32,
        player: Some(changed),
        ..Default::default()
    };
    ctx.world.update(ctx.player.id(), card, vec![change]);
}

// --- positions ------------------------------------------------------------------------------

/// Keep where the player stands in the scene they are in (not in a dungeon: the dungeon
/// remembers the spot it was entered from).
pub fn save_position(ctx: &mut Ctx) {
    if ctx.session.dungeon_id != 0 {
        return;
    }
    if let Some(pos) = ctx.session.pos {
        let scene_id = ctx.player.row.scene_id;
        ctx.player.set_scene_position(
            scene_id,
            pos,
            ctx.session.rot.unwrap_or_default(),
            &mut ctx.uow,
        );
    }
}

/// Movement (about four records a second). No reply. Relayed by the world to everyone who sees
/// the player; the last position is kept in the session and saved when the player leaves the
/// scene or disconnects.
pub fn record(ctx: &mut Ctx, req: pb::PlayerSceneRecordReq, body: &[u8]) {
    if ctx.session.dungeon_id != 0 {
        return;
    }
    let at = req
        .data
        .as_ref()
        .and_then(super::world::sync::position)
        .map(|(p, r)| ((p.x, p.y, p.z), (r.x, r.y, r.z)));
    if let Some((p, r)) = at {
        ctx.session.pos = Some(p);
        ctx.session.rot = Some(r);
    }
    if let Some(records) = super::world::sync::records(body) {
        ctx.world.record(ctx.player.id(), &records, at);
    }
    if let Some((p, _)) = at {
        super::game_hall::moved(ctx, p);
        super::watch_step::moved(ctx, p);
    }
}

// --- entering -------------------------------------------------------------------------------

pub struct Entry {
    pub scene_id: u32,
    pub channel_id: u32,
    /// Where to stand; else at the scene's spawn point.
    pub pos: Option<Vec3>,
    pub rot: Option<Vec3>,
    /// ChangeSceneChannelRsp is the reply to the request (else a notice, as after a dungeon).
    pub reply: bool,
    /// Another player's plaza (their garden and placed characters), when visiting it.
    pub plaza: Option<pb::SceneData>,
}

pub fn enter(ctx: &mut Ctx, e: Entry) {
    ctx.session.moved_on();
    ctx.session.fallen.clear();
    super::game_hall::leaving(ctx, e.scene_id, e.channel_id);
    save_position(ctx);
    let first = ctx.player.scene(e.scene_id).is_none();
    ensure_scene(ctx, e.scene_id);
    ctx.player
        .set_location(e.scene_id, e.channel_id, &mut ctx.uow);
    let source = ctx
        .player
        .scene(e.scene_id)
        .expect("ensured")
        .source
        .clone();
    // The spot asked for (a teleport point, a dungeon's entry spot), else the scene's spawn
    // point (on a first entry, its first arrival: the plaza after the tutorial). It is never where
    // the player last left the scene. It goes out as their team.char1 Pos/Rot (a client told
    // nothing stands at a default spot of its own instead).
    let spot = e
        .pos
        .map(|p| (p, e.rot.unwrap_or_default()))
        .or_else(|| ctx.data().scene_spawn(e.scene_id, first));
    (ctx.session.pos, ctx.session.rot) = (spot.map(|s| s.0), spot.map(|s| s.1));
    if let Some((pos, rot)) = spot {
        ctx.player
            .set_scene_position(e.scene_id, pos, rot, &mut ctx.uow);
    }
    let rsp = pb::ChangeSceneChannelRsp {
        status: Status::Ok as i32,
        scene_id: e.scene_id,
        channel_id: e.channel_id,
        ..Default::default()
    };
    // Back in the plaza: the exploration bag home first (its notices come before the reply).
    if e.scene_id == PLAZA
        && let Err(r) = temp_pack::home(ctx)
    {
        log!(
            ctx.shared.log,
            "temp-pack-home-failed",
            player = ctx.player.id(),
            status = r.status.as_str_name(),
            why = r.why,
            at = r.place()
        );
    }
    if e.reply {
        ctx.reply(&rsp);
    } else {
        ctx.notify(&rsp);
    }
    let others = join_world(ctx, e.scene_id, e.channel_id);
    let shown = others.len();
    count_visit(ctx, e.scene_id, e.channel_id, e.plaza.as_ref());
    let notice = scene_data_notice(ctx, e.scene_id, e.channel_id, e.plaza, others);
    let me = notice
        .data
        .as_ref()
        .and_then(|d| d.players.first().cloned());
    ctx.notify(&notice);
    let near = ctx.world.chat.channel((e.scene_id, e.channel_id));
    ctx.notify(&chat::record(pb::ChatChannelType::ChatChannelDefault, near));
    ctx.notify(&pb::ServerSceneSyncDataNotice {
        status: Status::Ok as i32,
        data: vec![pb::ServerSceneSyncData {
            player_id: ctx.player.id(),
            server_data: vec![pb::SceneServerData {
                action_type: SceneActionType::Enter as i32,
                player: me,
                ..Default::default()
            }],
        }],
    });
    quests::on(ctx, quests::Event::Scene(e.scene_id));
    log!(
        ctx.shared.log,
        "scene-enter",
        player = ctx.player.id(),
        scene = e.scene_id,
        channel = e.channel_id,
        source = source,
        pos = ctx.session.pos,
        shown = shown,
        population = ctx.world.population((e.scene_id, e.channel_id))
    );
}

/// Where teleporting to the player with UID `label` (ChangeSceneChannelReq target_player_label,
/// the friend list's teleport) takes the player: the channel they are in, beside them on a
/// field or an event map that is open to them; into a plaza as its lock allows
/// (change_scene_channel). Offline or in a dungeon (Aberrant and Sequence Fields, event
/// instances: out of every channel): CANT_JOIN_PLAYER_CURRENT_SCENE_CHANNEL.
fn follow(ctx: &Ctx, label: u32) -> Result<(ChannelKey, Option<Spot>), Refused> {
    let Some(k) = ctx.world.by_label(label) else {
        return refuse(
            Status::PlayerNotFound,
            format!("no player with UID {label}"),
        );
    };
    let them = k.player_id;
    let Some((scene, channel)) =
        (ctx.world.location(them)).filter(|&(s, _)| ctx.data().enterable(s))
    else {
        return refuse(
            Status::CantJoinPlayerCurrentSceneChannel,
            format!("player {them} is offline or in a dungeon"),
        );
    };
    if scene == PLAZA {
        return Ok(((scene, channel), None));
    }
    ensure!(
        open(ctx, scene),
        Status::SceneNotUnlock,
        "scene {scene}, where player {them} is, is not open"
    );
    if !ctx
        .world
        .has_room(ctx.player.id(), (scene, channel), Join::Follow)
    {
        return Err(full(scene, channel));
    }
    let beside = (ctx.world.member(them)).and_then(|m| Some((m.pos?, m.rot.unwrap_or_default())));
    Ok(((scene, channel), beside))
}

pub fn change_scene_channel(ctx: &mut Ctx, req: pb::ChangeSceneChannelReq) -> HandlerResult {
    let (mut pos, mut rot) = (vec(&req.pos), vec(&req.rot));
    let (scene_id, channel_id) = if req.target_player_label != 0 {
        let (key, beside) = follow(ctx, req.target_player_label)?;
        if let Some((p, r)) = beside {
            (pos, rot) = (Some(p), Some(r));
        }
        key
    } else {
        let scene_id = if req.scene_id != 0 {
            req.scene_id
        } else {
            ctx.player.row.scene_id
        };
        if !ctx.data().enterable(scene_id) {
            return refuse(
                Status::CfgNotFound,
                format!("scene {scene_id} cannot be entered"),
            );
        }
        ensure!(
            open(ctx, scene_id),
            Status::SceneNotUnlock,
            "scene {scene_id} is not open"
        );
        (
            scene_id,
            pick_channel(ctx, scene_id, req.channel_label, pos)?,
        )
    };
    let owner = channel_id;
    // The channel switcher: another channel of the field the player is in.
    let row = &ctx.player.row;
    let switched = req.target_player_label == 0
        && scene_id == row.scene_id
        && scene_id != PLAZA
        && channel_id != row.channel_id;
    let entry = move |plaza| Entry {
        scene_id,
        channel_id,
        pos,
        rot,
        reply: true,
        plaza,
    };
    if scene_id != PLAZA || owner == ctx.player.id() || ctx.world.known(owner).is_none() {
        enter(ctx, entry(None));
        if switched {
            quests::on(ctx, quests::Event::ChannelSwitched);
        }
        return Ok(());
    }
    // Another player's plaza (and its lock, game::visits): from memory if they are online, else
    // the copy its channel keeps of it, else the database (then kept for the next visitors).
    let key = (PLAZA, owner);
    let password = req.password;
    if let Some(other) = ctx.others.get(&owner) {
        let plaza = other.scene(PLAZA).and_then(plaza_of);
        let info: pb::GardenBaseInfo = other.record(System::Gardens, 0, 0).unwrap_or_default();
        visits::admit(ctx, owner, &info, &password)?;
        enter(ctx, entry(plaza));
        ctx.world.set_plaza_lock(key, info);
        return Ok(());
    }
    if let (Some(copy), Some(info)) = (ctx.world.plaza_copy(key), ctx.world.plaza_lock(key)) {
        let (plaza, info) = (decoded(copy), info.clone());
        visits::admit(ctx, owner, &info, &password)?;
        enter(ctx, entry(plaza));
        return Ok(());
    }
    let (handle, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    let moves = ctx.session.moves;
    let read = move |db: &mut store::Db| {
        let row = db.scene_row(owner, PLAZA)?;
        let info = db.record(owner, System::Gardens, 0, 0)?;
        Ok((row, info))
    };
    ctx.defer(
        async move { handle.call(read).await },
        move |game: &mut Game, read| {
            let (row, info) = read.unwrap_or_default();
            let plaza = row.as_ref().and_then(plaza_of);
            let copy = row.map(|r| r.data);
            let info = (info.as_deref())
                .and_then(|b| pb::GardenBaseInfo::decode(b).ok())
                .unwrap_or_default();
            game.with_ctx(sid, pkt, |ctx| {
                // A newer scene change or dungeon entry was answered while this one waited.
                if ctx.session.moves != moves {
                    log!(
                        ctx.shared.log,
                        "scene-change-overtaken",
                        player = ctx.player.id(),
                        plaza = owner
                    );
                    return;
                }
                match visits::admit(ctx, owner, &info, &password) {
                    Ok(()) => {
                        enter(ctx, entry(plaza));
                        ctx.world.set_plaza_lock(key, info);
                        // An owner who logged in meanwhile shows their plaza from their own state.
                        if !ctx.others.contains_key(&owner)
                            && let Some(copy) = copy
                        {
                            ctx.world.keep_plaza_copy(key, copy);
                        }
                    }
                    Err(r) => ctx.refused("ChangeSceneChannelReq", r, |status| {
                        pb::ChangeSceneChannelRsp {
                            status,
                            ..Default::default()
                        }
                    }),
                }
            });
        },
    );
    Ok(())
}

/// Every scene's exploration count (game::explore), as the client asks for it at login.
pub fn scene_process_list(ctx: &mut Ctx, _req: pb::SceneProcessListReq) -> HandlerResult {
    let data = ctx.shared.data.clone();
    let mut ids: Vec<u32> = ctx.player.scenes.keys().copied().collect();
    ids.sort_unstable();
    let list = ids
        .into_iter()
        .map(|scene_id| pb::SceneProcess {
            scene_id,
            process: explore::done(&data, ctx.player, scene_id),
        })
        .filter(|s| s.process != 0)
        .collect();
    ctx.reply(&pb::SceneProcessListRsp {
        status: Status::Ok as i32,
        scene_process_list: list,
    });
    Ok(())
}

/// Change what the player keeps of a scene (its SceneData: missions, chests, ...) and save it.
/// When that raises the scene's exploration count (game::explore), the count is kept and quests
/// counting it move.
pub fn update_data(ctx: &mut Ctx, scene_id: u32, f: impl FnOnce(&mut pb::SceneData)) {
    ensure_scene(ctx, scene_id);
    let mut row = ctx.player.scene(scene_id).expect("ensured").clone();
    let mut data = pb::SceneData::decode(row.data.as_slice()).unwrap_or_default();
    f(&mut data);
    let times = challenge::best_times(ctx.player);
    let puzzles = puzzles::won(ctx.player);
    let now = explore::process(ctx.data(), scene_id, &data, &times, &puzzles);
    let more = now > row.process;
    if more {
        row.process = now;
    }
    row.data = data.encode_to_vec();
    ctx.player.put_scene(row, &mut ctx.uow);
    if more {
        quests::on(ctx, quests::Event::Explored(scene_id));
    }
}
