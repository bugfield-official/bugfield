//! The Photo Wall: photos players put up for everyone, with likes, favourites and the dyes of the
//! outfits in them. A photo is seen by everyone at once; an operator can take it down.
//!
//!   UploadPhotoShareReq{file, title, tag1, tag2, tag3, camera_param} -> {info}: the file is
//!     checked (crate::photo) and kept (crate::pictures) before anyone is shown it, with what the
//!     team's leader wears and holds. No title or one too long (PhotoWall_Title_Length,
//!     _Label_Length) ILLEGAL_LEN, control characters ILLEGAL_CHAR, a listed word BAD_WORD
//!     (game::words), a file that is no picture of the game, or while another is being checked,
//!     or after BAD_FILES such files within BAD_WITHIN, or barred by an operator FAIL;
//!     PhotoWall_Share_Num photos up PS_UPLOAD_LIMIT; PhotoWall_Daily_Limit uploaded today
//!     PS_TODAY_UPLOAD_LIMIT (deleting one gives none back); all photos together at [photos]
//!     max_mb FAIL.
//!   PhotoShareSearchReq{search_type, startIndex, endIndex, text_type, text} -> {photos: that part
//!     of the list, totalNum, endIndex, todayUploadLimit: uploads left}. The lists, `listed` photos
//!     at most: TODAY (liked today, most first), TOTAL (any, drawn anew with each first page), NEW,
//!     MY_FAVORITE, MY_SHARE, SEARCH and SEARCH_PAGE (title or tag, code, or UID; one search each
//!     SEARCH_EVERY, else PS_SEARCH_SPEED_ERROR; nothing to look for PS_SEARCH_FAIL). A part past
//!     the end is empty, of the favourites BAD_REQ. No type FAIL.
//!   PhotoShareDetailReq{code} -> {info}, none PS_NOT_EXIST.
//!   OperatePhotoShareReq{code, operate_type} -> OK: LIKE, LIKE_CANCEL (one's own too; when it was
//!     so already PS_LIKE_FAIL), FAVORITE (PhotoWall_Collect_MaxNum at most, PS_FAVORITE_LIMIT) and
//!     FAVORITE_CANCEL (someone else's; when it was so already BAD_REQ), DEL (one's own).
//!   ChangePhotoShareTitleReq{code, title, tag1, tag2} -> the same, for
//!     PhotoWall_ChangeTitle_Currency.
//!   PhotoShareCopyFashionDyeReq{code, outfit{outfitId, dyeSchemes{schemeIndex}}} -> the colours
//!     that outfit has in the photo, in this slot of the player's own, for
//!     PhotoWall_CopyDye_Currency (game::dye::copy). An outfit not in the photo OUTFIT_TYPE_DIFFER,
//!     one's own photo BAD_REQ.
//!   ReportReq{code, report_status, reason} -> OK, noted for the operator with the reason picked
//!     from the game's list (any of them) and what was written; a second time REPORT_TIME_LIMIT.
//!     A report of a player (no code) MODULE_CLOSE.
//!
//! Someone else's photo where one's own is needed BAD_REQ. Without the unlock (PlayerUnlock
//! PhotoShare) MODULE_CLOSE. No photo event runs: their lists are empty, an upload for one
//! PS_ACTIVITY_NOT_OPEN, moving a photo out of one PS_MOVE_NORMAL_ERR.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use prost::Message;
use tokio::sync::{Notify, Semaphore};

use super::{
    Ctx, Game, HandlerResult, Refused, bag, character, dye, friend, inventory, periods, refuse,
    words,
};
use crate::auth::rules::Limiter;
use crate::log::{Log, unix_now};
use crate::photo;
use crate::pictures::Pictures;
use crate::proto::pb::{
    PhotoOperateType as Do, PhotoSearchTextType as Look, PhotoSearchType as Tab,
};
use crate::proto::{MsgId, Status, pb};
use crate::store::{
    Added, Db, NewPhoto, Photo, PhotoList, PhotoReport, StoreError, StoreHandle, WallLimits,
};
use crate::{ensure, log};

