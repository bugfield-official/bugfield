//! The game's generic requests: one message type carrying several small requests, told apart
//! by generic_msg_id (GenericMsgId: 4 WeatherForecast, 5 PaymentAddDyeScheme, 7
//! ResetDyeParameter, 8 / 9 Get / SetPlayerPreferChannelType, ...). Ids without a handler are
//! answered MODULE_CLOSE, and the refusal log names the message, the id and what it carried, so
//! a session shows which ones the client used.
//!
//!   GenericSceneAReq{3, [team, ready]} -> the leader's answer to their call-in (game_hall);
//!                         an empty one BAD_REQ
//!   GenericSceneBReq{4} -> the weather forecast (weather.rs)
//!   GenericGameAReq{8}  -> the "Auto-Join Popular Channel" setting (scene::PREFER_CHANNEL)
//!   GenericGameAReq{9, [setting]} -> changes it, answered with the new setting
//!   GenericGameAReq{5, [outfit]} / {7, [outfit]} -> buy a dye slot / new random-dye numbers (dye/)
//!   GenericGameAReq{2, [stage, times]} -> a resource stage's next run counts several times
//!                         (dungeon::multiply)
//!   GenericGameBReq{6}  -> the day's maps with pots and leaves (game::pots)
//!
//! CLIENT_SENDS lists every generic request the client's code sends (message and id) and
//! ANSWERED the ones answered here: `bugfield-server --generic` / `--routes` print them for the
//! dashboard, so one the client sends and the server does not answer shows as missing in its
//! system.

use std::collections::HashMap;

use super::{
    Ctx, HandlerResult, Refused, dungeon, dye, game_hall, periods, pots, refuse, scene, weather,
};
use crate::gamedata::PLAZA;
use crate::log::unix_now;
use crate::proto::pb::GenericMsgId as Id;
use crate::proto::{Status, pb};

/// GenericGameAReq: a resource stage's next run counts several times (game::dungeon::multiply).
pub const DUNGEON_MULTI: u32 = Id::DungeonMulti as u32;
const WEATHER_FORECAST: u32 = Id::WeatherForecast as u32;
const GET_PREFER_CHANNEL: u32 = Id::GetPlayerPreferChannelType as u32;
const SET_PREFER_CHANNEL: u32 = Id::SetPlayerPreferChannelType as u32;
const POT_MAPS: u32 = Id::EmotionMoonScene as u32;

/// The four generic request messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Message {
    SceneA,
    SceneB,
    GameA,
    GameB,
}

impl Message {
    pub const ALL: [Message; 4] = [Self::SceneA, Self::SceneB, Self::GameA, Self::GameB];

    pub const fn name(self) -> &'static str {
        match self {
            Self::SceneA => "GenericSceneAReq",
            Self::SceneB => "GenericSceneBReq",
            Self::GameA => "GenericGameAReq",
            Self::GameB => "GenericGameBReq",
        }
    }
}

/// A generic request: its message and its id.
pub type Kind = (Message, Id);

/// Every generic request the client sends: for GenericGameAReq, the callers of
/// INetworkHelper::ReqGeneric* in its code with the id each passes; for the others, which its
/// scripts send, what its sessions sent.
pub const CLIENT_SENDS: &[Kind] = &[
    (Message::SceneA, Id::MpBeaconPlayerReady),
    (Message::SceneB, Id::WeatherForecast),
    (Message::GameA, Id::DungeonMulti),
    (Message::GameA, Id::PaymentAddDyeScheme),
    (Message::GameA, Id::ResetDyeParameter),
    (Message::GameA, Id::GetPlayerPreferChannelType),
    (Message::GameA, Id::SetPlayerPreferChannelType),
    // At every login: the day's maps with pots and leaves.
    (Message::GameB, Id::EmotionMoonScene),
];

/// GenericMsgIds the client never sends: MpPlayRoomDurationNotice comes from the server.
pub const NEVER_SENT: &[Id] = &[Id::MpPlayRoomDurationNotice];

/// The generic requests answered here; any other is refused MODULE_CLOSE.
pub const ANSWERED: &[Kind] = &[
    (Message::SceneA, Id::MpBeaconPlayerReady),
    (Message::SceneB, Id::WeatherForecast),
    (Message::GameA, Id::DungeonMulti),
    (Message::GameA, Id::PaymentAddDyeScheme),
    (Message::GameA, Id::ResetDyeParameter),
    (Message::GameA, Id::GetPlayerPreferChannelType),
    (Message::GameA, Id::SetPlayerPreferChannelType),
    (Message::GameB, Id::EmotionMoonScene),
];

