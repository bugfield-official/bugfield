use bugfield::proto::{
    FrameError, Head, MAX_BODY, Message, MsgId, Status, frame, id_of, name_of, parse_frame, pb,
    status_only,
};

#[test]
fn frames_round_trip_small_and_compressed() {
    for len in [0usize, 10, 5000] {
        let body: Vec<u8> = (0..len).map(|i| (i % 7) as u8).collect();
        let head = Head {
            packet_id: Some(300),
            msg_id: 1004,
            seq: Some(2),
        };
        let wire = frame(head, &body);
        let (h, b, used) = parse_frame(&wire).unwrap().unwrap();
        assert_eq!((h, b, used), (head, body, wire.len()));
        if len == 5000 {
            assert!(wire.len() < len, "large bodies are compressed");
        }
    }
}

#[test]
fn incomplete_frames_wait() {
    let wire = frame(
        Head {
            packet_id: None,
            msg_id: 1008,
            seq: None,
        },
        b"abc",
    );
    for cut in 0..wire.len() {
        assert_eq!(parse_frame(&wire[..cut]).unwrap(), None);
    }
}

#[test]
fn oversized_frames_are_refused() {
    let mut wire = frame(
        Head {
            packet_id: None,
            msg_id: 1,
            seq: None,
        },
        b"",
    );
    wire.truncate(2);
    wire[1] = 5;
    wire.extend_from_slice(&[0x20, 0x80, 0x80, 0x80, 0x01]); // body_len = 2 MiB
    assert!(parse_frame(&wire).is_err());
}

/// A frame of message 1 whose body is `raw`, flagged as snappy-compressed.
fn snappy_frame(raw: &[u8]) -> Vec<u8> {
    let mut head = vec![0x10, 0x01, 0x18, 0x01, 0x20]; // msg_id 1, flag snappy, body_len ...
    let mut n = raw.len();
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            head.push(byte);
            break;
        }
        head.push(byte | 0x80);
    }
    let mut wire = (head.len() as u16).to_be_bytes().to_vec();
    wire.extend_from_slice(&head);
    wire.extend_from_slice(raw);
    wire
}

#[test]
fn a_small_body_that_would_decompress_too_large_is_refused_unread() {
    // A 5-byte body saying it holds 2 GiB: refused from what it says, before anything is made.
    let bomb = [0x80, 0x80, 0x80, 0x80, 0x08];
    assert_eq!(
        parse_frame(&snappy_frame(&bomb)),
        Err(FrameError::TooLarge(1 << 31))
    );
    // Real snappy data: the largest body allowed passes, one byte more does not.
    let compress = |n: usize| {
        snap::raw::Encoder::new()
            .compress_vec(&vec![7u8; n])
            .unwrap()
    };
    let (_, body, _) = parse_frame(&snappy_frame(&compress(MAX_BODY)))
        .unwrap()
        .unwrap();
    assert_eq!(body.len(), MAX_BODY);
    assert_eq!(
        parse_frame(&snappy_frame(&compress(MAX_BODY + 1))),
        Err(FrameError::TooLarge(MAX_BODY + 1))
    );
}

#[test]
fn a_snappy_body_that_does_not_read_is_refused() {
    for raw in [
        &[][..],
        &[0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        &[0x05, 0x00],
    ] {
        assert_eq!(
            parse_frame(&snappy_frame(raw)),
            Err(FrameError::BadSnappy),
            "{raw:?}"
        );
    }
}

#[test]
fn ids_and_status_fields_come_from_the_client_protocol() {
    assert_eq!(<pb::PlayerLoginRsp as MsgId>::ID, 1004);
    assert_eq!(name_of(1001), Some("VerifyLoginTokenReq"));
    assert_eq!(id_of("PlayerLoginRsp"), Some(1004));
    let body = status_only("UpdateTeamRsp", Status::ModuleClose);
    assert_eq!(
        pb::UpdateTeamRsp::decode(body.as_slice()).unwrap().status,
        Status::ModuleClose as i32
    );
}