/// Files that were no pictures of the game before a player has to wait ...
pub const BAD_FILES: usize = 10;
/// ... until the first of them is this old.
pub const BAD_WITHIN: Duration = Duration::from_secs(3600);
/// A player searches at most this often.
const SEARCH_EVERY: Duration = Duration::from_secs(1);
/// The most photos one page asks for.
const PAGE: usize = 50;
/// The most characters of a report's reason that are kept.
const REASON: usize = 200;

/// Pictures decoded at the same time: each takes up to some 40 MB.
static CHECKS: Semaphore = Semaphore::const_new(2);

/// What a session keeps between two requests.
#[derive(Debug, Default)]
pub struct Browsing {
    /// The TOTAL list and the last search, whose next pages continue them.
    any: Vec<i64>,
    found: Vec<i64>,
    searched: Option<Instant>,
    uploading: bool,
}

/// What counts the players' bad files.
pub fn limiter() -> Limiter {
    Limiter::new(BAD_FILES, BAD_WITHIN)
}

fn unlocked(ctx: &Ctx) -> HandlerResult {
    let item = (ctx.data().items).unlock_item(pb::EUnlockFunctionType::PhotoShare);
    ensure!(
        item.is_some_and(|i| ctx.player.count(i) > 0),
        Status::ModuleClose,
        "the Photo Wall's unlock ({item:?}) not held"
    );
    Ok(())
}

/// A title or tag as it may be: at most `max` characters, none of them a control character.
fn check_text(what: &str, text: &str, max: usize) -> HandlerResult {
    let n = text.chars().count();
    ensure!(
        n <= max,
        Status::IllegalLen,
        "a {what} of {n} characters (at most {max})"
    );
    ensure!(
        !text.chars().any(char::is_control),
        Status::IllegalChar,
        "a control character in the {what}"
    );
    Ok(())
}

fn check_texts(ctx: &Ctx, title: &str, tags: &[&str]) -> HandlerResult {
    let rules = &ctx.data().photos;
    ensure!(!title.trim().is_empty(), Status::IllegalLen, "no title");
    check_text("title", title, rules.title_max)?;
    words::allowed(ctx, "title", title)?;
    tags.iter().try_for_each(|tag| {
        check_text("tag", tag, rules.tag_max)?;
        words::allowed(ctx, "tag", tag)
    })
}

/// Runs `ask` on the database in one transaction, then `then` with its answer; an error of the
/// database answers `req` with FAIL. `refusal` is its answer with nothing but a status.
fn stored<T: Send + 'static, R: MsgId + 'static>(
    ctx: &mut Ctx,
    req: &'static str,
    refusal: fn(i32) -> R,
    ask: impl FnOnce(&Db) -> crate::store::Result<T> + Send + 'static,
    then: impl FnOnce(&mut Ctx, T) -> Result<(), Refused> + Send + 'static,
) {
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    ctx.defer(
        async move { store.call(move |db| db.transaction(ask)).await },
        move |game: &mut Game, answer| {
            game.with_ctx(sid, pkt, |ctx| {
                ctx.request = req;
                let done = answer.map_err(failed).and_then(|a| then(ctx, a));
                if let Err(r) = done {
                    ctx.refused(req, r, refusal);
                }
            });
        },
    );
}

fn failed(e: StoreError) -> Refused {
    Refused::new(Status::Fail, e.to_string())
}

fn existing(photo: Option<Photo>, code: i64) -> Result<Photo, Refused> {
    photo.ok_or_else(|| Refused::new(Status::PsNotExist, format!("no photo {code}")))
}

// --- uploading ------------------------------------------------------------------------------

