//! The player's plaza (garden): its summary, and characters placed in it (furniture:
//! game::furniture).
//!
//!   GetGardenInfoReq -> GetGardenInfoRsp (GardenBaseInfo: likes, furnitureNum = the furniture's
//!     points and furnitureLimitNum = what the plaza holds)
//!   GardenPlaceCharacterReq{character_id, furniture_id, seat_id} -> to everyone in the plaza
//!     (the placer too) GardenPlaceCharacterNotice{character: id, outfit, furniture_id, seat_id},
//!     then the reply echoing the request.  {character_id, is_remove} recalls one,
//!     from anywhere (the client offers it outside the plaza too):
//!     GardenPlaceCharacterNotice{remove_character_id}, then the reply.
//!   Placed characters are kept in the owner's plaza (SceneData.placedCharacters, with the
//!   outfit they wore when placed) and listed in main data (placed_characters); everyone in
//!   that plaza sees them, visitors too (game::scene), and their seats are taken.
//!
//! Refused: no character, or recalling one not placed, BAD_REQ (that refusal echoes
//! character_id and is_remove); placing anywhere but the player's own plaza BAD_REQ (the client
//! offers it nowhere else); a character not owned CHAR_NOT_EXIST; one placed already
//! GARDEN_PLACE_CHARACTER_ALREADY (the client recalls before it redeploys); the party's captain
//! CHARACTER_IN_TEAM (client text: "This Character is the Captain of the active Party and cannot
//! be placed"); fewer than Character_HomeDisplay_Condition (5) different character
//! commemorative badges (bag tag CharacterBadge) GARDEN_PLACE_CHARACTER_CONDITION_NOT_MET
//! ("Requires obtaining 5 Character Commemorative Badges during the Anniversary"); furniture
//! not in the garden FURNITURE_NOT_EXIST; a seat a player or placed character has
//! FURNITURE_OCCUPY. Making a placed character captain is CHARACTER_PLACED (game::character).

use prost::Message;

use super::world::ChannelKey;
use super::{Ctx, HandlerResult, PlayerState, Refused, character, furniture, visits};
use crate::gamedata::PLAZA;
use crate::proto::pb::EBagItemTag;
use crate::proto::{MsgId, Status, pb};
use crate::{ensure, log};

pub fn info(ctx: &mut Ctx, _req: pb::GetGardenInfoReq) -> HandlerResult {
    let data = ctx.shared.data.clone();
    let mut garden_info = visits::garden_info(ctx);
    let mut garden = own_garden(ctx.player);
    visits::show(ctx, ctx.player.id(), &mut garden);
    // The likes as they stand (game::likes keeps them in main data), the visits (game::visits).
    garden_info.likes_num = ctx.player.profile.garden_likes_num.into();
    garden_info.access_num = garden.access_player_num;
    // furnitureNum is the furniture's points, furnitureLimitNum what the plaza holds.
    garden_info.furniture_num = furniture::points(&data, garden.garden_furniture_info_map.values());
    garden_info.furniture_limit_num = furniture::limit(ctx.player, &data);
    ctx.reply(&pb::GetGardenInfoRsp {
        status: Status::Ok as i32,
        garden_info: Some(garden_info),
    });
    Ok(())
}

fn own_plaza(player: &PlayerState) -> pb::SceneData {
    player
        .scene(PLAZA)
        .and_then(|s| pb::SceneData::decode(s.data.as_slice()).ok())
        .unwrap_or_default()
}

/// The player's own plaza garden: their furniture.
pub fn own_garden(player: &PlayerState) -> pb::SceneGardenData {
    own_plaza(player).scene_garden_data.unwrap_or_default()
}

pub fn save_garden(ctx: &mut Ctx, garden: pb::SceneGardenData) {
    super::scene::update_data(ctx, PLAZA, |d| d.scene_garden_data = Some(garden));
}

/// A piece of the owner's furniture was taken away from their plaza channel: whoever sits on it
/// stands up, characters placed on it are recalled.
pub fn clear_furniture(ctx: &mut Ctx, key: ChannelKey, furniture_id: i64) {
    let chair = -furniture_id;
    for (player_id, (chair_id, seat_id)) in ctx.world.clear_chair(key, chair) {
        ctx.world.tell_channel(
            key,
            &pb::SceneSitChairRsp {
                status: Status::Ok as i32,
                player_id,
                chair_id,
                seat_id,
                is_sit: false,
            },
        );
    }
    let mut list = placed(ctx.player);
    let (gone, kept): (Vec<_>, Vec<_>) = list.drain(..).partition(|c| c.furniture_id == chair);
    if gone.is_empty() {
        return;
    }
    save(ctx, kept);
    for c in gone {
        tell_plaza(
            ctx,
            &pb::GardenPlaceCharacterNotice {
                status: Status::Ok as i32,
                remove_character_id: c.character_id,
                ..Default::default()
            },
        );
    }
}

/// The characters a player has placed in their plaza.
pub fn placed(player: &PlayerState) -> Vec<pb::ScenePlacedCharacter> {
    own_plaza(player).placed_characters
}

