//! What a player notes about a friend, for themselves: a nickname, a tag and a background of the
//! friend's card. It stands on the player's own entry of the friend (FriendBriefInfo) and shows
//! in FriendRsp and OtherPlayerInfoRsp.
//!
//!   SetFriendExtInfoReq{playerId, data: [{type, value | intValue}]}
//!       -> {playerId, data: as asked}. Types:
//!       1  nickname: value, 1 to Player_Name_Max_Length characters, else ILLEGAL_LEN; no
//!          control characters, else ILLEGAL_CHAR
//!       2  tag: intValue, a row of gamedata::intimacy
//!       3  background: intValue, a row with a picture
//!       No such row: CFG_NOT_FOUND; too little intimacy for it: FRIEND_INTIMACY_NOT_ENOUGH.
//!   Not a friend: FRIEND_NOT_EXIST. The entries are saved all together or not at all.

use super::{Ctx, HandlerResult, refuse};
use crate::ensure;
use crate::proto::{Status, pb};
use crate::store::System;

const NICKNAME: u32 = 1;
const TAG: u32 = 2;
const BACKGROUND: u32 = 3;

pub fn set(ctx: &mut Ctx, req: pb::SetFriendExtInfoReq) -> HandlerResult {
    let (list, id) = (pb::FriendListType::Friend as i64, req.player_id);
    let Some(mut friend) =
        (ctx.player).record::<pb::FriendBriefInfo>(System::Friends, list, id.into())
    else {
        return refuse(Status::FriendNotExist, format!("player {id} is no friend"));
    };
    ensure!(!req.data.is_empty(), Status::BadReq, "nothing to set");
    for d in &req.data {
        match d.r#type {
            NICKNAME => {
                check_nickname(ctx, &d.value)?;
                friend.alias = d.value.clone();
            }
            TAG => {
                check_tag(ctx, d.int_value, friend.friend_intimacy, false)?;
                friend.friend_tag = d.int_value;
            }
            BACKGROUND => {
                check_tag(ctx, d.int_value, friend.friend_intimacy, true)?;
                friend.friend_background = d.int_value;
            }
            other => return refuse(Status::BadReq, format!("no friend info of type {other}")),
        }
    }
    (ctx.player).put_record(System::Friends, list, id.into(), &friend, &mut ctx.uow);
    ctx.reply(&pb::SetFriendExtInfoRsp {
        status: Status::Ok as i32,
        player_id: id,
        data: req.data,
    });
    Ok(())
}

fn check_nickname(ctx: &Ctx, name: &str) -> HandlerResult {
    let max = ctx.data().new_player.name_max;
    let n = name.chars().count();
    ensure!(
        n <= max && !name.trim().is_empty(),
        Status::IllegalLen,
        "a nickname of {n} characters (1 to {max})"
    );
    ensure!(
        !name.chars().any(char::is_control),
        Status::IllegalChar,
        "a nickname with control characters"
    );
    Ok(())
}

/// Whether `intimacy` opens the tag, or the background, of this id.
fn check_tag(ctx: &Ctx, id: u32, intimacy: u32, background: bool) -> HandlerResult {
    let tags = &ctx.data().intimacy.tags;
    let Some(tag) = tags.get(&id).filter(|t| t.background || !background) else {
        let what = if background { "background" } else { "tag" };
        return refuse(Status::CfgNotFound, format!("no friend {what} {id}"));
    };
    ensure!(
        intimacy >= tag.needs,
        Status::FriendIntimacyNotEnough,
        "intimacy {intimacy}, friend tag {id} needs {}",
        tag.needs
    );
    Ok(())
}