pub fn upload(ctx: &mut Ctx, req: pb::UploadPhotoShareReq) -> HandlerResult {
    unlocked(ctx)?;
    check_texts(ctx, &req.title, &[&req.tag1, &req.tag2, &req.tag3])?;
    ensure!(
        !req.is_activity,
        Status::PsActivityNotOpen,
        "no photo event"
    );
    ensure!(
        !ctx.session.photos.uploading,
        Status::Fail,
        "another upload is being checked"
    );
    let (me, at) = (ctx.player.id(), Instant::now());
    ensure!(
        ctx.shared.bad_photo(me, at),
        Status::Fail,
        "too many bad files"
    );
    ctx.session.photos.uploading = true;

    let mut new = NewPhoto {
        player_id: me,
        uploaded: unix_now(),
        day: periods::today(ctx),
        title: req.title,
        tags: [req.tag1, req.tag2, req.tag3],
        shown: pb::PhotoDetailInfo {
            camera_param: req.camera_param,
            ..photographed(ctx)
        }
        .encode_to_vec(),
        bytes: 0, // Known once the file is checked.
    };
    let limits = WallLimits {
        held: ctx.data().photos.held,
        daily: ctx.data().photos.daily,
        bytes: ctx.shared.settings.photos.max_mb * 1_000_000,
    };
    let (store, pictures) = (ctx.shared.store.clone(), ctx.shared.pictures.clone());
    let trash = ctx.shared.photo_trash.clone();
    let (sid, pkt, file) = (ctx.session.id, ctx.pkt, req.file);
    ctx.defer(
        async move {
            let checked = {
                let _one = CHECKS.acquire().await;
                tokio::task::spawn_blocking(move || photo::check(&file)).await
            };
            let picture = match checked {
                Ok(Ok(picture)) => picture,
                Ok(Err(why)) => return Err(Upload::Bad(why)),
                Err(e) => return Err(Upload::Bad(format!("the check broke: {e}"))),
            };
            new.bytes = (picture.picture.len() + picture.small.len()) as u64;
            let add = move |db: &mut Db| db.transaction(|db| db.add_photo(&new, limits));
            let code = match store.call(add).await? {
                Added::Code(code) => code,
                refused => return Err(Upload::Refused(refused)),
            };
            if let Err(e) = pictures.put(code, &picture).await {
                store.call(move |db| db.remove_photo(code)).await?;
                trash.notify_one();
                return Err(Upload::Failed(e.to_string()));
            }
            let photo = store.call(move |db| db.put_up(code, me)).await?;
            photo.ok_or_else(|| Upload::Failed("deleted meanwhile".into()))
        },
        move |game: &mut Game, result| {
            if !matches!(result, Err(Upload::Bad(_))) {
                game.shared.photo_was_good(me, at);
            }
            game.with_ctx(sid, pkt, |ctx| uploaded(ctx, result));
        },
    );
    Ok(())
}

/// Why an upload came to nothing.
enum Upload {
    /// The file is no picture of the game.
    Bad(String),
    Refused(Added),
    Failed(String),
}

impl From<StoreError> for Upload {
    fn from(e: StoreError) -> Self {
        Self::Failed(e.to_string())
    }
}

fn uploaded(ctx: &mut Ctx, result: Result<Photo, Upload>) {
    ctx.request = "UploadPhotoShareReq";
    ctx.session.photos.uploading = false;
    let refused = match result {
        Ok(photo) => {
            log!(
                ctx.shared.log,
                "photo-uploaded",
                player = ctx.player.id(),
                code = photo.code
            );
            let card = friend::brief(ctx.player);
            let mut info = detail(photo, &card);
            info.status = pb::AuditStatus::None as i32; // The lists say SUCCESS from then on.
            ctx.reply(&pb::UploadPhotoShareRsp {
                status: Status::Ok as i32,
                info: Some(info),
            });
            return;
        }
        Err(Upload::Bad(why)) => Refused::new(Status::Fail, format!("a bad file: {why}")),
        Err(Upload::Failed(why)) => Refused::new(Status::Fail, why),
        Err(Upload::Refused(Added::Full)) => Refused::new(Status::PsUploadLimit, "no place left"),
        Err(Upload::Refused(Added::DayFull)) => {
            Refused::new(Status::PsTodayUploadLimit, "no upload left today")
        }
        Err(Upload::Refused(Added::WallFull)) => {
            log!(ctx.shared.log, "photo-wall-full", player = ctx.player.id());
            Refused::new(Status::Fail, "the wall is full ([photos] max_mb)")
        }
        Err(Upload::Refused(_)) => Refused::new(Status::Fail, "barred from uploading"),
    };
    ctx.refused("UploadPhotoShareReq", refused, |status| {
        pb::UploadPhotoShareRsp { status, info: None }
    });
}

