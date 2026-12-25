//! From a frame to its handler. Each request type is decoded into its message and handed to
//! one function; a refusal (`Refused`) is answered with the reply type carrying only the
//! status. Requests without a handler are answered MODULE_CLOSE and logged ("gate-unhandled").
//!
//! Before a session has logged in only the keep-alive and the login are taken: without a
//! checked token (VerifyLoginTokenReq) everything else is dropped unanswered
//! ("gate-before-login"), and after it everything but PlayerLoginReq until that is answered
//! ("gate-before-player-login"). The client sends nothing else in between.

use prost::Message;

use super::{
    Game, SessionId, aberrant, ability, abyss, achieve, actions, activity_quests, archive, areas,
    atlas, attachments, bag, battle_pass, bless_trees, campfires, chairs, challenge, character,
    character_achievements, chat, chests, collection, crafting, dice, dismantle, dungeon, dye,
    encounters, fallen, fishing, friend, friend_info, friendship, full_pick, furniture, gacha,
    game_coins, game_hall, gaps, garden, gathering, gear, gear_lock, generic, growth, handbook,
    investigations, items, kill_drops, life, likes, mail, missions, moderation, moons, music,
    new_player, outfit, pets, photos, player, poster_book, poster_stars, pots, presets, profile,
    puzzles, quests, redeem, regular_events, rota, scene, shop, sign_in, social, stamina,
    strengthen, supply_box, temp_pack, tools, turntables, vehicles, visits, wishing, world_level,
};
use crate::log;
use crate::proto::pb;
use crate::proto::{Head, MsgId, Status, name_of, status_only};

/// Requests the client sends without wanting a reply.
const NO_REPLY: &[&str] = &["PlayerSceneRecordReq"];

/// Requests handled before the table: keep-alive, login, movement.
const SPECIAL: &[&str] = &[
    "PlayerPingReq",
    "VerifyLoginTokenReq",
    "PlayerSceneRecordReq",
];

/// Every request type the server answers itself (`bugfield-server --routes`).
pub fn handled() -> impl Iterator<Item = &'static str> {
    SPECIAL.iter().chain(ROUTED).copied()
}

/// The route table: `dispatch` (decode, handle, answer a refusal with its status) and the
/// list of its request names, from one list so they cannot differ.
macro_rules! routes {
    ($($req:ident => $rsp:ident : $f:path),* $(,)?) => {
        const ROUTED: &[&str] = &[$(<pb::$req as MsgId>::NAME),*];

        /// Handle a request of the table; false if it has no handler.
        fn dispatch(game: &mut Game, sid: SessionId, head: &Head, body: &[u8]) -> bool {
            match head.msg_id {
                $(<pb::$req as MsgId>::ID => {
                    match pb::$req::decode(body) {
                        Ok(req) => {
                            game.with_ctx(sid, head.packet_id, |ctx| {
                                ctx.request = <pb::$req as MsgId>::NAME;
                                // Kept for the log of a refusal (requests are small).
                                let asked = req.clone();
                                if let Err(r) = $f(ctx, req) {
                                    log!(ctx.shared.log, "refused", msg = <pb::$req as MsgId>::NAME, player = ctx.player.id(), status = r.status.as_str_name(), why = r.why, at = r.place(), place = ctx.place(), req = shown(&asked));
                                    let mut rsp = pb::$rsp::default();
                                    rsp.set_status(r.status);
                                    ctx.reply(&rsp);
                                }
                            });
                        }
                        Err(e) => log!(game.shared.log, "gate-bad-request", msg = <pb::$req as MsgId>::NAME, why = e.to_string()),
                    }
                    true
                })*
                _ => false,
            }
        }
    };
}

