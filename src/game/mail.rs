//! The mailbox, and mail from the server.
//!
//!   GetMailsReq -> the player's mails (expired ones dropped, kept ones excepted)
//!   OperateMailsReq{operate_type, mail_id} -> {mails changed, claim_result, deleted ids}:
//!     READ        unread -> read, or unclaimed when it holds items
//!     CLAIM       its items into the bag -> claimed (claim_result: what was gained)
//!     CLAIM_ALL   every mail with items not claimed yet, each on its own: one that can't be
//!                 given stays unclaimed and the others are paid (none paid: its refusal)
//!     DELETE_ALL_READED  read and claimed mails go, except kept (collected) ones
//!     COLLECT     keep a mail (or stop keeping it): collect_status
//!   A mail that isn't there is MAIL_NOT_EXIST; a claim with nothing to claim (no items, or
//!   claimed already; for CLAIM_ALL no such mail) MAIL_NO_REWARD; keeping a mail when the
//!   mailbox keeps Mail_CollectMax_Count (30) already MAIL_COLLECT_NUM_LIMIT.  The client
//!   checks CLAIM_ALL itself: with nothing to claim it shows its own tip and sends nothing.
//!
//! A mail with an item the tables lack (a content update took it out) is held back: the client
//! can't show it, and lists none of the mails after it. It stays in the mailbox, logged
//! ("mail-withheld"), is no mail to the client's requests, and is listed again once the tables
//! have the item.
//!
//! Server mail: `deliver` puts a mail in an online player's mailbox with ReceiveMailNotice;
//! offline players find it at their next login (store::add_mail), also one whose login was being
//! loaded just then (`arrived`). Operator tools queue mail in
//! the outbox (a row in mail_outbox, read by store::take_outbox), for one player or everyone; the
//! server takes it every OUTBOX_EVERY_S and keeps the row (delivered).
//! An outbox mail may be one of the game's templates (OutboxMail.template, migration 22): sent as
//! that model with TEXT_ID content (its blanks), so the client shows the template's own text.
//!
//! Every mail that leaves a mailbox is logged ("mail-gone": deleted or expired, with whether it
//! still held items), so a missing mail can be traced.
//!
//! Records: Mails kind 0, id = mail id, MailBriefData.

use super::{Ctx, Game, HandlerResult, Refused, SessionId, inventory, refuse};
use crate::log::unix_now;
use crate::proto::pb::{self, MailContentType, MailOperateType as Op, MailState};
use crate::proto::{Message, Status};
use crate::store::{OutboxMail, System};
use crate::{ensure, log};

/// How often the server looks for queued mail (seconds).
pub const OUTBOX_EVERY_S: u64 = 2;
const DAY: i64 = 86_400;

/// The mails the client is shown.
fn mails(ctx: &Ctx) -> Vec<pb::MailBriefData> {
    let mut all: Vec<pb::MailBriefData> = ctx.player.records(System::Mails, 0);
    all.retain(|m| unknown_item(ctx, m).is_none());
    all
}

/// An item of the mail that the tables lack, if any: the mail is held back.
fn unknown_item(ctx: &Ctx, m: &pb::MailBriefData) -> Option<u32> {
    let whole = m.reward.iter().filter_map(|d| d.main_item.as_ref());
    (whole.map(|i| i.item_id))
        .chain(m.items.iter().map(|i| i.item_id))
        .find(|&item| ctx.data().items.tag(item).is_none())
}

fn withheld(ctx: &Ctx, m: &pb::MailBriefData) -> bool {
    let Some(item) = unknown_item(ctx, m) else {
        return false;
    };
    log!(
        ctx.shared.log,
        "mail-withheld",
        player = ctx.player.id(),
        mail = m.mail_id,
        title = m.title,
        item = item
    );
    true
}

fn put(ctx: &mut Ctx, m: &pb::MailBriefData) {
    ctx.player
        .put_record(System::Mails, 0, m.mail_id.into(), m, &mut ctx.uow);
}

fn has_items(m: &pb::MailBriefData) -> bool {
    !m.reward.is_empty() || !m.items.is_empty()
}