/// What the team's leader looks like now: who, weapon, and each outfit piece with its dye.
fn photographed(ctx: &Ctx) -> pb::PhotoDetailInfo {
    let Some(leader) = ctx.player.leader() else {
        return Default::default();
    };
    let pieces = bag::outfit(leader).into_iter().flat_map(|preset| {
        character::SLOTS
            .iter()
            .map(|slot| ((slot.item)(preset), (slot.scheme)(preset)))
    });
    let outfits = pieces.filter(|(item, _)| *item != 0).map(|(item, index)| {
        let schemes = character::outfit_schemes(ctx.player, item).unwrap_or_default();
        pb::PhotoShareOutfit {
            outfit_id: item,
            dye_schemes: schemes.iter().find(|s| s.scheme_index == index).cloned(),
        }
    });
    let shown = character::scene_team(ctx.player, ctx.data(), &[leader.character_id], None, None);
    pb::PhotoDetailInfo {
        character_id: leader.character_id,
        weapon_id: shown.char1.map_or(0, |c| c.weapon_id),
        outfits: outfits.collect(),
        ..Default::default()
    }
}

// --- looking --------------------------------------------------------------------------------

/// A photo with its owner's card as it is now.
fn detail(photo: Photo, owner: &pb::PlayerBriefInfo) -> pb::PhotoDetailInfo {
    let shown = pb::PhotoDetailInfo::decode(photo.shown.as_slice()).unwrap_or_default();
    let [tag1, tag2, tag3] = photo.tags;
    pb::PhotoDetailInfo {
        code: photo.code,
        player_label: owner.player_label,
        player_id: photo.player_id,
        player_name: owner.nick_name.clone(),
        head: owner.head,
        badge: owner.team_leader_badge,
        upload_time: photo.uploaded,
        title: photo.title,
        tag1,
        tag2,
        tag3,
        likes_total: photo.likes,
        favorite_total: photo.favorites,
        dye_download_total: photo.dye_copies,
        likes_status: photo.liked,
        favorite_status: photo.favorite,
        status: pb::AuditStatus::Success as i32,
        ..shown
    }
}

fn preview(photo: Photo, owner: &pb::PlayerBriefInfo) -> pb::PhotoPreviewInfo {
    pb::PhotoPreviewInfo {
        code: photo.code,
        player_label: owner.player_label,
        player_id: photo.player_id,
        player_name: owner.nick_name.clone(),
        head: owner.head,
        title: photo.title,
        likes_total: photo.likes,
        likes_status: photo.liked,
        status: pb::AuditStatus::Success as i32,
        ..Default::default()
    }
}

/// Where a list's photos come from.
enum Source {
    Fresh(PhotoList),
    /// The next pages of a list the session keeps.
    Kept(Vec<i64>),
    Nothing,
}

