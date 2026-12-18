//! Instruments: holding one and playing tunes, alone or together.
//!
//!   ChangeMusicalItemReq{source, musical_item_instance_id}
//!     an instance -> holding that instrument: a crafted one from the bag (source Self: an
//!                    instrument item, gamedata::music, the player owns; the instance is the
//!                    item id) or a piece placed in the plaza the player is in (source
//!                    Furniture: the furniture instance, its item the instrument).  Reply
//!                    {source, instance, musical_item_id}.
//!                    Refused: not an instrument BAD_REQ; not crafted ITEM_NOT_ENOUGH; no such
//!                    furniture in the plaza FURNITURE_NOT_EXIST.
//!     none        -> putting it away (and stopping the tune); reply status only.
//!     Everyone shown the player gets UPDATE_MUSICAL_ITEM.
//!   PlayMusicNoteReq{music_note_id, join_player_id} -> PlayMusicNoteRsp{player, note,
//!     start_time} to the player and everyone shown them; note 0 stops (player only).
//!     A part (MusicNote) is played only by a player who has it (its bag item, from the tune
//!     gift bags) on an instrument of its kind.  Joining a player playing a part of the same
//!     tune starts at their start time, so the band plays in step on different instruments.
//! The scene card carries the instrument and the tune (ScenePlayer musical_item_*,
//! playing_music_note), so players arriving later see it. Memory only, like the position.

use super::{Ctx, HandlerResult, refuse, scene};
use crate::ensure;
use crate::log::unix_ms;
use crate::proto::Status;
use crate::proto::pb::{self, MusicalItemSource, SceneActionType};

/// What the player holds and plays now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Instrument {
    pub item_id: u32,
    /// Its kind (NewMusicCategory).
    pub kind: u32,
    pub source: i32,
    pub instance_id: i64,
    pub playing: Option<pb::PlayingMusicNote>,
}

/// The instrument fields of the scene card.
pub fn on_card(card: &mut pb::ScenePlayer, i: &Option<Instrument>) {
    if let Some(i) = i {
        card.musical_item_id = i.item_id;
        card.musical_item_source = i.source;
        card.musical_item_instance_id = i.instance_id;
        card.playing_music_note = i.playing;
    }
}

fn announce(ctx: &mut Ctx) {
    let mut changed = pb::ScenePlayer::default();
    on_card(&mut changed, &ctx.player.instrument);
    scene::announce_change(ctx, SceneActionType::UpdateMusicalItem, changed);
}

pub fn change_musical_item(ctx: &mut Ctx, req: pb::ChangeMusicalItemReq) -> HandlerResult {
    let instance_id = req.musical_item_instance_id;
    if instance_id == 0 {
        ctx.player.instrument = None;
        ctx.reply(&pb::ChangeMusicalItemRsp {
            status: Status::Ok as i32,
            ..Default::default()
        });
        announce(ctx);
        return Ok(());
    }
    let crafted = req.source == MusicalItemSource::Self_ as i32;
    let item_id = if crafted {
        u32::try_from(instance_id).unwrap_or(0)
    } else {
        let Some(id) = ctx.world.furniture_item(ctx.player.id(), instance_id) else {
            return refuse(
                Status::FurnitureNotExist,
                format!("no furniture {instance_id} in this plaza"),
            );
        };
        id
    };
    let Some(kind) = ctx.data().music.instrument(item_id) else {
        return refuse(Status::BadReq, format!("{item_id} is no instrument"));
    };
    ensure!(
        !crafted || ctx.player.count(item_id) > 0,
        Status::ItemNotEnough,
        "instrument {item_id} is not crafted"
    );
    ctx.player.instrument = Some(Instrument {
        item_id,
        kind,
        source: req.source,
        instance_id,
        playing: None,
    });
    ctx.reply(&pb::ChangeMusicalItemRsp {
        status: Status::Ok as i32,
        source: req.source,
        musical_item_instance_id: instance_id,
        musical_item_id: item_id,
    });
    announce(ctx);
    Ok(())
}

pub fn play_music_note(ctx: &mut Ctx, req: pb::PlayMusicNoteReq) -> HandlerResult {
    let me = ctx.player.id();
    let note = req.music_note_id;
    let Some(kind) = ctx.player.instrument.as_ref().map(|i| i.kind) else {
        return refuse(Status::BadReq, String::from("no instrument held"));
    };
    let playing = if note == 0 {
        None
    } else {
        let Some(part) = ctx.data().music.part(note) else {
            return refuse(Status::CfgNotFound, format!("no tune part {note}"));
        };
        ensure!(
            ctx.player.count(note) > 0,
            Status::ItemNotEnough,
            "tune part {note} is not unlocked"
        );
        ensure!(
            kind == part.category,
            Status::BadReq,
            "part {note} is for another kind of instrument"
        );
        let music = &ctx.data().music;
        let joined = ctx
            .others
            .get(&req.join_player_id)
            .and_then(|o| o.instrument.as_ref())
            .and_then(|i| i.playing.as_ref())
            .filter(|p| {
                music
                    .part(p.music_note_id)
                    .is_some_and(|q| q.tune == part.tune)
            })
            .map(|p| p.start_time);
        Some(pb::PlayingMusicNote {
            music_note_id: note,
            start_time: joined.unwrap_or_else(unix_ms),
        })
    };
    let start_time = playing.as_ref().map_or(0, |p| p.start_time);
    if let Some(held) = ctx.player.instrument.as_mut() {
        held.playing = playing;
    }
    let rsp = pb::PlayMusicNoteRsp {
        status: Status::Ok as i32,
        player_id: me,
        music_note_id: note,
        start_time,
    };
    ctx.reply(&rsp);
    for w in ctx.world.watchers(me) {
        ctx.world.tell(w, &rsp);
    }
    Ok(())
}