/// Whether the mail holds items not claimed yet.
fn claimable(m: &pb::MailBriefData) -> bool {
    has_items(m) && m.mail_state != MailState::Claimed as i32
}

/// Take a mail out of the mailbox, logged.
fn remove(ctx: &mut Ctx, m: &pb::MailBriefData, why: &str) {
    ctx.player
        .delete_record(System::Mails, 0, m.mail_id.into(), &mut ctx.uow);
    let unclaimed = claimable(m);
    log!(
        ctx.shared.log,
        "mail-gone",
        player = ctx.player.id(),
        mail = m.mail_id,
        title = m.title,
        model = m.model_id,
        why = why,
        unclaimed_items = unclaimed
    );
}

fn expired(m: &pb::MailBriefData, now: i64) -> bool {
    m.overdue_day > 0 && !m.collect_status && now > m.send_time + i64::from(m.overdue_day) * DAY
}

pub fn list(ctx: &mut Ctx, _req: pb::GetMailsReq) -> HandlerResult {
    let now = unix_now();
    let all: Vec<pb::MailBriefData> = ctx.player.records(System::Mails, 0);
    let (gone, mut mails): (Vec<_>, Vec<_>) = all.into_iter().partition(|m| expired(m, now));
    for m in gone {
        remove(ctx, &m, "expired");
    }
    mails.retain(|m| !withheld(ctx, m));
    ctx.reply(&pb::GetMailsRsp {
        status: Status::Ok as i32,
        mails,
    });
    Ok(())
}

/// What a mail gives: its whole items as they are (`reward`: gear keeps its instance and
/// stats, as the exploration bag's leftovers were rolled), then its plain items.
fn contents(m: &pb::MailBriefData) -> Vec<pb::ItemInfo> {
    let plain = m.items.iter().map(|b| {
        inventory::stack_info(b.item_id, 0, b.num) // The bag sets the tag
    });
    m.reward
        .iter()
        .filter_map(|d| d.main_item.clone())
        .chain(plain)
        .collect()
}

fn claim(ctx: &mut Ctx, m: &mut pb::MailBriefData) -> Result<Vec<pb::ItemDetail>, Refused> {
    let got = inventory::grant_rolled(ctx, contents(m))?;
    m.mail_state = MailState::Claimed as i32;
    put(ctx, m);
    Ok(got)
}

pub fn operate(ctx: &mut Ctx, req: pb::OperateMailsReq) -> HandlerResult {
    let op = Op::try_from(req.operate_type).unwrap_or(Op::None);
    let mut rsp = pb::OperateMailsRsp {
        status: Status::Ok as i32,
        operate_type: req.operate_type,
        ..Default::default()
    };
    match op {
        Op::Read | Op::Claim | Op::Collect => {
            let found = mails(ctx).into_iter().find(|m| m.mail_id == req.mail_id);
            let Some(mut m) = found else {
                return refuse(Status::MailNotExist, format!("no mail {}", req.mail_id));
            };
            match op {
                Op::Read if m.mail_state == MailState::Unread as i32 => {
                    m.mail_state = if has_items(&m) {
                        MailState::Unclaim
                    } else {
                        MailState::Readed
                    } as i32;
                    put(ctx, &m);
                }
                Op::Claim => {
                    ensure!(
                        claimable(&m),
                        Status::MailNoReward,
                        "mail {} has nothing to claim",
                        m.mail_id
                    );
                    rsp.claim_result = claim(ctx, &mut m)?;
                }
                Op::Collect => {
                    let kept = mails(ctx).iter().filter(|m| m.collect_status).count();
                    let max = ctx.data().mail_keep_max;
                    ensure!(
                        m.collect_status || kept < max,
                        Status::MailCollectNumLimit,
                        "{kept} mails kept, the mailbox keeps {max}"
                    );
                    m.collect_status = !m.collect_status;
                    rsp.collect_status = m.collect_status;
                    put(ctx, &m);
                }
                _ => {}
            }
            rsp.mails.push(m);
        }
        Op::ClaimAll => {
            let open: Vec<_> = mails(ctx).into_iter().filter(claimable).collect();
            ensure!(!open.is_empty(), Status::MailNoReward, "no mail to claim");
            let mut refused = None;
            for mut m in open {
                match claim(ctx, &mut m) {
                    Ok(got) => {
                        rsp.claim_result.extend(got);
                        rsp.mails.push(m);
                    }
                    Err(why) => refused = refused.or(Some(why)),
                }
            }
            if let Some(why) = refused.filter(|_| rsp.mails.is_empty()) {
                return Err(why);
            }
        }
        Op::DeleteAllReaded => {
            let done = [MailState::Readed as i32, MailState::Claimed as i32];
            for m in mails(ctx) {
                if done.contains(&m.mail_state) && !m.collect_status {
                    remove(ctx, &m, "deleted");
                    rsp.deleted_mail_ids.push(m.mail_id);
                }
            }
        }
        Op::None => {
            return refuse(
                Status::BadReq,
                format!("mail operation {}", req.operate_type),
            );
        }
    }
    ctx.reply(&rsp);
    Ok(())
}

