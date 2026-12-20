//! Riding in another player's vehicle: the passenger's reply and the same message to the others;
//! who may sit where; newcomers are told; passengers get off when the vehicle goes.

use bugfield::proto::{Status, pb};
use bugfield::store::{Db, PlayerRow};

use crate::common::{
    CHAR, Client, GATHER_TOOL_INSTANCE, SECOND, TestServer, auto_join, give_weapon, login,
    mail_titled, next_named, queue_items, reply_named, server_with, try_named,
};

const CAR: u32 = 1_009_001;
const OTHER_CAR: u32 = 1_009_002;
const CAR_INSTANCE: u32 = 91;
const OTHER_CAR_INSTANCE: u32 = 92;
const PLAZA: u32 = 9999;
/// A field chair (seat 0).
const CHAIR: i64 = 12;

/// Every player owns two cars.
fn cars(db: &Db, players: &[PlayerRow]) {
    for p in players {
        give_weapon(db, p.player_id, CAR, CAR_INSTANCE, 100);
        give_weapon(db, p.player_id, OTHER_CAR, OTHER_CAR_INSTANCE, 100);
    }
}

/// The players of a server, logged in and in the same field channel, with their ids.
async fn in_field<const N: usize>(names: [&str; N]) -> (TestServer, [Client; N], [u32; N]) {
    let (srv, players) = server_with(&names, cars).await;
    let mut clients = Vec::new();
    for (p, token) in &players {
        let (mut c, _) = login(srv.gate, p, token).await;
        enter(&mut c).await;
        clients.push(c);
    }
    let ids = std::array::from_fn(|i| players[i].0.player_id);
    let Ok(clients) = clients.try_into() else {
        unreachable!("one client a player")
    };
    (srv, clients, ids)
}

/// Enter the field's public channel: what the player is told of it.
async fn enter(c: &mut Client) -> pb::SceneData {
    auto_join(c, true).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let told = next_named(c, "SceneDataNotice").await;
    told.msg::<pb::SceneDataNotice>().data.unwrap()
}

/// Leave the field for the plaza.
async fn go_home(c: &mut Client) {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: PLAZA,
        ..Default::default()
    })
    .await;
    next_named(c, "SceneDataNotice").await;
}

/// Take a tool in the leader's hand (0: put it away).
async fn hold(c: &mut Client, instance: u32) {
    c.send(&pb::CharacterGatherWeaponUpdateReq {
        character_id: CHAR,
        weapon_id: instance,
    })
    .await;
    let rsp = reply_named(c, "CharacterGatherWeaponUpdateRsp").await;
    assert_eq!(
        rsp.msg::<pb::CharacterGatherWeaponUpdateRsp>().status,
        Status::Ok as i32
    );
}

async fn ask(c: &mut Client, owner: u32, seat_id: i32, is_sit: bool) -> pb::SceneSitVehicleRsp {
    c.send(&pb::SceneSitVehicleReq {
        chair_id: owner,
        seat_id,
        is_sit,
    })
    .await;
    reply_named(c, "SceneSitVehicleRsp").await.msg()
}

async fn get_on(c: &mut Client, owner: u32, seat_id: i32) -> i32 {
    ask(c, owner, seat_id, true).await.status
}

/// Getting off, as the client asks for it: seat 0, whichever the player has.
async fn get_off(c: &mut Client, owner: u32) -> pb::SceneSitVehicleRsp {
    ask(c, owner, 0, false).await
}

async fn sit_on_chair(c: &mut Client, is_sit: bool) -> i32 {
    c.send(&pb::SceneSitChairReq {
        chair_id: CHAIR,
        seat_id: 0,
        is_sit,
    })
    .await;
    let rsp = reply_named(c, "SceneSitChairRsp").await;
    rsp.msg::<pb::SceneSitChairRsp>().status
}

/// What a player is told of another's riding.
async fn told(c: &mut Client) -> pb::SceneSitVehicleRsp {
    next_named(c, "SceneSitVehicleRsp").await.msg()
}