/// A generic request as the route lists name it: `GenericGameAReq/DungeonMulti`.
pub fn route((message, id): Kind) -> String {
    format!("{}/{id:?}", message.name())
}

pub fn scene_a(ctx: &mut Ctx, req: pb::GenericSceneAReq) -> HandlerResult {
    match req.generic_msg_id {
        game_hall::GENERIC_READY => game_hall::generic_ready(ctx, req),
        0 => refuse(Status::BadReq, "no generic_msg_id"),
        id => not_built("GenericSceneAReq", id, &req.params, &req.param_map),
    }
}

pub fn scene_b(ctx: &mut Ctx, req: pb::GenericSceneBReq) -> HandlerResult {
    let params = match req.generic_msg_id {
        WEATHER_FORECAST => {
            let scene_id = ctx
                .world
                .location(ctx.player.id())
                .map_or(PLAZA, |(scene, _)| scene);
            weather::forecast(&ctx.world.settings, scene_id, unix_now())
        }
        id => return not_built("GenericSceneBReq", id, &req.params, &req.param_map),
    };
    ctx.reply(&pb::GenericSceneBRsp {
        status: Status::Ok as i32,
        generic_msg_id: req.generic_msg_id,
        params,
        param_map: Default::default(),
    });
    Ok(())
}

/// GenericGameAReq's reply has no generic_msg_id: GET's is {params: [{1}]}, SET's gives the
/// setting back likewise. The dye ids (dye/) carry the outfit and are answered with the status
/// alone.
pub fn game_a(ctx: &mut Ctx, req: pb::GenericGameAReq) -> HandlerResult {
    let first = req.params.first().map(|p| p.int_value);
    let outfit = first.and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
    let params = match req.generic_msg_id {
        GET_PREFER_CHANNEL => vec![int(scene::channel_setting(ctx))],
        SET_PREFER_CHANNEL => vec![int(set_prefer_channel(ctx, first)?)],
        dye::BUY_SLOT => dye::buy_slot(ctx, outfit).map(|()| vec![])?,
        dye::NEW_PALETTE => dye::reset_palette(ctx, outfit).map(|()| vec![])?,
        DUNGEON_MULTI => dungeon::multiply(ctx, &req.params).map(|()| vec![])?,
        id => return not_built("GenericGameAReq", id, &req.params, &req.param_map),
    };
    ctx.reply(&pb::GenericGameARsp {
        status: Status::Ok as i32,
        params,
        ..Default::default()
    });
    Ok(())
}

fn int(int_value: i64) -> pb::CommonParam {
    pb::CommonParam {
        int_value,
        ..Default::default()
    }
}

fn set_prefer_channel(ctx: &mut Ctx, value: Option<i64>) -> Result<i64, Refused> {
    let Some(v @ (scene::OWN | scene::POPULAR)) = value else {
        return refuse(
            Status::BadReq,
            format!("channel setting {value:?} (0 or 1)"),
        );
    };
    ctx.player
        .set_counter(scene::PREFER_CHANNEL, v, &mut ctx.uow);
    Ok(v)
}

/// GenericGameBReq's reply has no generic_msg_id either.
pub fn game_b(ctx: &mut Ctx, req: pb::GenericGameBReq) -> HandlerResult {
    let params = match req.generic_msg_id {
        POT_MAPS => (pots::maps(periods::today(ctx)).iter())
            .map(|&map| int(map.into()))
            .collect(),
        id => return not_built("GenericGameBReq", id, &req.params, &req.param_map),
    };
    ctx.reply(&pb::GenericGameBRsp {
        status: Status::Ok as i32,
        params,
        ..Default::default()
    });
    Ok(())
}

/// An id without a handler: MODULE_CLOSE, naming what the request carried.
fn not_built<T>(
    message: &str,
    id: u32,
    params: &[pb::CommonParam],
    map: &HashMap<String, String>,
) -> Result<T, Refused> {
    refuse(
        Status::ModuleClose,
        format!("{message} {id} is not built; params {params:?}, map {map:?}"),
    )
}