/// The (item, count) of a list as the outbox keeps it ("id:count,id:count").
pub fn items_of(list: &str) -> impl Iterator<Item = (u32, i64)> + '_ {
    list.split(',')
        .filter_map(|s| s.split_once(':'))
        .filter_map(|(i, n)| Some((i.trim().parse().ok()?, n.trim().parse().ok()?)))
        .filter(|&(_, num)| num > 0)
}

/// A server mail as the mailbox keeps it, with `id`.
pub fn brief(out: &OutboxMail, id: u32) -> pb::MailBriefData {
    let items = items_of(&out.items)
        .map(|(item_id, num)| pb::BaseItem { item_id, num })
        .collect();
    let (model_id, content_type) = match out.template {
        // The client shows the template's text, the content filling its blanks (model 11's
        // "2_27", TEXT_ID).
        Some(t) => (t, MailContentType::TextId),
        None => (0, MailContentType::Text),
    };
    pb::MailBriefData {
        mail_id: id,
        model_id,
        mail_state: MailState::Unread as i32,
        sender: out.sender.clone(),
        send_time: unix_now(),
        content_type: content_type as i32,
        title: out.title.clone(),
        content: out.content.clone(),
        overdue_day: out.keep_days,
        items,
        ..Default::default()
    }
}

/// Into an online player's mailbox, with the notice; without one while they are still logging in
/// (the client asks for the mailbox after that).
fn bring(ctx: &mut Ctx, m: pb::MailBriefData) {
    if ctx.session.main_data_sent {
        put_and_notify(ctx, m);
    } else {
        put_quietly(ctx, &m);
    }
}

/// A queued mail to an online player.
pub fn deliver(ctx: &mut Ctx, out: &OutboxMail) {
    let id = next_id(ctx);
    bring(ctx, brief(out, id));
}

/// One of the game's mails (Mail.json) with these items, sent at `when`; none when it would have
/// expired by now. The client shows the template's own text.
pub fn send_template(ctx: &mut Ctx, template: u32, items: &[(u32, i64)], when: i64) {
    let Some(overdue_day) = ctx.data().mails.days_kept(template) else {
        log!(ctx.shared.log, "mail-no-template", template = template);
        return;
    };
    let mail = pb::MailBriefData {
        mail_id: next_id(ctx),
        model_id: template,
        mail_state: MailState::Unread as i32,
        send_time: when,
        content_type: MailContentType::TextId as i32,
        overdue_day,
        items: (items.iter())
            .map(|&(item_id, num)| pb::BaseItem { item_id, num })
            .collect(),
        ..Default::default()
    };
    if !expired(&mail, unix_now()) {
        bring(ctx, mail);
    }
}

/// The id a new mail in the player's mailbox gets.
pub fn next_id(ctx: &Ctx) -> u32 {
    let last = ctx.player.record_ids(System::Mails, 0).into_iter().max();
    last.unwrap_or(0) as u32 + 1
}

/// A mail the server writes into the player's mailbox without telling them (they are leaving;
/// the mailbox lists it at their next login).
pub fn put_quietly(ctx: &mut Ctx, m: &pb::MailBriefData) {
    put(ctx, m);
}