routes! {
    PlayerLoginReq => PlayerLoginRsp: player::player_login,
    PlayerMainDataReq => PlayerMainDataRsp: player::player_main_data,
    PlayerOfflineReq => PlayerOfflineRsp: player::offline,
    GetWeaponReq => GetWeaponRsp: bag::get_weapons,
    GetArmorReq => GetArmorRsp: bag::get_armors,
    GetPosterReq => GetPosterRsp: bag::get_posters,
    ChangeSceneChannelReq => ChangeSceneChannelRsp: scene::change_scene_channel,
    SceneProcessListReq => SceneProcessListRsp: scene::scene_process_list,
    UpdateTeamReq => UpdateTeamRsp: character::update_team,
    CharacterGatherWeaponUpdateReq => CharacterGatherWeaponUpdateRsp: character::gather_weapon_update,
    UpdateCharacterAppearanceReq => UpdateCharacterAppearanceRsp: tools::update,
    OutfitPresetUpdateReq => OutfitPresetUpdateRsp: outfit::preset_update,
    OutfitPresetSwitchReq => OutfitPresetSwitchRsp: outfit::preset_switch,
    OutfitHideSwitchReq => OutfitHideSwitchRsp: outfit::hide_switch,
    OutfitDyeUnlockIndexReq => OutfitDyeUnlockIndexRsp: dye::unlock_slot,
    OutfitColorantSelectReq => OutfitColorantSelectRsp: dye::select,
    OutfitDyeReq => OutfitDyeRsp: dye::dye,
    OutFitDyeSaveReq => OutFitDyeSaveRsp: dye::save,
    OutfitRandomColorReq => OutfitRandomColorRsp: dye::random_colour_preview,
    UploadPhotoShareReq => UploadPhotoShareRsp: photos::upload,
    PhotoShareSearchReq => PhotoShareSearchRsp: photos::search,
    PhotoShareDetailReq => PhotoShareDetailRsp: photos::show,
    OperatePhotoShareReq => OperatePhotoShareRsp: photos::operate,
    ChangePhotoShareTitleReq => ChangePhotoShareTitleRsp: photos::rename,
    PhotoShareCopyFashionDyeReq => PhotoShareCopyFashionDyeRsp: photos::copy_dye,
    ReportReq => ReportRsp: moderation::report,
    DungeonEnterReq => DungeonEnterRsp: dungeon::enter,
    DungeonRepeatEnterReq => DungeonRepeatEnterRsp: dungeon::enter_again,
    DungeonExitReq => DungeonExitRsp: dungeon::exit,
    SupplyBoxInfoReq => SupplyBoxInfoRsp: supply_box::info,
    SupplyBoxRewardReq => SupplyBoxRewardRsp: supply_box::reward,
    ShopInfoReq => ShopInfoRsp: shop::info,
    ShopBuyReq => ShopBuyRsp: shop::buy,
    GetAllCharacterEquipReq => GetAllCharacterEquipRsp: character::all_equipment,
    CharacterLevelUpReq => CharacterLevelUpRsp: growth::level_up,
    CharacterLevelBreakReq => CharacterLevelBreakRsp: growth::level_break,
    CharacterStarUpReq => CharacterStarUpRsp: growth::star_up,
    PosterStarUpReq => PosterStarUpRsp: poster_stars::star_up,
    CharacterSkillLevelUpReq => CharacterSkillLevelUpRsp: growth::skill_level_up,
    CharacterEquipUpdateReq => CharacterEquipUpdateRsp: gear::update,
    DungeonOperateReq => DungeonOperateRsp: dungeon::operate,
    MonsterDeadReq => MonsterDeadRsp: dungeon::monster_dead,
    CharacterDeadReq => CharacterDeadRsp: fallen::dead,
    CharacterReviveReq => CharacterReviveRsp: fallen::revive,
    DungeonFinishReq => DungeonFinishRsp: dungeon::finish,
    DungeonSweepReq => DungeonSweepRsp: dungeon::sweep,
    DungeonViewReq => DungeonViewRsp: dungeon::view,
    CollectCoinReq => CollectCoinRsp: dungeon::collect_coin,
    DungeonTaskFinishRewardReq => DungeonTaskFinishRewardRsp: aberrant::claim,
    PlayerAbilityListReq => PlayerAbilityListRsp: ability::list,
    PlayerAbilityLevelUpReq => PlayerAbilityLevelUpRsp: ability::level_up,
    GetAchieveGroupListReq => GetAchieveGroupListRsp: achieve::group_list,
    GetAchieveOneGroupReq => GetAchieveOneGroupRsp: achieve::one_group,
    GetOneAchieveAwardReq => GetOneAchieveAwardRsp: achieve::goal_reward,
    GetAchieveGroupAwardReq => GetAchieveGroupAwardRsp: achieve::group_reward,
    PlayerLevelRewardReq => PlayerLevelRewardRsp: achieve::level_reward,
    WorldLevelAchieveListReq => WorldLevelAchieveListRsp: world_level::list,
    UnlockWorldLevelReq => UnlockWorldLevelRsp: world_level::unlock,
    ChangeWorldLevelReq => ChangeWorldLevelRsp: world_level::change,
    AbilityBadgeListReq => AbilityBadgeListRsp: atlas::list,
    AbilityBadgePageBoxActiveReq => AbilityBadgePageBoxActiveRsp: atlas::buy_box,
    AbilityBadgePageRewardReq => AbilityBadgePageRewardRsp: atlas::page_reward,
    AbilityBadgeAchieveRewardReq => AbilityBadgeAchieveRewardRsp: atlas::goal_rewards,
    TreasureIllustrationInfoReq => TreasureIllustrationInfoRsp: achieve::treasure_book,
    AreaAchieveListReq => AreaAchieveListRsp: areas::list,
    AreaUnlockReq => AreaUnlockRsp: areas::unlock,
    AreaCloseReq => AreaCloseRsp: areas::approach,
    AreaLevelUpReq => AreaLevelUpRsp: areas::level_up,
    ChallengeFriendRankReq => ChallengeFriendRankRsp: challenge::friend_rank,
    ChallengeStateUpdateReq => ChallengeStateUpdateRsp: challenge::state_update,
    RiddleStateUpdateReq => RiddleStateUpdateRsp: puzzles::state_update,
    TreasureBoxOpenReq => TreasureBoxOpenRsp: chests::open,
    TreasureBoxPickupReq => TreasureBoxPickupRsp: chests::pickup,
    TempPackItemDropReq => TempPackItemDropRsp: temp_pack::discard,
    TempPackItemStoreReq => TempPackItemStoreRsp: temp_pack::store,
    TempPackSortReq => TempPackSortRsp: temp_pack::sort,
    PickupReq => PickupRsp: kill_drops::pickup,
    BlessTreeReq => BlessTreeRsp: bless_trees::get,
    BlessTreeUnlockReq => BlessTreeUnlockRsp: bless_trees::unlock,
    GetLifeInfoReq => GetLifeInfoRsp: life::info,
    GetLifeSkillReq => GetLifeSkillRsp: life::skill,
    GetLifeAchieveReq => GetLifeAchieveRsp: life::achieve,
    GetOneTypeLifePictorialBookCountReq => GetOneTypeLifePictorialBookCountRsp: life::book_counts,
    LifeLeveUpReq => LifeLeveUpRsp: life::level_up,
    LifeSkillLevelUpReq => LifeSkillLevelUpRsp: life::skill_level_up,
    GetLifeAchievementRewardReq => GetLifeAchievementRewardRsp: life::claim_rewards,
    CookingFoodReq => CookingFoodRsp: crafting::cook,
    MakePropReq => MakePropRsp: crafting::make_prop,
    HandicraftReq => HandicraftRsp: crafting::handicraft,
    SewingReq => SewingRsp: crafting::sewing,
    GatherReq => GatherRsp: gathering::gather,
    FishingReq => FishingRsp: fishing::fishing,
    PosterIllustrationListReq => PosterIllustrationListRsp: poster_book::list,
    PosterIllustrationRewardReq => PosterIllustrationRewardRsp: poster_book::reward,
    GetCollectItemIdsReq => GetCollectItemIdsRsp: collection::collected_items,
    ExploreCancelReq => ExploreCancelRsp: investigations::cancel,
    ExploreCollectRewardReq => ExploreCollectRewardRsp: investigations::perfect,
    ExploreInitReq => ExploreInitRsp: investigations::list,
    ExploreQuickFinishReq => ExploreQuickFinishRsp: investigations::hurry,
    ExploreReq => ExploreRsp: investigations::start,
    ExploreRewardReq => ExploreRewardRsp: investigations::collect,
    ManualListReq => ManualListRsp: handbook::list,
    ManualFlagUnlockReq => ManualFlagUnlockRsp: handbook::unlock,
    ManualFlagRewardReq => ManualFlagRewardRsp: handbook::reward,
    CollectingReq => CollectingRsp: collection::collecting,
    CollectionRewardReq => CollectionRewardRsp: collection::collection_reward,
    GetCollectMoonInfoReq => GetCollectMoonInfoRsp: moons::info,
    CollectMoonReq => CollectMoonRsp: moons::collect,
    EmotionMoonInteractReq => EmotionMoonInteractRsp: pots::interact,
    DailyTaskExchangeReq => DailyTaskExchangeRsp: wishing::exchange,
    GetMailsReq => GetMailsRsp: mail::list,
    OperateMailsReq => OperateMailsRsp: mail::operate,
    UseRedemptionCodeReq => UseRedemptionCodeRsp: redeem::redeem,
    FriendReq => FriendRsp: friend::list,
    FriendSearchReq => FriendSearchRsp: friend::search,
    OtherPlayerInfoReq => OtherPlayerInfoRsp: friend::other_player,
    WishListByFriendIdReq => WishListByFriendIdRsp: friend::wish_list,
    SelfIntervalInitReq => SelfIntervalInitRsp: gaps::own,
    FriendIntervalInitReq => FriendIntervalInitRsp: gaps::of_friends,
    IntervalJoinReq => IntervalJoinRsp: gaps::join,
    IntervalQuickReq => IntervalQuickRsp: gaps::hurry,
    IntervalRewardReq => IntervalRewardRsp: gaps::reward,
    IntervalStartReq => IntervalStartRsp: gaps::start,
    FriendAddReq => FriendAddRsp: friendship::add,
    FriendHandleReq => FriendHandleRsp: friendship::handle,
    FriendDelReq => FriendDelRsp: friendship::delete,
    FriendBlackReq => FriendBlackRsp: friendship::block,
    SetFriendExtInfoReq => SetFriendExtInfoRsp: friend_info::set,
    GachaFullPickReq => GachaFullPickRsp: full_pick::choose,
    GachaListReq => GachaListRsp: gacha::list,
    GachaRecordReq => GachaRecordRsp: gacha::records,
    GachaReq => GachaRsp: gacha::pull,
    OptionalUpPoolItemReq => OptionalUpPoolItemRsp: rota::choose,
    ActivityTurntableDrawReq => ActivityTurntableDrawRsp: turntables::draw,
    ActivitySignInReq => ActivitySignInRsp: sign_in::sign_in,
    ActivityRegularRewardReq => ActivityRegularRewardRsp: regular_events::claim,
    WeaponStrengthReq => WeaponStrengthRsp: strengthen::weapon,
    LockEquipReq => LockEquipRsp: gear_lock::lock,
    EquipDisassembleReq => EquipDisassembleRsp: dismantle::dismantle,
    WeaponInscriptionInlaidReq => WeaponInscriptionInlaidRsp: attachments::install,
    WeaponInscriptionRemoveReq => WeaponInscriptionRemoveRsp: attachments::remove,
    MpTeamCreateReq => MpTeamCreateRsp: game_hall::create,
    MpTeamInfoReq => MpTeamInfoRsp: game_hall::info,
    MpTeamJoinReq => MpTeamJoinRsp: game_hall::join,
    MpTeamQuitReq => MpTeamQuitRsp: game_hall::quit,
    MpTeamKickMemberReq => MpTeamKickMemberRsp: game_hall::kick,
    MpTeamInviteReq => MpTeamInviteRsp: game_hall::invite,
    MpTeamRenameReq => MpTeamRenameRsp: game_hall::rename,
    MpTeamGameModeChangeReq => MpTeamGameModeChangeRsp: game_hall::change_mode,
    MpSwapCharacterReq => MpSwapCharacterRsp: game_hall::swap_character,
    MpTeamDismissReq => MpTeamDismissRsp: game_hall::dismiss,
    MpBeaconActionReq => MpBeaconActionRsp: game_hall::beacon_action,
    MpBeaconPlayerReadyReq => MpBeaconPlayerReadyRsp: game_hall::player_ready,
    MpGameStartReq => MpGameStartRsp: game_hall::start,
    MpPlayRoomReadyReq => MpPlayRoomReadyRsp: game_hall::room_ready,
    MpPlayRoomEventReq => MpPlayRoomEventRsp: game_hall::room_event,
    MpPlayRoomExitReq => MpPlayRoomExitRsp: game_hall::room_exit,
    CollapseFailReq => CollapseFailRsp: game_hall::collapse_fail,
    MpPlayRoomRewardInfoReq => MpPlayRoomRewardInfoRsp: game_hall::reward_info,
    BuyGameCoinReq => BuyGameCoinRsp: game_coins::buy,
    ArmorStrengthReq => ArmorStrengthRsp: strengthen::armor,
    ActivityQuestRewardReq => ActivityQuestRewardRsp: activity_quests::claim,
    GetActivityBattlePassQuestRewardReq => GetActivityBattlePassQuestRewardRsp: battle_pass::claim_quest,
    GetActivityBattlePassLevelRewardReq => GetActivityBattlePassLevelRewardRsp: battle_pass::claim_level,
    ActivityBattlePassBuyExpReq => ActivityBattlePassBuyExpRsp: battle_pass::buy_exp,
    GetCharacterAchievementListReq => GetCharacterAchievementListRsp: character_achievements::list,
    GetCharacterAchievementBadgeAwardReq => GetCharacterAchievementBadgeAwardRsp: character_achievements::claim_medallion,
    GetCharacterAchievementAwardReq => GetCharacterAchievementAwardRsp: character_achievements::claim_reward,
    GetCharacterAchievementUnlockPaymentReq => GetCharacterAchievementUnlockPaymentRsp: character_achievements::buy_paid_set,
    ActivityTurntableRecordReq => ActivityTurntableRecordRsp: turntables::records,
    GetArchiveInfoReq => GetArchiveInfoRsp: archive::get,
    SetArchiveInfoReq => SetArchiveInfoRsp: archive::set,
    GetGardenInfoReq => GetGardenInfoRsp: garden::info,
    GardenPlaceCharacterReq => GardenPlaceCharacterRsp: garden::place_character,
    HandingFurnitureReq => HandingFurnitureRsp: furniture::handing,
    PlaceFurnitureReq => PlaceFurnitureRsp: furniture::place,
    TakeOutFurnitureReq => TakeOutFurnitureRsp: furniture::take_out,
    TakeOutHandingFurnitureReq => TakeOutHandingFurnitureRsp: furniture::put_back,
    SetRoomDecorReq => SetRoomDecorRsp: furniture::room_decor,
    GardenFurnitureSchemeReq => GardenFurnitureSchemeRsp: presets::list,
    GardenFurnitureSaveReq => GardenFurnitureSaveRsp: presets::save,
    GardenFurnitureApplySchemeReq => GardenFurnitureApplySchemeRsp: presets::apply,
    GardenFurnitureRemoveAllReq => GardenFurnitureRemoveAllRsp: presets::remove_all,
    GardenFurnitureSchemeSetNameReq => GardenFurnitureSchemeSetNameRsp: presets::name,
    GardenSchemeFurnitureListReq => GardenSchemeFurnitureListRsp: presets::items,
    SwitchGardenStatusReq => SwitchGardenStatusRsp: visits::switch,
    DoLikesReq => DoLikesRsp: likes::like,
    GardenLikeRecordReq => GardenLikeRecordRsp: likes::records,
    SceneSitChairReq => SceneSitChairRsp: chairs::sit,
    SceneSitVehicleReq => SceneSitVehicleRsp: vehicles::sit,
    ThrowDiceReq => ThrowDiceRsp: dice::throw,
    PlaceCampFireReq => PlaceCampFireRsp: campfires::place,
    RemoveCampFireReq => RemoveCampFireRsp: campfires::remove,
    AbyssInfoReq => AbyssInfoRsp: abyss::info,
    BossRushInfoReq => BossRushInfoRsp: abyss::boss_rush,
    AbyssTeamUpdateReq => AbyssTeamUpdateRsp: abyss::update_team,
    AbyssTeamSwitchReq => AbyssTeamSwitchRsp: abyss::switch_team,
    AbyssAllServerRankReq => AbyssAllServerRankRsp: abyss::server_rank,
    AbyssFriendRankReq => AbyssFriendRankRsp: abyss::friend_rank,
    AbyssQuestRewardReq => AbyssQuestRewardRsp: abyss::claim,
    SendActionReq => SendActionRsp: actions::send_action,
    GetPetReq => GetPetRsp: pets::list,
    ChangePetReq => ChangePetRsp: pets::follow,
    PetRenameReq => PetRenameRsp: pets::rename,
    PetCaptureReq => PetCaptureRsp: pets::capture,
    PetDecomposeReq => PetDecomposeRsp: pets::release,
    ChangeNickNameReq => ChangeNickNameRsp: new_player::change_nick_name,
    UnlockHeadListReq => UnlockHeadListRsp: profile::unlock_head_list,
    ChangeHeadReq => ChangeHeadRsp: profile::change_head,
    ChangeSignReq => ChangeSignRsp: profile::change_sign,
    ChangePhoneBackgroundReq => ChangePhoneBackgroundRsp: profile::change_phone_background,
    ChangePhoneCaseReq => ChangePhoneCaseRsp: profile::change_phone_case,
    ChangePlayerSexReq => ChangePlayerSexRsp: profile::change_sex,
    ChangeIsHideBirthdayReq => ChangeIsHideBirthdayRsp: profile::toggle_birthday,
    ChangeHideTypeReq => ChangeHideTypeRsp: profile::toggle_hidden,
    UpdatePlayerAppearanceReq => UpdatePlayerAppearanceRsp: profile::update_appearance,
    TutorialReq => TutorialRsp: new_player::tutorial,
    GamePlayRewardReq => GamePlayRewardRsp: new_player::game_play_reward,
    MultipleActionAcceptReq => MultipleActionAcceptRsp: actions::accept_paired,
    ActionStudyReq => ActionStudyRsp: actions::study,
    SceneInterActionPlayStatusReq => SceneInterActionPlayStatusRsp: social::interaction_status,
    ChangeMusicalItemReq => ChangeMusicalItemRsp: music::change_musical_item,
    PlayMusicNoteReq => PlayMusicNoteRsp: music::play_music_note,
    PlayerVitalityReq => PlayerVitalityRsp: stamina::vitality,
    PlayerVitalityBuyReq => PlayerVitalityBuyRsp: stamina::buy_vitality,
    PlayerEnergyInfoReq => PlayerEnergyInfoRsp: stamina::energy_info,
    PlayerEnergyBuyReq => PlayerEnergyBuyRsp: stamina::buy_energy,
    NpcTalkReq => NpcTalkRsp: quests::npc_talk,
    AcceptQuestReq => AcceptQuestRsp: quests::accept,
    ClaimQuestRewardReq => ClaimQuestRewardRsp: quests::claim,
    FlagBattleStateUpdateReq => FlagBattleStateUpdateRsp: missions::update,
    SendChatMsgReq => SendChatMsgRsp: chat::send,
    ChangeChatChannelReq => ChangeChatChannelRsp: chat::change_room,
    PrivateChatMsgRecordReq => PrivateChatMsgRecordRsp: chat::private_record,
    ItemUseReq => ItemUseRsp: items::use_item,
    UseItemFriendIntimacyReq => UseItemFriendIntimacyRsp: items::gift_friend,
    ItemSweepReq => ItemSweepRsp: items::quick_obtain,
    GenericSceneAReq => GenericSceneARsp: generic::scene_a,
    GenericSceneBReq => GenericSceneBRsp: generic::scene_b,
    GenericGameAReq => GenericGameARsp: generic::game_a,
    GenericGameBReq => GenericGameBRsp: generic::game_b,
    BattleEncounterInfoReq => BattleEncounterInfoRsp: encounters::info,
    BattleEncounterStateUpdateReq => BattleEncounterStateUpdateRsp: encounters::update,
}

