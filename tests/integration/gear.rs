//! What characters wear (game::gear), with CharacterEquipUpdateReq as the client sends it: the
//! whole preset, armor by slot, posters by index.

use bugfield::proto::{Message, Status, pb};
use bugfield::store::Db;

use crate::common::{
    BATTLE_WEAPON_INSTANCE, CHAR, Client, GATHER_TOOL_INSTANCE, SECOND, game_data, give_armor,
    login, server_with,
};

/// Common::stock_player's armor: instances 100-104 (head pieces), the first worn by CHAR.
const WORN_ARMOR: u32 = 100;
/// A chest piece (2125004, worn by 101001), given as instance 200.
const CHEST: (u32, u32) = (200, 2_125_004);

/// Each stock armor instance with its armor id.
fn armor_ids() -> Vec<(u32, u32)> {
    let mut ids: Vec<u32> = (game_data().armor_system.iter())
        .filter(|(_, s)| (1..=4).contains(*s))
        .map(|(id, _)| *id)
        .collect();
    ids.sort();
    (100..).zip(ids).take(5).collect()
}

fn slot_of(instance: u32) -> pb::EEquipType {
    let (_, id) = (armor_ids().into_iter().chain([CHEST]))
        .find(|(i, _)| *i == instance)
        .unwrap();
    game_data().equipment.armor_slot(id).unwrap()
}

/// Three presets, as every character has; preset 0 in use.
fn presets(db: &Db, pid: u32, char_id: u32, level: u32, first: pb::EquipmentPreset) {
    let ch = pb::Character {
        character_id: char_id,
        level,
        max_level: 20,
        equipment_presets: std::iter::once(first)
            .chain((1..3).map(|i| pb::EquipmentPreset {
                preset_index: i,
                ..Default::default()
            }))
            .collect(),
        ..Default::default()
    };
    db.put_character(pid, char_id, &ch.encode_to_vec()).unwrap();
}

fn armor(instance: u32) -> pb::ArmorInfo {
    pb::ArmorInfo {
        equip_type: slot_of(instance) as i32,
        armor_id: instance,
    }
}

async fn equip(
    c: &mut Client,
    char_id: u32,
    p: pb::EquipmentPreset,
) -> pb::CharacterEquipUpdateRsp {
    c.send(&pb::CharacterEquipUpdateReq {
        char_id,
        equipment_preset: Some(p),
    })
    .await;
    loop {
        let f = c.recv_one().await;
        if f.name == "CharacterEquipUpdateRsp" {
            return f.msg();
        }
    }
}

fn wearers(r: &pb::CharacterEquipUpdateRsp) -> Vec<(u32, u32)> {
    use pb::item_info::Item as Kind;
    let mut got: Vec<(u32, u32)> = (r.items.iter())
        .filter_map(|d| match d.main_item.as_ref()?.item.as_ref()? {
            Kind::Weapon(w) => Some((w.instance_id, w.wearer_id)),
            Kind::Armor(a) => Some((a.instance_id, a.wearer_id)),
            Kind::Poster(x) => Some((x.instance_id, x.wearer_id)),
            _ => None,
        })
        .collect();
    got.sort();
    got
}

#[tokio::test]
async fn presets_are_worn_and_pieces_move_between_characters() {
    let worn = pb::EquipmentPreset {
        weapon: BATTLE_WEAPON_INSTANCE,
        armors: vec![armor(WORN_ARMOR)],
        ..Default::default()
    };
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        presets(db, pid, CHAR, 10, worn.clone());
        presets(db, pid, SECOND, 5, Default::default());
        give_armor(db, pid, CHEST.1, CHEST.0);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let other = CHEST.0;
    assert_eq!(slot_of(other), pb::EEquipType::Chest);

    // An empty request is BAD_REQ; so are a gathering tool as the weapon and armor in a slot
    // other than its own.
    c.send(&pb::CharacterEquipUpdateReq::default()).await;
    let r: pb::CharacterEquipUpdateRsp = c.recv_one().await.msg();
    assert_eq!(r.status, Status::BadReq as i32);
    let tool = pb::EquipmentPreset {
        weapon: GATHER_TOOL_INSTANCE,
        ..Default::default()
    };
    assert_eq!(
        equip(&mut c, CHAR, tool).await.status,
        Status::BadReq as i32
    );
    let misplaced = pb::EquipmentPreset {
        armors: vec![pb::ArmorInfo {
            equip_type: slot_of(WORN_ARMOR) as i32,
            armor_id: other,
        }],
        ..Default::default()
    };
    assert_eq!(
        equip(&mut c, CHAR, misplaced).await.status,
        Status::BadReq as i32
    );

    // Another piece on CHAR: every piece of the preset is listed, worn by CHAR.
    let more = pb::EquipmentPreset {
        armors: vec![armor(WORN_ARMOR), armor(other)],
        ..worn.clone()
    };
    let r = equip(&mut c, CHAR, more.clone()).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        r.character
            .iter()
            .map(|c| c.character_id)
            .collect::<Vec<_>>(),
        [CHAR]
    );
    let mut want = vec![
        (BATTLE_WEAPON_INSTANCE, CHAR),
        (WORN_ARMOR, CHAR),
        (other, CHAR),
    ];
    want.sort();
    assert_eq!(wearers(&r), want);
    // The same preset again changes nothing: no items.
    let r = equip(&mut c, CHAR, more).await;
    assert_eq!((r.status, r.items.len()), (Status::Ok as i32, 0));

    // SECOND takes CHAR's weapon: both characters come back, CHAR without it.
    let take = pb::EquipmentPreset {
        weapon: BATTLE_WEAPON_INSTANCE,
        ..Default::default()
    };
    let r = equip(&mut c, SECOND, take).await;
    assert_eq!(r.status, Status::Ok as i32);
    let ids: Vec<u32> = r.character.iter().map(|c| c.character_id).collect();
    assert_eq!(ids, [SECOND, CHAR]);
    assert_eq!(r.character[1].equipment_presets[0].weapon, 0);
    assert_eq!(wearers(&r), [(BATTLE_WEAPON_INSTANCE, SECOND)]);
}