/// A mail the server writes into an online player's mailbox, with ReceiveMailNotice (one held
/// back without).
pub fn put_and_notify(ctx: &mut Ctx, m: pb::MailBriefData) {
    put(ctx, &m);
    if withheld(ctx, &m) {
        return;
    }
    ctx.notify(&pb::ReceiveMailNotice {
        status: Status::Ok as i32,
        mail: Some(m),
        deleted_mail_id: 0,
    });
}

/// Take the queued mail and deliver it: online players now, the others' mailboxes stored.
pub fn take_outbox(game: &mut Game) {
    let store = game.shared.store.clone();
    game.defer(
        async move {
            store
                .call(|db| Ok((db.take_outbox()?, db.player_ids()?)))
                .await
        },
        |game, r| match r {
            Ok((queued, everyone)) => {
                for out in queued {
                    let to = out.player_id.map_or_else(|| everyone.clone(), |p| vec![p]);
                    send(game, &out, &to);
                }
            }
            Err(e) => log!(game.shared.log, "mail-outbox-error", why = e.to_string()),
        },
    );
}

fn send(game: &mut Game, out: &OutboxMail, to: &[u32]) {
    let mut offline = vec![];
    for &pid in to {
        let delivered = game.session_of(pid).and_then(|sid| {
            game.with_ctx(sid, None, |ctx| {
                ctx.request = "mail-outbox";
                deliver(ctx, out);
            })
        });
        if delivered.is_none() {
            offline.push(pid);
        }
    }
    let (store, queued) = (game.shared.store.clone(), out.clone());
    game.defer(
        async move {
            store
                .call(move |db| {
                    let mut stored = Vec::with_capacity(offline.len());
                    for pid in offline {
                        db.add_mail(pid, |id| {
                            let mail = brief(&queued, id);
                            let data = mail.encode_to_vec();
                            stored.push((pid, mail));
                            data
                        })?;
                    }
                    Ok(stored)
                })
                .await
        },
        |game, r| match r {
            Ok(stored) => stored
                .into_iter()
                .for_each(|(pid, m)| keep_up(game, pid, m)),
            Err(e) => log!(game.shared.log, "mail-send-error", why = e.to_string()),
        },
    );
    log!(
        game.shared.log,
        "mail-sent",
        title = out.title,
        players = to.len()
    );
}

/// A mail stored for a player who was away. One who has come in since may lack it: it goes to
/// them now. One whose login is still loading gets it when that is done (`arrived`).
fn keep_up(game: &mut Game, pid: u32, mail: pb::MailBriefData) {
    if let Some(sid) = game.session_of(pid) {
        game.with_ctx(sid, None, |ctx| add_missing(ctx, mail));
    } else if game.sessions.values().any(|s| s.logging_in) {
        game.late_mail.push((pid, mail));
    }
}

/// A player's login is done: the mail stored for them while it was loading.
pub fn arrived(game: &mut Game, sid: SessionId, pid: u32) {
    let (own, others) = std::mem::take(&mut game.late_mail)
        .into_iter()
        .partition::<Vec<_>, _>(|(to, _)| *to == pid);
    if game.sessions.values().any(|s| s.logging_in) {
        game.late_mail = others;
    }
    for (_, mail) in own {
        game.with_ctx(sid, None, |ctx| add_missing(ctx, mail));
    }
}

/// Into the mailbox, unless it was read with the mail in it. Its number may have gone to a newer
/// mail: then it takes the next one.
fn add_missing(ctx: &mut Ctx, mail: pb::MailBriefData) {
    ctx.request = "mail-outbox";
    let own: Option<pb::MailBriefData> = (ctx.player).record(System::Mails, 0, mail.mail_id.into());
    let same = |own: &pb::MailBriefData| {
        (own.send_time, &own.title, &own.content, &own.items)
            == (mail.send_time, &mail.title, &mail.content, &mail.items)
    };
    if own.as_ref().is_some_and(same) {
        return;
    }
    let mail_id = own.map_or(mail.mail_id, |_| next_id(ctx));
    bring(ctx, pb::MailBriefData { mail_id, ..mail });
}