pub fn on_frame(game: &mut Game, sid: SessionId, head: Head, body: Vec<u8>) {
    let name = name_of(head.msg_id).unwrap_or("?");
    let player = game.sessions.get(&sid).and_then(|s| s.player_id);
    let log = &game.shared.log;
    if log.requests() && name != "PlayerPingReq" && name != "PlayerSceneRecordReq" {
        log!(
            log,
            "gate-in",
            msg = name,
            id = head.msg_id,
            pkt = head.packet_id,
            n = body.len(),
            player = player
        );
    }
    // Before login
    match name {
        "PlayerPingReq" => {
            if let Ok(req) = pb::PlayerPingReq::decode(body.as_slice()) {
                player::ping(game, sid, req, head.packet_id);
            }
            return;
        }
        "VerifyLoginTokenReq" => {
            match pb::VerifyLoginTokenReq::decode(body.as_slice()) {
                Ok(req) => player::verify_login_token(game, sid, req),
                Err(e) => log!(
                    game.shared.log,
                    "gate-bad-request",
                    msg = name,
                    why = e.to_string()
                ),
            }
            return;
        }
        _ => {}
    }
    if player.is_none() {
        log!(game.shared.log, "gate-before-login", msg = name);
        return;
    }
    // The token is checked; nothing else is taken until the player has logged in.
    let logged_in = game.sessions.get(&sid).is_some_and(|s| s.logged_in);
    if !logged_in && name != "PlayerLoginReq" {
        log!(
            game.shared.log,
            "gate-before-player-login",
            msg = name,
            player = player
        );
        return;
    }
    if name == "PlayerSceneRecordReq" {
        if let Ok(req) = pb::PlayerSceneRecordReq::decode(body.as_slice()) {
            game.with_ctx(sid, None, |ctx| scene::record(ctx, req, &body));
        }
        return;
    }
    if dispatch(game, sid, &head, &body) || NO_REPLY.contains(&name) {
        return;
    }
    unhandled(game, sid, name, head, &body);
}

