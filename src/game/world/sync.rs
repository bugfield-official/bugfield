//! Movement relay on the wire, without decoding the movement itself.
//!
//! A client's PlayerSceneRecordReq (field 1: PlayerRecorderData) is relayed unchanged to everyone
//! who sees that player, and back to the player. The relay works in rounds: each client gets one
//! PlayerSceneSyncDataNotice per round, holding a SceneSyncData (field 1 player_id, field 2
//! repeated PlayerRecorderData) for each shown player who moved since the last round. Each
//! mover's entry is encoded once per round and copied into every notice that carries it.

use prost::Message;

use crate::proto::{Status, len_fields, pb, put_len_field, put_varint_field};

/// The PlayerRecorderData records in a PlayerSceneRecordReq body, as SceneSyncData field 2
/// entries; None if the body is not a well-formed request.
pub fn records(req_body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(req_body.len() + 2);
    for r in len_fields(req_body, 1)? {
        put_len_field(&mut out, 2, r);
    }
    Some(out)
}

/// One mover's notice entry: field 2 of PlayerSceneSyncDataNotice holding its SceneSyncData.
pub fn entry(player_id: u32, records: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(records.len() + 6);
    put_varint_field(&mut data, 1, player_id.into());
    data.extend_from_slice(records);
    let mut out = Vec::with_capacity(data.len() + 4);
    put_len_field(&mut out, 2, &data);
    out
}

/// The start of every PlayerSceneSyncDataNotice: status OK.
pub fn notice_head() -> Vec<u8> {
    pb::PlayerSceneSyncDataNotice {
        status: Status::Ok as i32,
        data: vec![],
    }
    .encode_to_vec()
}

/// Where a record leaves the player's leader: the last moving sample, else the record's own
/// position. None for a record that only says the player stands still.
pub fn position(rec: &pb::PlayerRecorderData) -> Option<(pb::Vector3, pb::Vector3)> {
    let c = rec.char_recorder_data_lst.first()?;
    let nonzero = |v: &Option<pb::Vector3>| v.as_ref().is_some_and(|v| v.x != 0 || v.z != 0);
    c.data_lst
        .iter()
        .rev()
        .find(|d| !d.is_static && nonzero(&d.pos))
        .map(|d| (d.pos.unwrap_or_default(), d.rot.unwrap_or_default()))
        .or_else(|| nonzero(&c.pos).then(|| (c.pos.unwrap_or_default(), c.rot.unwrap_or_default())))
}
