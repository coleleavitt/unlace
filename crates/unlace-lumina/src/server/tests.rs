use super::*;
use std::net::{IpAddr, Ipv4Addr};

fn session(is_admin: bool, features: u32) -> Session {
    Session {
        peer: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1),
        protocol_version: 6,
        username: "u".into(),
        is_admin,
        features,
        open: false,
    }
}

#[test]
fn admin_commands_need_an_admin() {
    let user = session(false, u32::MAX);
    assert!(refusal(Packet::KillSessions.as_u8(), &user).is_some());
    assert!(refusal(Packet::GetLuminaStats.as_u8(), &user).is_some());
    assert!(refusal(Packet::PullMd.as_u8(), &user).is_none());
    assert!(refusal(Packet::GetLuminaStats.as_u8(), &session(true, 0)).is_none());
    assert!(refusal(Packet::ShowHistory.as_u8(), &user).is_some());
    assert!(refusal(Packet::DumpMd.as_u8(), &user).is_some());
    assert!(refusal(Packet::GetPop.as_u8(), &user).is_none());
}

#[test]
fn feature_bits_gate_decompile_and_telemetry() {
    let plain = session(false, features::METADATA);
    assert!(refusal(Packet::Decompile.as_u8(), &plain).is_some());
    assert!(refusal(Packet::PushTlm.as_u8(), &plain).is_some());
    assert!(refusal(Packet::PushMd.as_u8(), &plain).is_none());
}

#[test]
fn get_func_histories_replies_each_key_with_its_rows() {
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let s = session(false, u32::MAX);
    let mut payload = Vec::new();
    write_vuint32(&mut payload, 2);
    payload.extend_from_slice(&[5; 16]);
    payload.extend_from_slice(&[9; 16]);
    let reply = dispatch(
        &Frame::new(Packet::GetFuncHistories.as_u8(), payload),
        &s,
        &db,
    )
    .unwrap();
    assert_eq!(reply.id, Packet::GetFuncHistoriesResult.as_u8());
    let mut expected = vec![2];
    expected.extend_from_slice(&[5; 16]);
    expected.push(0);
    expected.extend_from_slice(&[9; 16]);
    expected.push(0);
    assert_eq!(reply.payload, expected);
}

#[test]
fn dispatch_answers_unknown_and_unimplemented_packets_with_fail() {
    let h = InMemoryHandler::new();
    let s = session(true, u32::MAX);
    for id in [99] {
        let reply = dispatch(&Frame::new(id, Vec::new()), &s, &h).unwrap();
        assert_eq!(reply.id, Packet::RpcFail.as_u8());
    }
}

#[test]
fn show_pushes_lists_each_batch_with_its_functions() {
    use crate::messages::{FuncInfoAndPattern, PatternId};
    let db = crate::db::SqliteStore::open_in_memory().unwrap();
    let admin = session(true, u32::MAX);
    let push = PushMd {
        contents: vec![FuncInfoAndPattern {
            info: FuncInfo {
                name: "f".into(),
                size: 1,
                metadata: vec![1],
            },
            pattern: PatternId::md5([7; 16]),
        }],
        ..PushMd::default()
    };
    db.push(&admin, &push).unwrap();
    let reply = dispatch(
        &Frame::new(Packet::ShowPushes.as_u8(), Vec::new()),
        &admin,
        &db,
    )
    .unwrap();
    assert_eq!(reply.id, Packet::ShowPushesResult.as_u8());
    let mut pos = 0;
    assert_eq!(read_vuint32(&reply.payload, &mut pos).unwrap(), 1);
}

#[test]
fn a_connection_that_does_not_start_with_helo_is_refused() {
    let mut wire = Vec::new();
    write_frame(
        &mut wire,
        &Frame::new(Packet::PullMd.as_u8(), vec![0, 0, 0]),
        64,
    )
    .unwrap();
    let mut conn = Duplex {
        input: io::Cursor::new(wire),
        output: Vec::new(),
    };
    let peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1);
    assert!(serve_connection(&mut conn, peer, &InMemoryHandler::new()).is_err());
    assert_eq!(conn.output[4], Packet::RpcFail.as_u8());
}

#[test]
fn records_frame_layout() {
    let row = FuncRecord {
        key: vec![7; 2],
        info: FuncInfo {
            name: "f".into(),
            size: 0x20,
            metadata: vec![9],
        },
        popularity: 3,
    };
    let frame = records_frame(Packet::GetPopResult, &[row]).unwrap();
    assert_eq!(frame.id, Packet::GetPopResult.as_u8());
    assert_eq!(frame.payload, vec![1, 2, 7, 7, b'f', 0, 0x20, 0, 1, 9, 3]);
}

struct Duplex {
    input: io::Cursor<Vec<u8>>,
    output: Vec<u8>,
}

impl Read for Duplex {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.input.read(buf)
    }
}

impl Write for Duplex {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn metadata_commands_need_the_metadata_feature() {
    let no_md = session(false, !features::METADATA);
    for id in [
        Packet::PullMd,
        Packet::PushMd,
        Packet::GetPop,
        Packet::GetFuncHistories,
    ] {
        assert!(refusal(id.as_u8(), &no_md).is_some(), "{id:?}");
    }
    assert!(refusal(Packet::PullMd.as_u8(), &session(false, features::METADATA)).is_none());
    assert!(refusal(Packet::GetLuminaInfo.as_u8(), &no_md).is_none());
}

#[test]
fn only_pull_and_push_requests_may_be_large() {
    use crate::wire::{MAX_PULL_PAYLOAD, max_request_payload};
    assert_eq!(
        max_request_payload(Packet::PullMd.as_u8()),
        MAX_PULL_PAYLOAD
    );
    assert_eq!(
        max_request_payload(Packet::PushMd.as_u8()),
        crate::wire::MAX_PUSH_PAYLOAD
    );
    assert_eq!(
        max_request_payload(Packet::PullMdResult.as_u8()),
        DEFAULT_MAX_PAYLOAD
    );
}

#[test]
fn a_non_md5_pull_gets_no_answer() {
    use crate::messages::{FuncInfoAndPattern, PatternId};
    let h = InMemoryHandler::new();
    let s = session(false, u32::MAX);
    h.push(
        &s,
        &PushMd {
            contents: vec![FuncInfoAndPattern {
                info: FuncInfo {
                    name: "f".into(),
                    size: 4,
                    metadata: vec![1],
                },
                pattern: PatternId::md5([7; 16]),
            }],
            ..PushMd::default()
        },
    )
    .unwrap();
    let req = PullMd {
        patterns: vec![PatternId {
            kind: 2,
            data: vec![7; 16],
        }],
        ..PullMd::default()
    };
    let reply = dispatch(
        &Frame::new(Packet::PullMd.as_u8(), req.encode().unwrap()),
        &s,
        &h,
    )
    .unwrap();
    let got = PullMdResult::decode(&reply.payload).unwrap();
    assert!(got.results.is_empty(), "{got:?}");
}
