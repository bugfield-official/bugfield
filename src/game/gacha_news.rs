//! What an SSR pull tells others (game::gacha calls `pulled` after its reply).
//!
//!   - every SSR, Salvager or Footage, is announced to every player online: SystemNotice
//!     {noticeId 1 (Salvager) / 2 (Footage), param [puller's name, item id], the puller's scene
//!     and channel}, one per SSR item of the pull; the client writes it into chat
//!     (ChatSystem.PBChatInfoToMessageData: Text_Chat_Gacha_SSRCard / SSRPoster).
//!   - an SSR Salvager (not Footage) spreads luck to the players in the puller's scene and
//!     channel within Player_GachaRate_Up's radius (25 m), not to the puller: each is shown the
//!     puller's glow (SceneInterActionPlayStatusNotice {80001, value3 = puller}, Immediately,
//!     from the puller: the client's "You're bathing in {0}'s blessed luck!") and given the buff
//!     (1000, "Supreme Luck Buff", 900 s; game::buffs::give_global). Another SSR while it lasts
//!     starts it over from that moment; no cooldown.
//!
//! Each buffed player's ADD_GOLBAL_BUFF goes out on its own (game::buffs). The puller's own
//! "aura of luck" line is the client's (UI_Gacha_ViewCtrl).

use super::{Ctx, buffs, others, world};
use crate::gamedata::GameData;
use crate::gamedata::gacha::Luck;
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, InterActionPushType};
use crate::store::System;

/// SystemNotice noticeId: an SSR Salvager pulled.
const SSR_SALVAGER: u32 = 1;
/// SystemNotice noticeId: an SSR Footage pulled.
const SSR_FOOTAGE: u32 = 2;
/// The puller's glow on the players their luck reaches.
const LUCK_GLOW: u32 = 80001;
const SSR: u32 = 4;

/// After a pull: its SSR items (`items`: what it gave, in order) announced, and luck spread for
/// an SSR Salvager.
pub fn pulled(ctx: &mut Ctx, items: &[u32]) {
    let data = ctx.shared.data.clone();
    let ssr: Vec<(u32, u32)> = (items.iter())
        .filter_map(|&id| Some((notice_id(&data, id)?, id)))
        .collect();
    for &(notice_id, item) in &ssr {
        announce(ctx, notice_id, item);
    }
    if let Some(luck) = data.gacha.luck
        && ssr.iter().any(|(n, _)| *n == SSR_SALVAGER)
    {
        spread(ctx, luck);
    }
}

/// The SystemNotice an item pulled is announced with: SSR Salvagers 1, SSR Footage 2, others
/// none.
pub fn notice_id(data: &GameData, item: u32) -> Option<u32> {
    if data.items.quality(item) < SSR {
        return None;
    }
    match Tag::try_from(data.items.tag(item)?) {
        Ok(Tag::Card) => Some(SSR_SALVAGER),
        Ok(Tag::Poster) => Some(SSR_FOOTAGE),
        _ => None,
    }
}

/// SystemNotice to every player online.
fn announce(ctx: &Ctx, notice_id: u32, item: u32) {
    let notice = pb::SystemNotice {
        status: Status::Ok as i32,
        notice: Some(pb::SystemNoticeData {
            notice_id,
            param: vec![ctx.player.row.name.clone(), item.to_string()],
            scene_id: ctx.player.row.scene_id,
            channel_id: ctx.player.row.channel_id,
        }),
    };
    ctx.defer(async {}, move |game, ()| {
        game.tell_online(&notice);
    });
}

/// The puller's luck to the players near them.
fn spread(ctx: &mut Ctx, luck: Luck) {
    let me = ctx.player.id();
    let near = nearby(ctx, luck.reach);
    for &other in &near {
        let glow = pb::SceneInterActionPlayStatusNotice {
            status: Status::Ok as i32,
            action_status: Some(pb::ScenePlayerActionStatus {
                id: LUCK_GLOW,
                value3: i64::from(me),
                ..Default::default()
            }),
            push_type: InterActionPushType::Immediately as i32,
            player_id: me,
        };
        let online = move |ctx: &mut Ctx| {
            ctx.notify(&glow);
            buffs::give_global(ctx, luck.buff, crate::log::unix_now() + luck.seconds);
        };
        // Left meanwhile: the buff waits in the database, its time running.
        let offline = move |db: &mut crate::store::Db| {
            let buff = pb::Buff {
                buff_id: luck.buff,
                end_time: crate::log::unix_now() + luck.seconds,
            };
            let kind = pb::player_buff::BuffSystemType::Global as i64;
            let body = prost::Message::encode_to_vec(&buff);
            db.put_record(other, System::Buffs, kind, luck.buff.into(), &body)
        };
        others::once(ctx, other, "gacha-luck", online, offline);
    }
    log!(
        ctx.shared.log,
        "gacha-luck",
        player = me,
        to = near,
        buff = luck.buff
    );
}

/// The other players in the player's channel within `reach` (cm) of them.
fn nearby(ctx: &Ctx, reach: i64) -> Vec<u32> {
    let me = ctx.player.id();
    let Some(here) = ctx.world.member(me).and_then(|m| m.pos) else {
        return vec![];
    };
    let Some(key) = ctx.world.location(me) else {
        return vec![];
    };
    let mut near: Vec<u32> = (ctx.world.members(key))
        .filter(|id| *id != me)
        .filter(|id| {
            (ctx.world.member(*id))
                .and_then(|m| m.pos)
                .is_some_and(|p| world::within(p, here, reach))
        })
        .collect();
    near.sort_unstable();
    near
}