pub fn search(ctx: &mut Ctx, req: pb::PhotoShareSearchReq) -> HandlerResult {
    unlocked(ctx)?;
    let tab = Tab::try_from(req.search_type).unwrap_or(Tab::None);
    let (from, to) = (req.start_index as usize, req.end_index as usize);
    let (me, today, rules) = (ctx.player.id(), periods::today(ctx), &ctx.data().photos);
    let (daily, mut most) = (rules.daily, rules.listed);
    let source = match tab {
        Tab::None => return refuse(Status::Fail, "no list named"),
        Tab::Today => Source::Fresh(PhotoList::LikedOn(today)),
        Tab::Total if from > 0 => Source::Kept(ctx.session.photos.any.clone()),
        Tab::Total => Source::Fresh(PhotoList::Any),
        Tab::New => Source::Fresh(PhotoList::Newest),
        Tab::MyShare => Source::Fresh(PhotoList::By(me)),
        Tab::MyFavorite => {
            most = rules.favorites;
            Source::Fresh(PhotoList::FavoritesOf(me))
        }
        Tab::Search | Tab::SearchPage if from > 0 => Source::Kept(ctx.session.photos.found.clone()),
        Tab::Search | Tab::SearchPage => {
            let list = looked_for(req.text_type, &req.text)?;
            let now = Instant::now();
            let last = ctx.session.photos.searched;
            ensure!(
                last.is_none_or(|at| now.duration_since(at) >= SEARCH_EVERY),
                Status::PsSearchSpeedError,
                "searched a moment ago"
            );
            ctx.session.photos.searched = Some(now);
            Source::Fresh(list)
        }
        Tab::Activity | Tab::ActivityRank => Source::Nothing,
    };
    stored(
        ctx,
        "PhotoShareSearchReq",
        |status| pb::PhotoShareSearchRsp {
            status,
            ..Default::default()
        },
        move |db| {
            let codes = match source {
                Source::Fresh(list) => db.photo_list(&list, most)?,
                Source::Kept(codes) => codes,
                Source::Nothing => vec![],
            };
            let page = (codes.iter())
                .skip(from)
                .take(to.saturating_sub(from).min(PAGE));
            let photos = page
                .filter_map(|code| db.photo(*code, me).transpose())
                .collect::<crate::store::Result<Vec<_>>>()?;
            Ok((codes, photos, db.photo_uploads(me, today)?))
        },
        move |ctx, (codes, photos, uploads)| {
            let (total, left) = (codes.len(), daily.saturating_sub(uploads));
            if tab == Tab::MyFavorite && from > 0 && from >= total {
                let why = Refused::new(Status::BadReq, format!("{total} favourites, from {from}"));
                ctx.refused("PhotoShareSearchReq", why, |status| {
                    pb::PhotoShareSearchRsp {
                        status,
                        today_upload_limit: left,
                        ..Default::default()
                    }
                });
                return Ok(());
            }
            let rsp = pb::PhotoShareSearchRsp {
                status: Status::Ok as i32,
                total_num: total as u32,
                end_index: to.min(total).min(from + PAGE).max(from.min(total)) as u32,
                today_upload_limit: left,
                ..Default::default()
            };
            match (tab, from) {
                (Tab::Total, 0) => ctx.session.photos.any = codes,
                (Tab::Search | Tab::SearchPage, 0) => ctx.session.photos.found = codes,
                _ => {}
            }
            let owners = photos.iter().map(|p| p.player_id).collect();
            friend::cards(ctx, owners, move |ctx, cards| {
                let photos = photos.into_iter().zip(cards);
                let photos = photos.filter_map(|(photo, card)| Some(preview(photo, &card?)));
                ctx.reply(&pb::PhotoShareSearchRsp {
                    photos: photos.collect(),
                    ..rsp
                });
            });
            Ok(())
        },
    );
    Ok(())
}

fn looked_for(text_type: i32, text: &str) -> Result<PhotoList, Refused> {
    let text = text.trim();
    ensure!(
        !text.is_empty(),
        Status::PsSearchFail,
        "nothing to look for"
    );
    let number = || {
        let n = text.parse::<u32>();
        n.map_err(|_| Refused::new(Status::PsSearchFail, "not a number"))
    };
    match Look::try_from(text_type) {
        Ok(Look::Text) => Ok(PhotoList::Text(text.into())),
        Ok(Look::Code) => Ok(PhotoList::Code(number()?.into())),
        Ok(Look::Uid) => Ok(PhotoList::Uid(number()?)),
        _ => refuse(Status::PsSearchFail, "no kind of search named"),
    }
}

pub fn show(ctx: &mut Ctx, req: pb::PhotoShareDetailReq) -> HandlerResult {
    unlocked(ctx)?;
    let (me, code) = (ctx.player.id(), req.code);
    stored(
        ctx,
        "PhotoShareDetailReq",
        |status| pb::PhotoShareDetailRsp {
            status,
            ..Default::default()
        },
        move |db| db.photo(code, me),
        move |ctx, photo| {
            let photo = existing(photo, code)?;
            friend::cards(ctx, vec![photo.player_id], move |ctx, mut cards| {
                let owner = cards.pop().flatten().unwrap_or_default();
                ctx.reply(&pb::PhotoShareDetailRsp {
                    status: Status::Ok as i32,
                    info: Some(detail(photo, &owner)),
                });
            });
            Ok(())
        },
    );
    Ok(())
}

// --- doing ----------------------------------------------------------------------------------

/// What came of an operation on a photo.
enum Done {
    Yes,
    /// It was so already.
    Already,
    /// The player has as many favourites as they may.
    TooMany,
    /// Another player's photo, or for a favourite the player's own.
    NotTheirs,
    Missing,
}

