//! Weapon attachments (game::attachments): granted by quests (a level more each), installed on
//! a battle weapon at the price of the attachment's current level, moved, replaced and removed;
//! the levels that quests owed are paid at login. Requests as the client builds them
//! (INetworkHelper.ReqWeaponInlayAddMsg / ReqWeaponInlayRemoveMsg: the weapon and the
//! attachment's ids).

use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    CHAR, Client, GATHER_TOOL_INSTANCE, game_data, give, held, login, login_pack, next_named,
    reply_named, server_with, update,
};

/// A Slash weapon (EWeaponSystemType 1).
const WEAPON: u32 = 1_000_001;
const AT: u32 = 900;
const SECOND_AT: u32 = 901;
/// General·Health: fits any battle weapon; side quests 301011-301014 give it the first time.
const GENERAL: u32 = 20_001;
/// General·Heal: another for any weapon.
const OTHER_GENERAL: u32 = 20_002;
/// Slash - Damage Boost: Slash weapons only.
const SLASH: u32 = 20_101;
/// Impact·Damage Boost: Impact weapons only; commission 401109 gives it at every finish.
const IMPACT: u32 = 20_201;
const GOLD: u32 = 101;
/// Conductor and Insulation Unit, the install materials.
const CONDUCTOR: u32 = 205;
const INSULATION: u32 = 206;
/// The side quest of quests.rs: field mission 110030, then claim; first reward GENERAL.
const SIDE: u32 = 301_011;
const COMMISSION: u32 = 401_109;
const LAST_LEVEL: u32 = 10;

fn put(
    db: &Db,
    pid: u32,
    item_id: u32,
    tag: pb::EBagItemTag,
    inst: u32,
    item: pb::item_info::Item,
) {
    let info = pb::ItemInfo {
        item_id,
        item_tag: tag as i32,
        item: Some(item),
        ..Default::default()
    };
    db.add_item(pid, item_id, tag as i32, &info.encode_to_vec(), inst, 1)
        .unwrap();
}

/// A Slash weapon strengthened to `level`, worn by `wearer` (0: nobody), naming `attachment`.
fn weapon(db: &Db, pid: u32, instance_id: u32, level: u32, wearer: u32, attachment: u32) {
    let w = pb::WeaponInstance {
        weapon_id: WEAPON,
        instance_id,
        level: 1,
        property_index: 1,
        strength_level: level,
        star: 1,
        wearer_id: wearer,
        inscription1: attachment,
        ..Default::default()
    };
    let kind = pb::item_info::Item::Weapon(w);
    put(db, pid, WEAPON, pb::EBagItemTag::Weapon, instance_id, kind);
}

/// An attachment at `level`, on weapon `on` (0: none).
fn attachment(db: &Db, pid: u32, id: u32, level: u32, on: u32) {
    let x = pb::Inscription {
        inscription_id: id,
        level,
        weapon_instance_id: on,
    };
    let kind = pb::item_info::Item::Inscription(x);
    put(db, pid, id, pb::EBagItemTag::Inscription, 0, kind);
}

/// A quest finished `times` times.
fn finished(db: &Db, pid: u32, quest_id: u32, times: u32) {
    let q = pb::Quest {
        quest_id,
        status: pb::QuestStatus::Finish as i32,
        complete_count: times,
        bonus_times: 1,
        ..Default::default()
    };
    db.put_record(pid, System::Quests, 0, quest_id.into(), &q.encode_to_vec())
        .unwrap();
}