fn seated(player_id: u32, owner: u32, seat_id: i32, is_sit: bool) -> pb::SceneSitVehicleRsp {
    pb::SceneSitVehicleRsp {
        status: Status::Ok as i32,
        player_id,
        chair_id: owner,
        seat_id,
        is_sit,
    }
}

/// (owner, seat, passenger) of every ride a player is told of on entering.
fn rides(data: &pb::SceneData) -> Vec<(u32, i32, u32)> {
    let mut all: Vec<_> = (data.vehicle_info_list.iter())
        .flat_map(|v| v.seat_info.iter().map(|(seat, p)| (v.chair_id, *seat, *p)))
        .collect();
    all.sort_unstable();
    all
}

#[tokio::test]
async fn everyone_sees_who_rides_where() {
    let (_srv, [mut owner, mut rider, mut watcher, mut late], [o, r, ..]) =
        in_field(["owner", "rider", "watcher", "late"]).await;
    go_home(&mut late).await;
    hold(&mut owner, CAR_INSTANCE).await;

    let on = seated(r, o, 1, true);
    assert_eq!(ask(&mut rider, o, 1, true).await, on);
    assert_eq!(told(&mut owner).await, on);
    assert_eq!(told(&mut watcher).await, on);

    assert_eq!(rides(&enter(&mut late).await), [(o, 1, r)]);

    // The seat the player had is named, not the one asked for.
    let off = seated(r, o, 1, false);
    assert_eq!(get_off(&mut rider, o).await, off);
    for c in [&mut owner, &mut watcher, &mut late] {
        assert_eq!(told(c).await, off);
    }
    // Once more: OK, and nothing for the others.
    assert_eq!(get_off(&mut rider, o).await, seated(r, o, 0, false));
    assert!(
        try_named(&mut watcher, "SceneSitVehicleRsp", 200)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn the_others_are_told_which_vehicle_is_out() {
    let (_srv, [mut owner, mut watcher, mut late], [o, ..]) =
        in_field(["owner", "watcher", "late"]).await;
    go_home(&mut late).await;
    // Another tool is no vehicle.
    for (instance, vehicle) in [
        (CAR_INSTANCE, CAR),
        (GATHER_TOOL_INSTANCE, 0),
        (OTHER_CAR_INSTANCE, OTHER_CAR),
        (0, 0),
        (CAR_INSTANCE, CAR),
    ] {
        hold(&mut owner, instance).await;
        let change = loop {
            let notice = next_named(&mut watcher, "ServerSceneSyncDataNotice").await;
            let data = notice.msg::<pb::ServerSceneSyncDataNotice>().data;
            let equip = (data.into_iter().filter(|d| d.player_id == o))
                .flat_map(|d| d.server_data)
                .find(|s| s.action_type == pb::SceneActionType::UpdateEquip as i32);
            if let Some(change) = equip {
                break change.player.unwrap();
            }
        };
        assert_eq!(change.vehicle_item_id, vehicle, "holding {instance}");
    }
    let shown = enter(&mut late).await.players;
    let card = shown.iter().find(|p| p.player_id == o).unwrap();
    assert_eq!(card.vehicle_item_id, CAR);
}

#[tokio::test]
async fn refused_seats() {
    let (_srv, [mut owner, mut rider, mut other, mut late], [o, r, third, _]) =
        in_field(["owner", "rider", "other", "late"]).await;
    go_home(&mut late).await;
    let gone = Status::PlayerChairRemoved as i32;
    assert_eq!(get_on(&mut rider, o, 0).await, gone, "no vehicle out");
    hold(&mut owner, GATHER_TOOL_INSTANCE).await;
    assert_eq!(get_on(&mut rider, o, 0).await, gone, "another tool");
    hold(&mut owner, CAR_INSTANCE).await;

    for (owner, seat, want) in [
        (0, 0, Status::BadReq),
        (o, -1, Status::BadReq),
        (o, 3, Status::BadReq),
        (999_999, 0, Status::PlayerChairRemoved),
    ] {
        assert_eq!(
            get_on(&mut rider, owner, seat).await,
            want as i32,
            "seat {seat} of {owner}"
        );
    }
    assert_eq!(get_off(&mut rider, 0).await.status, Status::BadReq as i32);

    let ok = Status::Ok as i32;
    assert_eq!(get_on(&mut rider, o, 2).await, ok, "the last seat");
    for (seat, want) in [(2, Status::ChairLoop), (1, Status::PlayerSitOtherChair)] {
        assert_eq!(get_on(&mut rider, o, seat).await, want as i32);
    }
    assert_eq!(
        get_on(&mut other, o, 2).await,
        Status::ChairSeatTaken as i32
    );
    assert_eq!(get_on(&mut other, o, 1).await, ok, "the seat beside");

    // Nothing refused changed who rides where.
    assert_eq!(rides(&enter(&mut late).await), [(o, 1, third), (o, 2, r)]);
}

#[tokio::test]
async fn a_chair_or_a_vehicle_not_both() {
    let (_srv, [mut owner, mut rider], [o, _]) = in_field(["owner", "rider"]).await;
    hold(&mut owner, CAR_INSTANCE).await;
    let (ok, elsewhere) = (Status::Ok as i32, Status::PlayerSitOtherChair as i32);

    assert_eq!(sit_on_chair(&mut rider, true).await, ok);
    assert_eq!(get_on(&mut rider, o, 0).await, elsewhere);
    assert_eq!(sit_on_chair(&mut rider, false).await, ok);

    assert_eq!(get_on(&mut rider, o, 0).await, ok);
    assert_eq!(sit_on_chair(&mut rider, true).await, elsewhere);
    assert_eq!(get_off(&mut rider, o).await.status, ok);
    assert_eq!(sit_on_chair(&mut rider, true).await, ok);
}

#[tokio::test]
async fn vehicles_never_carry_each_other() {
    let (_srv, [mut a, mut b, mut c], [ia, ib, ic]) = in_field(["a", "b", "c"]).await;
    for x in [&mut a, &mut b, &mut c] {
        hold(x, CAR_INSTANCE).await;
    }
    let (ok, carried) = (Status::Ok as i32, Status::ChairLoop as i32);
    assert_eq!(get_on(&mut a, ia, 0).await, carried, "their own");
    assert_eq!(get_on(&mut a, ib, 0).await, ok);
    assert_eq!(get_on(&mut b, ia, 0).await, carried, "their passenger's");
    assert_eq!(get_on(&mut b, ic, 0).await, ok);
    assert_eq!(
        get_on(&mut c, ia, 0).await,
        carried,
        "a passenger's passenger's"
    );
    // Once the loop is open again, they may.
    assert_eq!(get_off(&mut a, ib).await.status, ok);
    assert_eq!(get_on(&mut c, ia, 0).await, ok);
}

#[tokio::test]
async fn passengers_get_off_when_the_vehicle_goes() {
    for how in ["put away", "swapped", "another leader", "left", "gone"] {
        let (_srv, [mut owner, mut rider, mut watcher], [o, r, _]) =
            in_field(["owner", "rider", "watcher"]).await;
        hold(&mut owner, CAR_INSTANCE).await;
        assert_eq!(get_on(&mut rider, o, 1).await, Status::Ok as i32);
        assert_eq!(told(&mut watcher).await, seated(r, o, 1, true));
        match how {
            "put away" => hold(&mut owner, 0).await,
            "swapped" => hold(&mut owner, OTHER_CAR_INSTANCE).await,
            "another leader" => {
                owner
                    .send(&pb::UpdateTeamReq {
                        char1: SECOND,
                        char2: CHAR,
                        char3: 0,
                    })
                    .await
            }
            "left" => go_home(&mut owner).await,
            _ => drop(owner),
        }
        let off = seated(r, o, 1, false);
        assert_eq!(told(&mut rider).await, off, "{how}");
        assert_eq!(told(&mut watcher).await, off, "{how}");
        // The client asks to get off as well.
        assert_eq!(
            get_off(&mut rider, o).await.status,
            Status::Ok as i32,
            "{how}"
        );
        assert_eq!(
            sit_on_chair(&mut rider, true).await,
            Status::Ok as i32,
            "{how}"
        );
    }
}

/// A change that leaves the vehicle out (the second character's tool) leaves them seated.
#[tokio::test]
async fn passengers_stay_while_the_vehicle_does() {
    let (_srv, [mut owner, mut rider], [o, _]) = in_field(["owner", "rider"]).await;
    hold(&mut owner, CAR_INSTANCE).await;
    assert_eq!(get_on(&mut rider, o, 0).await, Status::Ok as i32);
    owner
        .send(&pb::CharacterGatherWeaponUpdateReq {
            character_id: SECOND,
            weapon_id: GATHER_TOOL_INSTANCE,
        })
        .await;
    reply_named(&mut owner, "CharacterGatherWeaponUpdateRsp").await;
    assert_eq!(get_on(&mut rider, o, 0).await, Status::ChairLoop as i32);
}

#[tokio::test]
async fn a_passenger_who_leaves_frees_the_seat() {
    let (_srv, [mut owner, mut rider, mut other], [o, ..]) =
        in_field(["owner", "rider", "other"]).await;
    hold(&mut owner, CAR_INSTANCE).await;
    assert_eq!(get_on(&mut rider, o, 0).await, Status::Ok as i32);
    go_home(&mut rider).await;
    assert_eq!(get_on(&mut other, o, 0).await, Status::Ok as i32);
    // From another channel the vehicle is out of reach.
    assert_eq!(
        get_on(&mut rider, o, 1).await,
        Status::PlayerChairRemoved as i32
    );
}

/// A vehicle claimed from a mail is there at once: the bag's notice shows it whole, the player
/// can choose it and drive it, and another gets in, all without a new login. A player's first
/// vehicle is chosen by itself; one with a vehicle keeps theirs until they choose.
#[tokio::test]
async fn a_vehicle_from_a_mail_drives_at_once() {
    let (srv, players) = server_with(&["first", "another", "passenger"], |db, rows| {
        give_weapon(db, rows[1].player_id, CAR, CAR_INSTANCE, 100);
        queue_items(db, "A car", &format!("{OTHER_CAR}:1"));
    })
    .await;
    let (mut passenger, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    enter(&mut passenger).await;
    for ((p, token), has_one) in players[..2].iter().zip([false, true]) {
        let (mut c, _) = login(srv.gate, p, token).await;
        enter(&mut c).await;
        let mail = mail_titled(&mut c, "A car").await;
        c.send(&pb::OperateMailsReq {
            operate_type: pb::MailOperateType::Claim as i32,
            mail_id: mail.mail_id,
        })
        .await;
        if !has_one {
            let told = next_named(&mut c, "CharacterAppearanceUpdateNotice").await;
            let told = told.msg::<pb::CharacterAppearanceUpdateNotice>();
            assert_ne!(told.appearance.unwrap().vehicle_instance_id, 0);
        }
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        let car = (pack.items.iter())
            .filter_map(|d| d.main_item.as_ref()?.item.as_ref())
            .find_map(|i| match i {
                pb::item_info::Item::Weapon(w) if w.weapon_id == OTHER_CAR => Some(w.clone()),
                _ => None,
            })
            .expect("the car, whole");

        assert!(car.instance_id != 0 && car.durability > 0, "{car:?}");

        let asked = pb::CharacterAppearance {
            vehicle_instance_id: car.instance_id,
            ..Default::default()
        };
        c.send(&pb::UpdateCharacterAppearanceReq {
            char_id: CHAR,
            appearance: Some(asked),
        })
        .await;
        let chosen = reply_named(&mut c, "UpdateCharacterAppearanceRsp").await;
        let chosen = chosen.msg::<pb::UpdateCharacterAppearanceRsp>();
        assert_eq!(
            (chosen.status, chosen.appearance),
            (Status::Ok as i32, Some(asked)),
            "has one: {has_one}"
        );
        hold(&mut c, car.instance_id).await;
        let sat = get_on(&mut passenger, p.player_id, 0).await;
        assert_eq!(sat, Status::Ok as i32, "has one: {has_one}");
        get_off(&mut passenger, p.player_id).await;
    }
}