pub fn operate(ctx: &mut Ctx, req: pb::OperatePhotoShareReq) -> HandlerResult {
    unlocked(ctx)?;
    let what = Do::try_from(req.operate_type).unwrap_or(Do::None);
    match what {
        Do::None => return refuse(Status::BadReq, "nothing to do named"),
        Do::Move => return refuse(Status::PsMoveNormalErr, "no photo of an event"),
        _ => {}
    }
    let (me, code) = (ctx.player.id(), req.code);
    let (day, now, most) = (periods::today(ctx), unix_now(), ctx.data().photos.favorites);
    stored(
        ctx,
        "OperatePhotoShareReq",
        |status| pb::OperatePhotoShareRsp {
            status,
            ..Default::default()
        },
        move |db| {
            let Some(photo) = db.photo(code, me)? else {
                return Ok(Done::Missing);
            };
            let own = photo.player_id == me;
            let changed = match what {
                Do::Like | Do::LikeCancel => db.like_photo(code, me, day, what == Do::Like)?,
                Do::Favorite | Do::FavoriteCancel if own => return Ok(Done::NotTheirs),
                Do::Favorite if !photo.favorite && db.favorite_photos(me)? >= most => {
                    return Ok(Done::TooMany);
                }
                Do::Favorite => db.favorite_photo(code, me, Some(now))?,
                Do::FavoriteCancel => db.favorite_photo(code, me, None)?,
                _ if !own => return Ok(Done::NotTheirs),
                _ => db.remove_photo(code)?,
            };
            Ok(if changed { Done::Yes } else { Done::Already })
        },
        move |ctx, done| {
            let like = matches!(what, Do::Like | Do::LikeCancel);
            match done {
                Done::Yes => {}
                Done::Already if like => return refuse(Status::PsLikeFail, "so already"),
                Done::Already => return refuse(Status::BadReq, "so already"),
                Done::TooMany => return refuse(Status::PsFavoriteLimit, "too many favourites"),
                Done::NotTheirs => return refuse(Status::BadReq, "not for this player"),
                Done::Missing => return existing(None, code).map(|_| ()),
            }
            if what == Do::Del {
                ctx.shared.photo_trash.notify_one();
                log!(ctx.shared.log, "photo-deleted", player = me, code = code);
            }
            ctx.reply(&pb::OperatePhotoShareRsp {
                status: Status::Ok as i32,
                ..Default::default()
            });
            Ok(())
        },
    );
    Ok(())
}

pub fn rename(ctx: &mut Ctx, req: pb::ChangePhotoShareTitleReq) -> HandlerResult {
    unlocked(ctx)?;
    check_texts(ctx, &req.title, &[&req.tag1, &req.tag2])?;
    let (me, code) = (ctx.player.id(), req.code);
    stored(
        ctx,
        "ChangePhotoShareTitleReq",
        |status| pb::ChangePhotoShareTitleRsp {
            status,
            ..Default::default()
        },
        move |db| db.photo(code, me),
        move |ctx, photo| {
            let photo = existing(photo, code)?;
            ensure!(
                photo.player_id == me,
                Status::BadReq,
                "another player's photo"
            );
            if let Some(price) = ctx.data().photos.rename_price {
                inventory::spend(ctx, &[price])?;
            }
            let (title, tags) = (req.title.clone(), [req.tag1.clone(), req.tag2.clone()]);
            ctx.uow
                .push(move |db| db.rename_photo(code, &title, [&tags[0], &tags[1]]));
            ctx.reply(&pb::ChangePhotoShareTitleRsp {
                status: Status::Ok as i32,
                title: req.title,
                tag1: req.tag1,
                tag2: req.tag2,
            });
            Ok(())
        },
    );
    Ok(())
}