/// Enough gold and materials for any level.
fn rich(db: &Db, pid: u32) {
    give(db, pid, GOLD, 100_000);
    give(db, pid, CONDUCTOR, 100);
    give(db, pid, INSULATION, 100);
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn install(c: &mut Client, weapon_id: u32, id: u32) -> pb::WeaponInscriptionInlaidRsp {
    let req = pb::WeaponInscriptionInlaidReq {
        weapon_instance_id: weapon_id,
        inscription_id: id,
    };
    ask(c, &req).await
}

async fn remove(c: &mut Client, weapon_id: u32) -> pb::WeaponInscriptionRemoveRsp {
    let req = pb::WeaponInscriptionRemoveReq {
        weapon_instance_id: weapon_id,
    };
    ask(c, &req).await
}

/// The attachments in a list of items: id -> (level, weapon).
fn attachments_in(items: &[pb::ItemDetail]) -> Vec<(u32, u32, u32)> {
    let mut out: Vec<_> = (items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .filter_map(|m| match &m.item {
            Some(pb::item_info::Item::Inscription(x)) => {
                Some((x.inscription_id, x.level, x.weapon_instance_id))
            }
            _ => None,
        })
        .collect();
    out.sort();
    out
}

/// The attachments the login bag lists: (id, level, weapon).
fn at_login(frames: &[crate::common::Frame]) -> Vec<(u32, u32, u32)> {
    attachments_in(&login_pack(frames).items)
}

/// The test weapons' attachments as the bag lists them (GetWeaponReq): (instance, inscription1).
async fn weapons(c: &mut Client) -> Vec<(u32, u32)> {
    let r: pb::GetWeaponRsp = ask(c, &pb::GetWeaponReq::default()).await;
    let mut out: Vec<_> = (r.weapons.iter())
        .filter(|w| [AT, SECOND_AT].contains(&w.instance_id))
        .map(|w| (w.instance_id, w.inscription1))
        .collect();
    out.sort();
    out
}

/// The counts a PackNotice gives these items.
fn counts(pack: &pb::PackNotice, items: &[u32]) -> Vec<Option<i64>> {
    let num = |id: u32| {
        (pack.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .find(|m| m.item_id == id)
            .and_then(|m| match &m.item {
                Some(pb::item_info::Item::BaseItem(b)) => Some(b.num),
                _ => None,
            })
    };
    items.iter().map(|id| num(*id)).collect()
}

#[test]
fn the_tables_levels_costs_and_sources() {
    let t = &game_data().attachments;
    assert_eq!(
        t.unlock_level, 3,
        "Reach 3 Stars to unlock Accessory installation"
    );
    let g = t.get(GENERAL).unwrap();
    assert_eq!(g.max_level(), LAST_LEVEL);
    assert_eq!(
        g.cost(1).unwrap(),
        [(GOLD, 1000), (CONDUCTOR, 2)],
        "user: 2 items"
    );
    assert_eq!(g.cost(2).unwrap(), [(GOLD, 1500), (CONDUCTOR, 5)]);
    assert_eq!(
        g.cost(3).unwrap(),
        [(GOLD, 2000), (CONDUCTOR, 8), (INSULATION, 2)],
        "Insulation Units from level 3"
    );
    assert_eq!(
        g.cost(LAST_LEVEL).unwrap(),
        [(GOLD, 10_000), (CONDUCTOR, 29), (INSULATION, 8)]
    );
    assert!(g.cost(0).is_none() && g.cost(LAST_LEVEL + 1).is_none());
    // Every attachment: ten levels at the same prices.
    for id in (20_001..=20_010)
        .chain(20_101..=20_110)
        .chain(20_401..=20_410)
    {
        let a = t.get(id).unwrap_or_else(|| panic!("attachment {id}"));
        assert_eq!(a.costs, g.costs, "attachment {id}");
    }
    assert!(t.get(20_011).is_none() && t.get(0).is_none());
    // Kinds: General fits every battle weapon, the others their own kind only.
    assert!((1..=4).all(|s| g.fits(s)));
    let slash = t.get(SLASH).unwrap();
    assert!(slash.fits(1) && !slash.fits(2) && !slash.fits(4));
    assert!(t.get(IMPACT).unwrap().fits(2) && !t.get(IMPACT).unwrap().fits(1));
    // Sources: 118 field quests the first time, 17 commissions every time, 34 attachments.
    let s = &t.sources;
    assert_eq!(s.len(), 135);
    assert_eq!(s.iter().filter(|x| x.first_only).count(), 118);
    assert!(
        s.iter()
            .filter(|x| !x.first_only)
            .all(|x| x.quest / 1000 == 401)
    );
    let mut given: Vec<u32> = s.iter().map(|x| x.attachment).collect();
    given.sort();
    given.dedup();
    assert_eq!(given.len(), 34);
    let of = |q: u32| -> Vec<(u32, bool)> {
        (s.iter())
            .filter(|x| x.quest == q)
            .map(|x| (x.attachment, x.first_only))
            .collect()
    };
    assert_eq!(of(SIDE), [(GENERAL, true)]);
    assert_eq!(of(301_014), [(GENERAL, true)], "the series' last");
    assert_eq!(of(COMMISSION), [(IMPACT, false)]);
}

/// Installed at level 1's price (1000 gold, 2 Conductors), on a weapon at exactly the slot's
/// strengthening level; the reply names both, the bag's new counts follow; kept over a login.
#[tokio::test]
async fn an_attachment_is_installed_at_its_levels_price() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        weapon(db, pid, AT, 3, 0, 0);
        attachment(db, pid, GENERAL, 1, 0);
        give(db, pid, GOLD, 1500);
        give(db, pid, CONDUCTOR, 3);
        give(db, pid, INSULATION, 5);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let r = install(&mut c, AT, GENERAL).await;
    assert_eq!(r.status, Status::Ok as i32);
    let w: Vec<_> = r
        .weapon_instances
        .iter()
        .map(|w| (w.instance_id, w.inscription1))
        .collect();
    assert_eq!(w, [(AT, GENERAL)]);
    let a: Vec<_> = (r.inscriptions.iter())
        .map(|x| (x.inscription_id, x.level, x.weapon_instance_id))
        .collect();
    assert_eq!(a, [(GENERAL, 1, AT)]);
    assert!(r.items.is_empty());
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(
        counts(&pack, &[GOLD, CONDUCTOR, INSULATION]),
        [Some(500), Some(1), None],
        "level 1 takes no Insulation Units"
    );
    assert_eq!(weapons(&mut c).await, [(AT, GENERAL)]);
    drop(c);
    let (mut c, frames) = login(srv.gate, p, token).await;
    assert_eq!(at_login(&frames), [(GENERAL, 1, AT)]);
    assert_eq!(weapons(&mut c).await, [(AT, GENERAL)]);
    assert_eq!(
        [GOLD, CONDUCTOR, INSULATION].map(|i| held(&frames, i)),
        [500, 1, 5]
    );
}

/// The price is the attachment's current level's: every level's gold and materials, the last
/// level's included (each player holds one attachment at one level).
#[tokio::test]
async fn each_level_has_its_own_price() {
    let levels: Vec<u32> = (1..=LAST_LEVEL).collect();
    let names: Vec<String> = levels.iter().map(|l| format!("p{l}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, ps| {
        for (p, level) in ps.iter().zip(1..) {
            weapon(db, p.player_id, AT, 3, 0, 0);
            attachment(db, p.player_id, GENERAL, level, 0);
            rich(db, p.player_id);
        }
    })
    .await;
    let cfg = game_data().attachments.get(GENERAL).unwrap();
    for ((p, token), level) in players.iter().zip(levels) {
        let (mut c, _) = login(srv.gate, p, token).await;
        let r = install(&mut c, AT, GENERAL).await;
        assert_eq!(r.status, Status::Ok as i32, "level {level}");
        assert_eq!(r.inscriptions[0].level, level, "the level stays");
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        let want: Vec<Option<i64>> = [(GOLD, 100_000), (CONDUCTOR, 100), (INSULATION, 100)]
            .iter()
            .map(|(item, start)| {
                let cost = cfg.cost(level).unwrap().iter().find(|(i, _)| i == item);
                cost.map(|(_, n)| start - n)
            })
            .collect();
        assert_eq!(
            counts(&pack, &[GOLD, CONDUCTOR, INSULATION]),
            want,
            "level {level}"
        );
    }
}

/// Moved from another weapon: that weapon names none now, and the move is paid again.
/// Installed where another sits: the one displaced goes back to the bag, on no weapon.
#[tokio::test]
async fn attachments_move_between_weapons_and_displace_each_other() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        weapon(db, pid, AT, 3, 0, GENERAL);
        weapon(db, pid, SECOND_AT, 5, 0, 0);
        attachment(db, pid, GENERAL, 2, AT);
        attachment(db, pid, OTHER_GENERAL, 1, 0);
        give(db, pid, GOLD, 10_000);
        give(db, pid, CONDUCTOR, 20);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let r = install(&mut c, SECOND_AT, GENERAL).await;
    assert_eq!(r.status, Status::Ok as i32);
    let w: Vec<_> = r
        .weapon_instances
        .iter()
        .map(|w| (w.instance_id, w.inscription1))
        .collect();
    assert_eq!(w, [(SECOND_AT, GENERAL), (AT, 0)], "the weapon it left too");
    let a: Vec<_> = (r.inscriptions.iter())
        .map(|x| (x.inscription_id, x.weapon_instance_id))
        .collect();
    assert_eq!(a, [(GENERAL, SECOND_AT)]);
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(
        counts(&pack, &[GOLD, CONDUCTOR]),
        [Some(8500), Some(15)],
        "level 2's price"
    );
    assert_eq!(weapons(&mut c).await, [(AT, 0), (SECOND_AT, GENERAL)]);

    let r = install(&mut c, SECOND_AT, OTHER_GENERAL).await;
    assert_eq!(r.status, Status::Ok as i32);
    let w: Vec<_> = r
        .weapon_instances
        .iter()
        .map(|w| (w.instance_id, w.inscription1))
        .collect();
    assert_eq!(w, [(SECOND_AT, OTHER_GENERAL)]);
    let a: Vec<_> = (r.inscriptions.iter())
        .map(|x| (x.inscription_id, x.weapon_instance_id))
        .collect();
    assert_eq!(
        a,
        [(OTHER_GENERAL, SECOND_AT), (GENERAL, 0)],
        "the displaced one"
    );
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(counts(&pack, &[GOLD, CONDUCTOR]), [Some(7500), Some(13)]);
    drop(c);
    let (mut c, frames) = login(srv.gate, p, token).await;
    assert_eq!(
        at_login(&frames),
        [(GENERAL, 2, 0), (OTHER_GENERAL, 1, SECOND_AT)]
    );
    assert_eq!(weapons(&mut c).await, [(AT, 0), (SECOND_AT, OTHER_GENERAL)]);
}

/// Every refusal answers BAD_REQ and changes nothing: no weapon or another player's, an
/// attachment unknown or not held, of another weapon kind, on a gathering tool, on a weapon one
/// level below the slot's, on the weapon it is on already.
#[tokio::test]
async fn refused_installs_change_nothing() {
    let (srv, players) = server_with(&["me", "other"], |db, ps| {
        let pid = ps[0].player_id;
        weapon(db, pid, AT, 3, 0, GENERAL);
        weapon(db, pid, SECOND_AT, 2, 0, 0);
        attachment(db, pid, GENERAL, 1, AT);
        attachment(db, pid, IMPACT, 1, 0);
        attachment(db, pid, OTHER_GENERAL, 1, 0);
        rich(db, pid);
        weapon(db, ps[1].player_id, 950, 5, 0, 0);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    for (weapon_id, id, why) in [
        (0, OTHER_GENERAL, "an empty weapon"),
        (123_456, OTHER_GENERAL, "no such weapon"),
        (950, OTHER_GENERAL, "another player's weapon"),
        (AT, 0, "an empty attachment"),
        (AT, 20_011, "no such attachment"),
        (AT, SLASH, "an attachment not held"),
        (AT, IMPACT, "an Impact attachment on a Slash weapon"),
        (GATHER_TOOL_INSTANCE, OTHER_GENERAL, "a gathering tool"),
        (
            SECOND_AT,
            OTHER_GENERAL,
            "strengthening level 2: the slot is locked",
        ),
        (AT, GENERAL, "already on that weapon"),
    ] {
        let r = install(&mut c, weapon_id, id).await;
        assert_eq!(r.status, Status::BadReq as i32, "{why}");
        assert!(
            r.weapon_instances.is_empty() && r.inscriptions.is_empty(),
            "{why}"
        );
    }
    assert!(c.silent(200).await, "no PackNotice: nothing spent");
    assert_eq!(weapons(&mut c).await, [(AT, GENERAL), (SECOND_AT, 0)]);
    drop(c);
    let (_c, frames) = login(srv.gate, p, token).await;
    assert_eq!(
        at_login(&frames),
        [(GENERAL, 1, AT), (OTHER_GENERAL, 1, 0), (IMPACT, 1, 0)]
    );
    assert_eq!(
        [GOLD, CONDUCTOR, INSULATION].map(|i| held(&frames, i)),
        [100_000, 100, 100]
    );
}

/// Too little gold, or materials, by one: ITEM_NOT_ENOUGH, nothing installed or spent.
#[tokio::test]
async fn too_little_gold_or_materials() {
    let (srv, players) = server_with(&["gold", "materials", "insulation"], |db, ps| {
        for p in ps {
            weapon(db, p.player_id, AT, 3, 0, 0);
        }
        let (a, b, c) = (ps[0].player_id, ps[1].player_id, ps[2].player_id);
        attachment(db, a, GENERAL, 1, 0);
        give(db, a, GOLD, 999);
        give(db, a, CONDUCTOR, 2);
        attachment(db, b, GENERAL, 1, 0);
        give(db, b, GOLD, 1000);
        give(db, b, CONDUCTOR, 1);
        attachment(db, c, GENERAL, 3, 0); // Level 3: 2000 gold, 8 Conductors, 2 Insulation
        give(db, c, GOLD, 2000);
        give(db, c, CONDUCTOR, 8);
        give(db, c, INSULATION, 1);
    })
    .await;
    let start = [[999, 2, 0], [1000, 1, 0], [2000, 8, 1]];
    for ((p, token), left) in players.iter().zip(start) {
        let (mut c, _) = login(srv.gate, p, token).await;
        let r = install(&mut c, AT, GENERAL).await;
        assert_eq!(r.status, Status::ItemNotEnough as i32, "{}", p.name);
        assert_eq!(weapons(&mut c).await, [(AT, 0)]);
        drop(c);
        let (_c, frames) = login(srv.gate, p, token).await;
        assert_eq!(at_login(&frames)[0].2, 0, "{}: on no weapon", p.name);
        assert_eq!(
            [GOLD, CONDUCTOR, INSULATION].map(|i| held(&frames, i)),
            left
        );
    }
}

/// Removing is free and leaves the attachment in the bag; a weapon with none is OK too; no
/// weapon or another's: BAD_REQ.
#[tokio::test]
async fn removing_is_free() {
    let (srv, players) = server_with(&["me", "other"], |db, ps| {
        let pid = ps[0].player_id;
        weapon(db, pid, AT, 3, 0, GENERAL);
        weapon(db, pid, SECOND_AT, 3, 0, 0);
        attachment(db, pid, GENERAL, 4, AT);
        give(db, pid, GOLD, 50);
        weapon(db, ps[1].player_id, 950, 3, 0, OTHER_GENERAL);
        attachment(db, ps[1].player_id, OTHER_GENERAL, 1, 950);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    for (weapon_id, want) in [
        (AT, Status::Ok),
        (AT, Status::Ok), // Again: none on it now
        (SECOND_AT, Status::Ok),
        (0, Status::BadReq),
        (950, Status::BadReq),
        (123_456, Status::BadReq),
    ] {
        let r = remove(&mut c, weapon_id).await;
        assert_eq!(r.status, want as i32, "weapon {weapon_id}");
        if want == Status::Ok {
            assert_eq!(r.weapon_instance_id, weapon_id);
        }
    }
    assert!(c.silent(200).await, "no PackNotice: nothing spent");
    assert_eq!(weapons(&mut c).await, [(AT, 0), (SECOND_AT, 0)]);
    drop(c);
    let (_c, frames) = login(srv.gate, p, token).await;
    assert_eq!(at_login(&frames), [(GENERAL, 4, 0)], "its level kept");
    assert_eq!(held(&frames, GOLD), 50);
    let (_c, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        at_login(&frames),
        [(OTHER_GENERAL, 1, 950)],
        "another's untouched"
    );
}

/// On the weapon a team member wears, the scene is told (UPDATE_INSCRIPTION with the
/// character's attachment and level), on install and on removal.
#[tokio::test]
async fn the_scene_sees_the_wearers_attachment() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        weapon(db, pid, AT, 3, CHAR, 0);
        attachment(db, pid, GENERAL, 5, 0);
        rich(db, pid);
        let ch = pb::Character {
            character_id: CHAR,
            level: 10,
            max_level: 20,
            equipment_presets: vec![pb::EquipmentPreset {
                preset_index: 0,
                weapon: AT,
                ..Default::default()
            }],
            ..Default::default()
        };
        db.put_character(pid, CHAR, &ch.encode_to_vec()).unwrap();
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(install(&mut c, AT, GENERAL).await.status, Status::Ok as i32);
    let (who, change) = update(&mut c).await;
    assert_eq!(
        (who, change.action_type),
        (p.player_id, pb::SceneActionType::UpdateInscription as i32)
    );
    let slot = change.player.unwrap().team.unwrap().char1.unwrap();
    assert_eq!(
        (slot.char_id, slot.inscription_id, slot.inscription_lv),
        (CHAR, GENERAL, 5)
    );
    assert_eq!(remove(&mut c, AT).await.status, Status::Ok as i32);
    let (_, change) = update(&mut c).await;
    assert_eq!(
        change.action_type,
        pb::SceneActionType::UpdateInscription as i32
    );
    let slot = change.player.unwrap().team.unwrap().char1.unwrap();
    assert_eq!(
        (slot.char_id, slot.inscription_id, slot.inscription_lv),
        (CHAR, 0, 0)
    );
}

/// Side quest 301011 as quests.rs plays it: its claim gives GENERAL.
async fn finish_side_quest(c: &mut Client) -> pb::ClaimQuestRewardRsp {
    c.send(&pb::AcceptQuestReq {
        quest_id: SIDE,
        ..Default::default()
    })
    .await;
    let r: pb::AcceptQuestRsp = next_named(c, "AcceptQuestRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    for state in [pb::BattleState::Start, pb::BattleState::Finish] {
        c.send(&pb::FlagBattleStateUpdateReq {
            battle_id: 110_030,
            battle_state: state as i32,
            ..Default::default()
        })
        .await;
        next_named(c, "FlagBattleStateUpdateRsp").await;
    }
    c.send(&pb::ClaimQuestRewardReq {
        quest_id: SIDE,
        ..Default::default()
    })
    .await;
    next_named(c, "ClaimQuestRewardRsp").await.msg()
}

/// A quest's attachment: new at level 1 (isNew), one more raises it a level, one more at the
/// last level changes nothing; the reply and the bag show it.
#[tokio::test]
async fn quests_give_attachments_and_levels() {
    let (srv, players) = server_with(&["new", "held", "last"], |db, ps| {
        attachment(db, ps[1].player_id, GENERAL, 3, AT);
        weapon(db, ps[1].player_id, AT, 3, 0, GENERAL);
        attachment(db, ps[2].player_id, GENERAL, LAST_LEVEL, 0);
    })
    .await;
    for ((p, token), want) in players.iter().zip([(1, 0), (4, AT), (LAST_LEVEL, 0)]) {
        let (mut c, _) = login(srv.gate, p, token).await;
        let r = finish_side_quest(&mut c).await;
        assert_eq!(r.status, Status::Ok as i32, "{}", p.name);
        assert_eq!(
            attachments_in(&r.items),
            [(GENERAL, want.0, want.1)],
            "{}: shown as it is now, still on its weapon",
            p.name
        );
        let shown = (r.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .find(|m| m.item_id == GENERAL)
            .unwrap();
        assert_eq!(
            shown.is_new,
            p.name == "new",
            "{}: isNew for a first",
            p.name
        );
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        let in_pack = attachments_in(&pack.items);
        if p.name == "last" {
            assert!(
                in_pack.is_empty(),
                "unchanged at the last level: {in_pack:?}"
            );
        } else {
            assert_eq!(in_pack, [(GENERAL, want.0, want.1)], "{}", p.name);
        }
        drop(c);
        let (_c, frames) = login(srv.gate, p, token).await;
        assert_eq!(
            at_login(&frames),
            [(GENERAL, want.0, want.1)],
            "{}: kept",
            p.name
        );
    }
}

/// At login, quests finished before attachments were granted pay their levels: one per
/// first-time quest finished, one per finish of a commission; an attachment held higher stays
/// (never lowered); quests not finished owe nothing; a second login changes nothing.
#[tokio::test]
async fn finished_quests_owe_their_levels_at_login() {
    let (srv, players) = server_with(&["owed", "higher", "none"], |db, ps| {
        let (a, b, n) = (ps[0].player_id, ps[1].player_id, ps[2].player_id);
        for q in [301_011, 301_012, 301_013] {
            finished(db, a, q, 1);
        }
        finished(db, a, 301_014, 7); // A first reward counts once however often it is done
        finished(db, a, COMMISSION, 2);
        for q in 301_011..=301_014 {
            finished(db, b, q, 1);
        }
        attachment(db, b, GENERAL, 6, 0);
        crate::common::in_progress(db, n, 301_011);
        finished(db, n, 301_012, 0);
    })
    .await;
    let want: [&[(u32, u32, u32)]; 3] =
        [&[(GENERAL, 4, 0), (IMPACT, 2, 0)], &[(GENERAL, 6, 0)], &[]];
    for ((p, token), want) in players.iter().zip(want) {
        let (_c, frames) = login(srv.gate, p, token).await;
        assert_eq!(at_login(&frames), want, "{}", p.name);
        let pack = login_pack(&frames);
        let new: Vec<u32> = (pack.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .filter(|m| m.is_new && m.item_tag == pb::EBagItemTag::Inscription as i32)
            .map(|m| m.item_id)
            .collect();
        assert!(
            new.is_empty(),
            "{}: the login bag shows no isNew: {new:?}",
            p.name
        );
        drop(_c);
        let (_c, frames) = login(srv.gate, p, token).await;
        assert_eq!(at_login(&frames), want, "{}: the second login", p.name);
    }
}