/// No handler: the honest answer is that this part of the game is closed.
fn unhandled(game: &mut Game, sid: SessionId, name: &str, head: Head, body: &[u8]) {
    let (player, place) = game
        .with_ctx(sid, None, |ctx| (ctx.player.id(), ctx.place()))
        .unzip();
    log!(
        game.shared.log,
        "gate-unhandled",
        msg = name,
        id = head.msg_id,
        player = player,
        place = place,
        body = hex_prefix(body)
    );
    let Some(rsp) = name.strip_suffix("Req").map(|n| format!("{n}Rsp")) else {
        return;
    };
    let Some(rsp_id) = crate::proto::id_of(&rsp) else {
        return;
    };
    if let Some(s) = game.sessions.get_mut(&sid) {
        s.send_bytes(
            rsp_id,
            status_only(&rsp, Status::ModuleClose),
            head.packet_id,
            true,
        );
    }
}

/// A request for the log: its fields as Rust shows them, cut at 1000 bytes.
fn shown(req: &impl std::fmt::Debug) -> String {
    let mut s = format!("{req:?}");
    if s.len() > 1000 {
        let cut = (0..=1000)
            .rev()
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(0);
        s.truncate(cut);
        s.push('…');
    }
    s
}

/// The first 256 bytes of a body we can't decode, as hex.
fn hex_prefix(body: &[u8]) -> String {
    body.iter().take(256).map(|b| format!("{b:02x}")).collect()
}