pub fn copy_dye(ctx: &mut Ctx, req: pb::PhotoShareCopyFashionDyeReq) -> HandlerResult {
    unlocked(ctx)?;
    let wanted = req.outfit.unwrap_or_default();
    let (outfit, slot) = (
        wanted.outfit_id,
        wanted.dye_schemes.map_or(0, |s| s.scheme_index),
    );
    let (me, code) = (ctx.player.id(), req.code);
    stored(
        ctx,
        "PhotoShareCopyFashionDyeReq",
        |status| pb::PhotoShareCopyFashionDyeRsp { status },
        move |db| db.photo(code, me),
        move |ctx, photo| {
            let photo = existing(photo, code)?;
            ensure!(
                photo.player_id != me,
                Status::BadReq,
                "the player's own photo"
            );
            let shown = pb::PhotoDetailInfo::decode(photo.shown.as_slice()).unwrap_or_default();
            let theirs = shown.outfits.into_iter().find(|o| o.outfit_id == outfit);
            let Some(theirs) = theirs else {
                return refuse(
                    Status::OutfitTypeDiffer,
                    format!("outfit {outfit} is not in photo {code}"),
                );
            };
            let colors = theirs.dye_schemes.unwrap_or_default().colors;
            dye::copy(ctx, outfit, slot, colors, ctx.data().photos.copy_price)?;
            ctx.uow.push(move |db| db.count_dye_copy(code));
            ctx.reply(&pb::PhotoShareCopyFashionDyeRsp {
                status: Status::Ok as i32,
            });
            Ok(())
        },
    );
    Ok(())
}

pub fn report(ctx: &mut Ctx, req: pb::ReportReq) -> HandlerResult {
    ensure!(
        req.code != 0,
        Status::ModuleClose,
        "only photos can be reported"
    );
    ensure!(
        pb::ReportStatus::try_from(req.report_status).is_ok(),
        Status::BadReq,
        "no reason of the list: {}",
        req.report_status
    );
    let (me, code) = (ctx.player.id(), req.code);
    let report = PhotoReport {
        at: unix_now(),
        kind: req.report_status,
        reason: req.reason.chars().take(REASON).collect(),
    };
    stored(
        ctx,
        "ReportReq",
        |status| pb::ReportRsp { status },
        move |db| {
            if db.photo(code, me)?.is_none() {
                return Ok(None);
            }
            db.report_photo(code, me, &report).map(Some)
        },
        move |ctx, noted| {
            match noted {
                None => return existing(None, code).map(|_| ()),
                Some(false) => return refuse(Status::ReportTimeLimit, "reported before"),
                Some(true) => {}
            }
            log!(ctx.shared.log, "photo-reported", player = me, code = code);
            ctx.reply(&pb::ReportRsp {
                status: Status::Ok as i32,
            });
            Ok(())
        },
    );
    Ok(())
}

/// How long until deleted photos' pictures are looked for again, and after a failure.
const TIDY_EVERY: Duration = Duration::from_secs(30);
const TIDY_AGAIN: Duration = Duration::from_secs(300);

/// Removes the pictures of deleted photos while the server runs: when `trash` says so, and every
/// TIDY_EVERY for those an operator deleted. Once at the start also those of no photo (a database
/// put back from a copy).
pub async fn tidy(pictures: Pictures, store: StoreHandle, log: Log, trash: Arc<Notify>) {
    if let Err(e) = trash_strays(&pictures, &store).await {
        log!(log, "photos-untidied", error = e.to_string());
    }
    loop {
        let wait = match empty_trash(&pictures, &store).await {
            Ok(0) => TIDY_EVERY,
            Ok(removed) => {
                log!(log, "photos-tidied", removed = removed);
                TIDY_EVERY
            }
            Err(e) => {
                log!(log, "photos-untidied", error = e.to_string());
                TIDY_AGAIN
            }
        };
        let _ = tokio::time::timeout(wait, trash.notified()).await;
    }
}

async fn trash_strays(pictures: &Pictures, store: &StoreHandle) -> anyhow::Result<()> {
    // The pictures first: an upload's photo is there before its pictures are.
    let kept = pictures.codes().await?;
    let sort = move |db: &mut Db| {
        db.transaction(|db| {
            let known: HashSet<i64> = db.photo_codes()?.into_iter().collect();
            let mut strays = kept.iter().filter(|code| !known.contains(code));
            strays.try_for_each(|code| db.trash_picture(*code))
        })
    };
    Ok(store.call(sort).await?)
}

/// How many photos' pictures were removed.
async fn empty_trash(pictures: &Pictures, store: &StoreHandle) -> anyhow::Result<usize> {
    let codes = store.call(|db| db.photo_trash()).await?;
    for &code in &codes {
        pictures.remove(code).await?;
        store.call(move |db| db.trash_emptied(code)).await?;
    }
    Ok(codes.len())
}
