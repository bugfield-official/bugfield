//! Pets (game::pets): the list in pages, the one that follows its player and who sees it, names,
//! catching and releasing.
//! Requests as the client sends them: the list up to index 10000, a change to no pet without an id.

use bugfield::config::{PetSettings, Settings};
use bugfield::proto::pb::item_info::Item as Kind;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow};

use crate::aberrant_fields::{FIELD, enter};
use crate::common::{
    Client, auto_join, enter_field, game_data, give, give_pet, held_in, login, login_main,
    login_pack, next_named, reply_named, server_on_settings, server_with, settings, try_named,
};

const PUP: u32 = 200_001_205;
const PUFFER: u32 = 200_001_014;
const ALL: u32 = 10_000;
const OK: i32 = Status::Ok as i32;
const NOT_FOUND: i32 = Status::PetNotFound as i32;

/// The first player has three pets, numbered as they were caught; the second has number 9.
fn pets(db: &Db, players: &[PlayerRow]) {
    let owner = players[0].player_id;
    give_pet(db, owner, PUP, 3, "");
    give_pet(db, owner, PUFFER, 1, "Spike");
    give_pet(db, owner, PUP, 2, "Custard");
    if let Some(other) = players.get(1) {
        give_pet(db, other.player_id, PUP, 9, "Other");
    }
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn list(c: &mut Client, start_index: u32, end_index: u32) -> pb::GetPetRsp {
    ask(
        c,
        &pb::GetPetReq {
            start_index,
            end_index,
        },
    )
    .await
}

/// ChangePetReq: the status and the pet the reply names.
async fn follow(c: &mut Client, pet_instance_id: u32) -> (i32, u32) {
    let r: pb::ChangePetRsp = ask(c, &pb::ChangePetReq { pet_instance_id }).await;
    (r.status, r.pet_instance_id)
}

async fn rename(c: &mut Client, pet_instance_id: u32, name: &str) -> pb::PetRenameRsp {
    let name = name.into();
    ask(
        c,
        &pb::PetRenameReq {
            pet_instance_id,
            name,
        },
    )
    .await
}

/// The next change of a pet the player is told of: whose, which pet and its name. None when
/// nothing more comes.
async fn told(c: &mut Client) -> Option<(u32, u32, String)> {
    while let Some(f) = try_named(c, "ServerSceneSyncDataNotice", 300).await {
        for d in f.msg::<pb::ServerSceneSyncDataNotice>().data {
            let of_pet = pb::SceneActionType::UpdataPet as i32;
            if let Some(s) = (d.server_data.into_iter()).find(|s| s.action_type == of_pet) {
                let seen = s.player.unwrap_or_default();
                return Some((d.player_id, seen.pet_item_id, seen.pet_name));
            }
        }
    }
    None
}

fn numbers(r: &pb::GetPetRsp) -> Vec<u32> {
    r.pets.iter().map(|p| p.instance_id).collect()
}

#[tokio::test]
async fn the_list_comes_in_pages_as_they_were_caught() {
    let (srv, players) = server_with(&["owner", "other", "none"], pets).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (start, end, want, ended) in [
        (0, ALL, vec![1, 2, 3], 3),
        (0, 3, vec![1, 2, 3], 3),
        (0, 2, vec![1, 2], 2),
        (1, 2, vec![2], 2),
        (2, ALL, vec![3], 3),
        (3, ALL, vec![], 3),
        (7, ALL, vec![], 3),
        (2, 1, vec![], 1),
        (0, 0, vec![], 0),
    ] {
        let r = list(&mut c, start, end).await;
        assert_eq!(
            (r.status, numbers(&r), r.total_num, r.end_index),
            (OK, want, 3, ended),
            "{start} to {end}"
        );
    }
    let first = list(&mut c, 0, 1).await.pets.remove(0);
    assert_eq!((first.item_id, first.name.as_str()), (PUFFER, "Spike"));

    let (mut none, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    let r = list(&mut none, 0, ALL).await;
    assert_eq!((r.status, r.pets.len(), r.total_num), (OK, 0, 0));
}

/// The login bag leaves the pets to the list; the notice of how many fit comes right before the
/// closed modules'.
#[tokio::test]
async fn login_tells_the_storage_and_leaves_the_pets_out() {
    let (srv, players) = server_with(&["owner"], pets).await;
    let (_c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let pack = login_pack(&frames);
    assert!(!pack.items.is_empty());
    let pet = pb::EBagItemTag::Pet as i32;
    let in_bag = (pack.items.iter()).filter(|d| d.main_item.as_ref().unwrap().item_tag == pet);
    assert_eq!(in_bag.count(), 0);

    let at = |name: &str| frames.iter().position(|f| f.name == name).expect("sent");
    let storage = at("PetWarehouseLimitNotice");
    assert_eq!(storage + 1, at("ModuleCloseNotice"));
    let storage: pb::PetWarehouseLimitNotice = frames[storage].msg();
    assert_eq!((storage.status, storage.warehouse_limit), (OK, 100));
}

/// The player and whoever sees them are told of the pet, its name only when it has one; someone
/// coming later finds it on the player's card, and it still follows after a new login.
#[tokio::test]
async fn a_pet_follows_and_everyone_sees_it() {
    let (srv, players) = server_with(&["owner", "watcher", "later"], pets).await;
    let owner = players[0].0.player_id;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (channel, _) = enter_field(&mut c).await;
    let (mut watcher, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(enter_field(&mut watcher).await.0, channel);

    for (number, pet, name) in [(2, PUP, "Custard"), (3, PUP, ""), (1, PUFFER, "Spike")] {
        assert_eq!(follow(&mut c, number).await, (OK, number));
        let seen = Some((owner, pet, name.to_string()));
        assert_eq!(told(&mut c).await, seen, "the player, pet {number}");
        assert_eq!(told(&mut watcher).await, seen, "the watcher, pet {number}");
    }
    assert_eq!(follow(&mut c, 1).await, (OK, 1), "the same one again");
    assert_eq!(told(&mut watcher).await, None, "nothing changed");

    let (mut later, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    auto_join(&mut later, true).await;
    let enter = pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    };
    later.send(&enter).await;
    let scene: pb::SceneDataNotice = next_named(&mut later, "SceneDataNotice").await.msg();
    let cards = scene.data.unwrap().players;
    let card = cards.iter().find(|p| p.player_id == owner).expect("a card");
    assert_eq!(
        (card.pet_item_id, card.pet_name.as_str()),
        (PUFFER, "Spike")
    );

    drop(c);
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(main.pet_instance_id, 1, "kept");
    assert_eq!(follow(&mut c, 0).await, (OK, 0));
    assert_eq!(told(&mut c).await, Some((owner, 0, String::new())), "away");
    drop(c);
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(main.pet_instance_id, 0);
}

/// A number the player has no pet under, another player's among them: refused, and the pet that
/// follows stays.
#[tokio::test]
async fn only_ones_own_pet_follows() {
    let (srv, players) = server_with(&["owner", "other"], pets).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(follow(&mut c, 2).await, (OK, 2));
    assert!(told(&mut c).await.is_some());
    for number in [4, 9, u32::MAX] {
        assert_eq!(follow(&mut c, number).await.0, NOT_FOUND, "{number}");
    }
    assert_eq!(told(&mut c).await, None);
    drop(c);
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(main.pet_instance_id, 2);
}

/// A new name is in the reply and the list, and stays. Others are told when that pet follows
/// the player, and only then.
#[tokio::test]
async fn pets_are_renamed() {
    let (srv, players) = server_with(&["owner"], pets).await;
    let owner = players[0].0.player_id;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let longest = "布".repeat(game_data().new_player.name_max);
    for (number, name) in [(1, "PupPup"), (2, "Pudding"), (3, longest.as_str())] {
        let r = rename(&mut c, number, name).await;
        assert_eq!(
            (r.status, r.pet_instance_id, r.name.as_str()),
            (OK, number, name)
        );
    }
    assert_eq!(told(&mut c).await, None, "none follows");

    assert_eq!(follow(&mut c, 2).await, (OK, 2));
    assert_eq!(told(&mut c).await, Some((owner, PUP, "Pudding".into())));
    assert_eq!(rename(&mut c, 2, "Flan").await.status, OK);
    assert_eq!(told(&mut c).await, Some((owner, PUP, "Flan".into())));

    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let names: Vec<String> = (list(&mut c, 0, ALL).await.pets.into_iter())
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["PupPup", "Flan", longest.as_str()]);
}

#[tokio::test]
async fn names_that_are_refused() {
    let (srv, players) = server_with(&["owner", "other"], pets).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let before = list(&mut c, 0, ALL).await.encode_to_vec();
    let too_long = "x".repeat(game_data().new_player.name_max + 1);
    for (number, name, status) in [
        (0, "Name", Status::PetNotFound),
        (9, "Name", Status::PetNotFound),
        (1, "", Status::IllegalLen),
        (1, "   ", Status::IllegalChar),
        (1, " Pudding", Status::IllegalChar),
        (1, "Pudding ", Status::IllegalChar),
        (1, "Pud ding", Status::IllegalChar),
        (1, "布\u{3000}丁", Status::IllegalChar),
        (1, too_long.as_str(), Status::IllegalLen),
        (1, "a\nb", Status::IllegalChar),
    ] {
        let r = rename(&mut c, number, name).await;
        assert_eq!(r.status, status as i32, "pet {number}, {name:?}");
    }
    assert_eq!(list(&mut c, 0, ALL).await.encode_to_vec(), before);
}

/// The monster the Pudding Pup is, one that can't be caught, and the towers.
const PUP_MONSTER: u32 = 1205;
const NO_PET: u32 = 1001;
const BASIC: u32 = 200_100_001;
const QUANTUM: u32 = 200_100_007;
const TOWERS: std::ops::RangeInclusive<u32> = BASIC..=QUANTUM;

/// Every tower but the Quantum one catches `percent` times in 100, whatever the health.
fn odds(percent: f64) -> Settings {
    let same = (percent, percent);
    Settings {
        pets: PetSettings {
            basic: same,
            in_season: same,
            off_season: same,
            standard: same,
            ..Default::default()
        },
        ..settings()
    }
}

fn capture_of(monster_id: u32, catcher_id: u32) -> pb::PetCaptureReq {
    pb::PetCaptureReq {
        monster_id,
        hp: 60,
        max_hp: 100,
        catcher_id,
        ..Default::default()
    }
}

/// PetCaptureReq: the reply, and the bag's change when one follows.
async fn capture(
    c: &mut Client,
    req: &pb::PetCaptureReq,
) -> (pb::PetCaptureRsp, Option<pb::PackNotice>) {
    let r = ask(c, req).await;
    let pack = try_named(c, "PackNotice", 300).await.map(|f| f.msg());
    (r, pack)
}

fn pet_in(d: &pb::ItemDetail) -> Option<&pb::PetInstance> {
    match d.main_item.as_ref()?.item.as_ref()? {
        Kind::Pet(p) => Some(p),
        _ => None,
    }
}

async fn release(c: &mut Client, ids: &[u32]) -> pb::PetDecomposeRsp {
    let pet_instance_ids = ids.to_vec();
    ask(c, &pb::PetDecomposeReq { pet_instance_ids }).await
}

/// Caught: the whole pet in the reply and in the bag's notice, with one tower less; it is in the
/// list, and still there after a new login.
#[tokio::test]
async fn a_monster_is_caught() {
    let towers = |db: &Db, players: &[PlayerRow]| {
        pets(db, players);
        TOWERS.for_each(|t| give(db, players[0].player_id, t, 3));
    };
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["owner"],
        odds(100.0),
        towers,
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let data = game_data();
    for (number, tower) in (4..).zip(TOWERS) {
        let (r, pack) = capture(&mut c, &capture_of(PUP_MONSTER, tower)).await;
        assert_eq!((r.status, r.success, r.items.len()), (OK, true, 1));
        let pet = pet_in(&r.items[0]).expect("a pet").clone();
        assert_eq!(
            (pet.item_id, pet.instance_id, pet.level, pet.catch_scene_id),
            (PUP, number, 1, 1)
        );
        assert!(pet.name.is_empty() && pet.catch_time > 0 && pet.size > 0 && pet.weight > 0);
        assert!(data.pets.natures.contains(&pet.nature_id));
        let grade = (data.pets.grades.iter()).position(|&g| g == pet.integrity_id);
        let (stats, values) = data.pets.grade_stats(grade.expect("a grade"));
        assert_eq!(pet.integrity.len(), stats);
        assert!(pet.integrity.iter().all(|s| values.contains(&s.value)));

        let pack = pack.expect("the bag's change");
        assert_eq!(pack.items.iter().find_map(pet_in), Some(&pet));
        assert_eq!(held_in(&pack, tower), 2);
    }
    let caught = list(&mut c, 0, ALL).await.pets;
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let kept = list(&mut c, 0, ALL).await.pets;
    assert_eq!((kept.len(), &kept), (10, &caught));
}

/// Escaped: a plain OK, the tower gone all the same. The Quantum tower never fails.
#[tokio::test]
async fn a_monster_escapes() {
    let towers = |db: &Db, players: &[PlayerRow]| {
        TOWERS.for_each(|t| give(db, players[0].player_id, t, 1));
    };
    let (srv, players) =
        server_on_settings(Db::open_in_memory().unwrap(), &["owner"], odds(0.0), towers).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    for tower in TOWERS {
        let (r, pack) = capture(&mut c, &capture_of(PUP_MONSTER, tower)).await;
        let caught = tower == QUANTUM;
        assert_eq!((r.status, r.success), (OK, caught), "tower {tower}");
        assert_eq!(r.items.len(), usize::from(caught));
        let pack = pack.expect("the tower is spent");
        assert_eq!(held_in(&pack, tower), 0);
        let (again, pack) = capture(&mut c, &capture_of(PUP_MONSTER, tower)).await;
        assert_eq!(again.status, Status::ItemNotEnough as i32);
        assert!(pack.is_none());
    }
    assert_eq!(list(&mut c, 0, ALL).await.total_num, 1);
}

#[tokio::test]
async fn captures_that_are_refused() {
    let one_tower = |db: &Db, players: &[PlayerRow]| {
        give(db, players[0].player_id, BASIC, 1);
        give(db, players[0].player_id, 101, 1);
    };
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["owner"],
        odds(100.0),
        one_tower,
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let good = capture_of(PUP_MONSTER, BASIC);
    for (req, status) in [
        (pb::PetCaptureReq::default(), Status::CfgNotFound),
        (capture_of(NO_PET, BASIC), Status::CfgNotFound),
        (capture_of(u32::MAX, BASIC), Status::CfgNotFound),
        (capture_of(PUP_MONSTER, 0), Status::CfgNotFound),
        (capture_of(PUP_MONSTER, 101), Status::CfgNotFound),
        (capture_of(PUP_MONSTER, QUANTUM), Status::ItemNotEnough),
        (
            pb::PetCaptureReq {
                max_hp: 0,
                hp: 0,
                ..good
            },
            Status::BadReq,
        ),
        (pb::PetCaptureReq { hp: 101, ..good }, Status::BadReq),
    ] {
        let (r, pack) = capture(&mut c, &req).await;
        assert_eq!((r.status, r.success), (status as i32, false), "{req:?}");
        assert!(r.items.is_empty() && pack.is_none(), "{req:?}");
    }
    assert_eq!(list(&mut c, 0, ALL).await.total_num, 0);
    let (r, pack) = capture(&mut c, &good).await;
    assert!(r.success, "the tower was still there");
    assert_eq!(held_in(&pack.unwrap(), BASIC), 0);
}

/// With 99 pets one more fits; with 100 the tower stays.
#[tokio::test]
async fn a_full_storage_catches_nothing() {
    let nearly_full = |db: &Db, players: &[PlayerRow]| {
        let owner = players[0].player_id;
        (1..=99).for_each(|n| give_pet(db, owner, PUP, n, ""));
        give(db, owner, BASIC, 2);
    };
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["owner"],
        odds(100.0),
        nearly_full,
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let req = capture_of(PUP_MONSTER, BASIC);
    assert!(capture(&mut c, &req).await.0.success);
    let (r, pack) = capture(&mut c, &req).await;
    assert_eq!((r.status, r.success), (Status::PetGridFull as i32, false));
    assert!(pack.is_none());
    assert_eq!(release(&mut c, &[1]).await.status, OK);
    let (r, _) = capture(&mut c, &req).await;
    assert!(r.success, "room again, and the tower was kept");
}

#[tokio::test]
async fn no_monster_is_caught_in_a_dungeon() {
    let tower = |db: &Db, players: &[PlayerRow]| give(db, players[0].player_id, BASIC, 1);
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["owner"],
        odds(100.0),
        tower,
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter(&mut c, FIELD).await;
    let (r, pack) = capture(&mut c, &capture_of(PUP_MONSTER, BASIC)).await;
    assert_eq!((r.status, r.success), (Status::BadReq as i32, false));
    assert!(pack.is_none());
}

/// Each released pet gives 1 to 4 of every material of its kind; the numbers of those gone are
/// not given again, and only a pet that followed is told to others.
#[tokio::test]
async fn pets_are_released() {
    let prepare = |db: &Db, players: &[PlayerRow]| {
        pets(db, players);
        give(db, players[0].player_id, BASIC, 1);
    };
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["owner"],
        odds(100.0),
        prepare,
    )
    .await;
    let owner = players[0].0.player_id;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    assert_eq!(follow(&mut c, 1).await, (OK, 1));
    assert!(told(&mut c).await.is_some());

    let r = release(&mut c, &[3, 2, 3]).await;
    assert_eq!((r.status, r.pet_instance_ids), (OK, vec![2, 3]));
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    let got: Vec<(u32, i64)> = (r.items.iter())
        .map(|d| match d.main_item.as_ref().unwrap().item.as_ref() {
            Some(Kind::BaseItem(b)) => (b.item_id, b.num),
            other => panic!("{other:?}"),
        })
        .collect();
    let materials: Vec<u32> = got.iter().map(|g| g.0).collect();
    assert_eq!(materials, [200_101_002, 200_101_003], "a rare pet's");
    for (item, n) in got {
        assert!((2..=8).contains(&n), "{n} of {item} for two pets");
        assert_eq!(held_in(&pack, item), n);
    }
    assert_eq!(told(&mut c).await, None, "the one that follows stays");

    assert_eq!(release(&mut c, &[1]).await.status, OK);
    assert_eq!(told(&mut c).await, Some((owner, 0, String::new())));
    assert_eq!(list(&mut c, 0, ALL).await.total_num, 0);
    let (r, _) = capture(&mut c, &capture_of(PUP_MONSTER, BASIC)).await;
    let first_free = pet_in(&r.items[0]).unwrap().instance_id;
    drop(c);
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(main.pet_instance_id, 0);
    assert_eq!(numbers(&list(&mut c, 0, ALL).await), [first_free]);
}

/// Nobody's pet among them, or another player's: every one stays. Nothing asked, nothing done.
#[tokio::test]
async fn releases_that_change_nothing() {
    let (srv, players) = server_with(&["owner", "other"], pets).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (ids, status) in [
        (&[][..], OK),
        (&[0], NOT_FOUND),
        (&[9], NOT_FOUND),
        (&[1, 2, 4], NOT_FOUND),
    ] {
        let r = release(&mut c, ids).await;
        assert_eq!((r.status, r.items.len()), (status, 0), "{ids:?}");
        assert!(r.pet_instance_ids.is_empty(), "{ids:?}");
    }
    assert_eq!(numbers(&list(&mut c, 0, ALL).await), [1, 2, 3]);
}