/// How many different character commemorative badges (bag tag CharacterBadge) the player has.
fn badges(player: &PlayerState) -> usize {
    (player.items.iter())
        .filter(|it| it.tag == EBagItemTag::CharacterBadge as i32 && it.num > 0)
        .map(|it| it.item_id)
        .collect::<std::collections::HashSet<_>>()
        .len()
}

/// Whether a character is placed in the player's plaza.
pub fn is_placed(player: &PlayerState, char_id: u32) -> bool {
    placed(player).iter().any(|c| c.character_id == char_id)
}

pub fn place_character(ctx: &mut Ctx, req: pb::GardenPlaceCharacterReq) -> HandlerResult {
    let (me, char_id) = (ctx.player.id(), req.character_id);
    ensure!(char_id != 0, Status::BadReq, "no character");
    let mut list = placed(ctx.player);
    let at = list.iter().position(|c| c.character_id == char_id);
    if req.is_remove {
        let Some(i) = at else {
            // The refusal echoes the recall; the client sends one before every placing.
            let why = Refused::new(Status::BadReq, format!("character {char_id} is not placed"));
            ctx.refused("GardenPlaceCharacterReq", why, |status| {
                pb::GardenPlaceCharacterRsp {
                    status,
                    character_id: char_id,
                    is_remove: true,
                    ..Default::default()
                }
            });
            return Ok(());
        };
        list.remove(i);
        save(ctx, list);
        tell_plaza(
            ctx,
            &pb::GardenPlaceCharacterNotice {
                status: Status::Ok as i32,
                remove_character_id: char_id,
                ..Default::default()
            },
        );
        ctx.reply(&pb::GardenPlaceCharacterRsp {
            status: Status::Ok as i32,
            character_id: char_id,
            is_remove: true,
            ..Default::default()
        });
        log!(
            ctx.shared.log,
            "character-recalled",
            player = me,
            character = char_id
        );
        return Ok(());
    }
    ensure!(
        ctx.world.location(me) == Some((PLAZA, me)),
        Status::BadReq,
        "placing outside the player's own plaza"
    );
    ensure!(
        ctx.player.owns_character(char_id),
        Status::CharNotExist,
        "character {char_id} not owned"
    );
    ensure!(
        at.is_none(),
        Status::GardenPlaceCharacterAlready,
        "character {char_id} is placed already"
    );
    ensure!(
        ctx.player.team().first() != Some(&char_id),
        Status::CharacterInTeam,
        "character {char_id} is the party's captain"
    );
    let (badges, needed) = (badges(ctx.player), ctx.data().plaza.badges);
    ensure!(
        badges >= needed,
        Status::GardenPlaceCharacterConditionNotMet,
        "{badges} of {needed} character commemorative badges"
    );
    let seat = (req.furniture_id, req.seat_id);
    if req.furniture_id < 0 {
        let garden = own_plaza(ctx.player).scene_garden_data.unwrap_or_default();
        let piece = req.furniture_id.checked_neg();
        ensure!(
            piece.is_some_and(|p| garden.garden_furniture_info_map.contains_key(&p)),
            Status::FurnitureNotExist,
            "seat furniture {} is no piece in the garden",
            req.furniture_id
        );
    }
    ensure!(
        !ctx.world.seat_taken((PLAZA, me), seat),
        Status::FurnitureOccupy,
        "seat {seat:?} is taken"
    );
    let outfit = character::scene_team(ctx.player, ctx.data(), &[char_id], None, None)
        .char1
        .and_then(|c| c.outfit_preset);
    let shown = pb::ScenePlacedCharacter {
        character_id: char_id,
        outfit_preset: outfit,
        furniture_id: req.furniture_id,
        seat_id: req.seat_id,
    };
    list.push(shown.clone());
    save(ctx, list);
    tell_plaza(
        ctx,
        &pb::GardenPlaceCharacterNotice {
            status: Status::Ok as i32,
            character: Some(shown),
            ..Default::default()
        },
    );
    ctx.reply(&pb::GardenPlaceCharacterRsp {
        status: Status::Ok as i32,
        character_id: char_id,
        furniture_id: req.furniture_id,
        seat_id: req.seat_id,
        is_remove: false,
    });
    log!(
        ctx.shared.log,
        "character-placed",
        player = me,
        character = char_id,
        seat = seat
    );
    Ok(())
}

/// Saves the plaza's placed characters and takes their seats in the channel.
fn save(ctx: &mut Ctx, list: Vec<pb::ScenePlacedCharacter>) {
    let seats: Vec<_> = list.iter().map(|c| (c.furniture_id, c.seat_id)).collect();
    ctx.world.set_placed((PLAZA, ctx.player.id()), seats);
    super::scene::update_data(ctx, PLAZA, |d| d.placed_characters = list);
}

/// Everyone in the player's plaza, and the player wherever they are (a recall or a preset can
/// come from anywhere).
pub fn tell_plaza<T: MsgId>(ctx: &mut Ctx, msg: &T) {
    let plaza = (PLAZA, ctx.player.id());
    ctx.world.tell_channel(plaza, msg);
    if ctx.world.location(ctx.player.id()) != Some(plaza) {
        ctx.notify(msg);
    }
}
