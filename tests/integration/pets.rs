//! Pets (game::pets): the list in pages, the one that follows its player and who sees it, names.
//! Requests as the client sends them: the list up to index 10000, a change to no pet without an id.

use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow};

use crate::common::{
    Client, auto_join, enter_field, game_data, give_pet, login, login_main, login_pack, next_named,
    reply_named, server_with, try_named,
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
