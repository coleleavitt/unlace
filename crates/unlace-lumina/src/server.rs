//! A blocking Lumina server: one thread per connection, HELO first, then a dispatch loop.
//!
//! The handshake follows `sub_38E40`: the first frame must be HELO; a version above
//! [`MAX_PROTOCOL_VERSION`] or a refused login gets `RPC_FAIL` and the connection closes; an accepted
//! one gets `HELO_RESULT` (protocol 5 and later) or an empty `RPC_OK`. Each command in 14..=48 is gated
//! by its [`auth_mask`]: the admin bit needs an admin session, and the decompile and telemetry feature
//! bits need the session to hold them. `PULL_MD`, `PUSH_MD`, `GET_POP`, `SHOW_HISTORY`, `DUMP_MD`,
//! `GET_FUNC_HISTORIES`, `SHOW_PUSHES`, `GET_LUMINA_INFO` and `GET_LUMINA_STATS` are served; every
//! other packet gets `RPC_FAIL`.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::helo::{FEATURE_ADMIN, Helo, HeloResult, LicenseInfo, MAX_PROTOCOL_VERSION};
use crate::messages::{
    FuncInfo, FuncInfoAndFrequency, PATTERN_MD5, PullMd, PullMdResult, PushMd, PushMdResult,
    RpcFail, codes,
};
use crate::protocol::{ADMIN_BIT, Packet, auth_mask, features};
use crate::tls::Acceptor;
use crate::wire::{
    DEFAULT_MAX_PAYLOAD, Frame, max_request_payload, read_frame_limited, read_vuint32,
    write_cstring, write_frame, write_raw_bytes, write_u64_split, write_vuint32,
};

/// What the server reports for `GET_LUMINA_INFO`.
pub const SERVER_BANNER: &str = "unlace Lumina server (protocol 6)";

/// Concurrent connections served at once; further ones are closed on accept.
pub const MAX_CONNECTIONS: usize = 64;

/// Rows a read-only listing (`GET_POP`, `SHOW_HISTORY`, `DUMP_MD`) returns at most.
pub const MAX_QUERY_ITEMS: u32 = 4096;

/// Rows a filtered listing returns when the request names no count.
pub const DEFAULT_QUERY_ITEMS: u32 = 100;

/// A connection idle this long is dropped.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// Largest reply the server writes (a `PULL_MD_RESULT` for many functions).
const MAX_REPLY: u32 = crate::wire::MAX_PUSH_PAYLOAD;

/// The session a HELO opened.
#[derive(Debug, Clone)]
pub struct Session {
    pub peer: SocketAddr,
    pub protocol_version: u32,
    pub username: String,
    pub is_admin: bool,
    /// Feature bits (`protocol::features`) the session holds.
    pub features: u32,
    /// Admitted without a login because the store had no users at HELO time.
    pub open: bool,
}

/// A handler's verdict on a HELO.
#[derive(Debug, Clone)]
pub struct HeloAccept {
    pub username: String,
    pub is_admin: bool,
    pub features: u32,
    /// Admitted without a login (see [`Session::open`]).
    pub open: bool,
}

/// Counts for `GET_LUMINA_STATS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LuminaStats {
    pub funcs: u64,
    pub pushes: u64,
    pub history: u64,
    pub users: u64,
}

/// A stored function as the listings return it: its key, its metadata and its push count.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FuncRecord {
    pub key: Vec<u8>,
    pub info: FuncInfo,
    pub popularity: u32,
}

/// One `history` row: a version of a function that a user pushed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryRecord {
    pub id: u64,
    pub username: String,
    pub timestamp: u64,
    pub func: FuncRecord,
}

/// One `pushes` row: a push batch and the functions it carried, each as the version that batch pushed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PushBatch {
    pub id: u64,
    pub username: String,
    pub timestamp: u64,
    pub idb: String,
    pub input_path: String,
    pub input_md5: [u8; 16],
    pub funcs: Vec<FuncRecord>,
}

/// The store behind a server.
pub trait Handler: Send + Sync {
    /// Accept or refuse a login. The default accepts everyone as a non-admin with every feature.
    fn handle_helo(&self, _peer: SocketAddr, helo: &Helo) -> io::Result<HeloAccept> {
        Ok(HeloAccept {
            username: helo.username.clone().unwrap_or_default(),
            is_admin: false,
            features: u32::MAX,
            open: true,
        })
    }

    /// Checked before every request: a store may revoke a session it admitted, e.g. an open session
    /// once a login has been provisioned.
    fn admit(&self, _session: &Session) -> io::Result<()> {
        Ok(())
    }

    /// One answer per key (a `PatternId` data), `None` when the key is unknown.
    fn pull(
        &self,
        session: &Session,
        keys: &[Vec<u8>],
    ) -> io::Result<Vec<Option<FuncInfoAndFrequency>>>;

    /// Store a push; one result code per function (`codes::ADDED`, `codes::OK`, `codes::ERROR`).
    fn push(&self, session: &Session, push: &PushMd) -> io::Result<Vec<i32>>;

    fn lumina_info(&self, _session: &Session) -> io::Result<String> {
        Ok(SERVER_BANNER.to_string())
    }

    fn lumina_stats(&self, _session: &Session) -> io::Result<LuminaStats> {
        Ok(LuminaStats::default())
    }

    /// The most pushed stored functions, most popular first (`GET_POP`).
    fn get_pop(&self, _session: &Session, _limit: u32) -> io::Result<Vec<FuncRecord>> {
        unsupported("GET_POP")
    }

    /// The newest history rows, newest first (`SHOW_HISTORY`).
    fn show_history(
        &self,
        _session: &Session,
        _max_entries: u32,
    ) -> io::Result<Vec<HistoryRecord>> {
        unsupported("SHOW_HISTORY")
    }

    /// The stored functions in insertion order (`DUMP_MD`).
    fn dump_md(&self, _session: &Session, _max_entries: u32) -> io::Result<Vec<FuncRecord>> {
        unsupported("DUMP_MD")
    }

    /// The newest push batches, newest first, each with the functions it carried (`SHOW_PUSHES`).
    fn show_pushes(&self, _session: &Session, _max_entries: u32) -> io::Result<Vec<PushBatch>> {
        unsupported("SHOW_PUSHES")
    }

    /// The history rows of each requested function key, newest first (`GET_FUNC_HISTORIES`).
    fn get_func_histories(
        &self,
        _session: &Session,
        _keys: &[[u8; 16]],
    ) -> io::Result<Vec<Vec<HistoryRecord>>> {
        unsupported("GET_FUNC_HISTORIES")
    }
}

/// A map-backed store for tests and throwaway servers.
#[derive(Debug, Default)]
pub struct InMemoryHandler {
    inner: Mutex<InMemoryState>,
}

#[derive(Debug, Default)]
struct InMemoryState {
    funcs: BTreeMap<Vec<u8>, FuncInfoAndFrequency>,
    pushes: u64,
}

impl InMemoryHandler {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, InMemoryState> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn len(&self) -> usize {
        self.state().funcs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Handler for InMemoryHandler {
    fn pull(
        &self,
        _session: &Session,
        keys: &[Vec<u8>],
    ) -> io::Result<Vec<Option<FuncInfoAndFrequency>>> {
        let state = self.state();
        Ok(keys.iter().map(|k| state.funcs.get(k).cloned()).collect())
    }

    fn push(&self, _session: &Session, push: &PushMd) -> io::Result<Vec<i32>> {
        let mut state = self.state();
        state.pushes += 1;
        let mut out = Vec::with_capacity(push.contents.len());
        for c in &push.contents {
            let code = match state.funcs.get_mut(&c.pattern.data) {
                Some(existing) => {
                    existing.popularity = existing.popularity.saturating_add(1);
                    existing.info = c.info.clone();
                    codes::OK
                }
                None => {
                    state.funcs.insert(
                        c.pattern.data.clone(),
                        FuncInfoAndFrequency {
                            info: c.info.clone(),
                            popularity: 1,
                        },
                    );
                    codes::ADDED
                }
            };
            out.push(code);
        }
        Ok(out)
    }

    fn lumina_stats(&self, _session: &Session) -> io::Result<LuminaStats> {
        let state = self.state();
        Ok(LuminaStats {
            funcs: state.funcs.len() as u64,
            pushes: state.pushes,
            history: 0,
            users: 0,
        })
    }
}

fn unsupported<T>(what: &str) -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what} is not supported by this store"),
    ))
}

/// Bind `addr` and serve until the listener fails.
pub fn serve<H: Handler + 'static>(
    addr: SocketAddr,
    handler: Arc<H>,
    tls: Option<Acceptor>,
) -> io::Result<()> {
    run_listener(TcpListener::bind(addr)?, handler, tls)
}

/// The accept loop: one thread per connection, at most [`MAX_CONNECTIONS`] at once.
pub fn run_listener<H: Handler + 'static>(
    listener: TcpListener,
    handler: Arc<H>,
    tls: Option<Acceptor>,
) -> io::Result<()> {
    let live = Arc::new(AtomicUsize::new(0));
    loop {
        let (sock, peer) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if live.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            live.fetch_sub(1, Ordering::SeqCst);
            drop(sock);
            continue;
        }
        let handler = Arc::clone(&handler);
        let tls = tls.clone();
        let live = Arc::clone(&live);
        std::thread::spawn(move || {
            let result = (|| {
                sock.set_read_timeout(Some(IDLE_TIMEOUT))?;
                sock.set_write_timeout(Some(IDLE_TIMEOUT))?;
                let stream: Box<dyn crate::Stream> = match &tls {
                    Some(acceptor) => acceptor.accept(sock)?,
                    None => Box::new(sock),
                };
                serve_connection(stream, peer, &*handler)
            })();
            if let Err(e) = result {
                log(format_args!("connection from {peer} ended: {e}"));
            }
            live.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn send<W: Write>(w: &mut W, frame: &Frame) -> io::Result<()> {
    write_frame(w, frame, MAX_REPLY)
}

fn fail<W: Write>(w: &mut W, message: impl Into<String>) -> io::Result<()> {
    send(w, &RpcFail::new(message).to_frame())
}

/// Serve one connection: the handshake, then requests until the peer closes.
pub fn serve_connection<S: Read + Write, H: Handler + ?Sized>(
    mut stream: S,
    peer: SocketAddr,
    handler: &H,
) -> io::Result<()> {
    let session = handshake(&mut stream, peer, handler)?;
    loop {
        let frame = match read_frame_limited(&mut stream, max_request_payload) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        if let Err(e) = handler.admit(&session) {
            let _ = fail(&mut stream, e.to_string());
            return Err(e);
        }
        match dispatch(&frame, &session, handler) {
            Ok(reply) => send(&mut stream, &reply)?,
            Err(e) => fail(&mut stream, e.to_string())?,
        }
    }
}

fn handshake<S: Read + Write, H: Handler + ?Sized>(
    stream: &mut S,
    peer: SocketAddr,
    handler: &H,
) -> io::Result<Session> {
    let frame = read_frame_limited(stream, |_| DEFAULT_MAX_PAYLOAD)?;
    if frame.id != Packet::Helo.as_u8() {
        let _ = fail(stream, "Expected HELO");
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "first frame was not HELO",
        ));
    }
    let helo = Helo::decode(&frame.payload)?;
    if helo.protocol_version > MAX_PROTOCOL_VERSION {
        let _ = fail(stream, "Lumina protocol version not compatible with server");
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("HELO protocol version {}", helo.protocol_version),
        ));
    }
    let accept = match handler.handle_helo(peer, &helo) {
        Ok(a) => a,
        Err(e) => {
            let _ = fail(stream, e.to_string());
            return Err(e);
        }
    };
    if helo.protocol_version >= 5 {
        let reply = HeloResult {
            license: LicenseInfo {
                id: String::new(),
                name: "unlace".into(),
                email: String::new(),
            },
            username: accept.username.clone(),
            karma: 0,
            last_active: unix_now(),
            features: if accept.is_admin { FEATURE_ADMIN } else { 0 },
        };
        send(
            stream,
            &Frame::new(Packet::HeloResult.as_u8(), reply.encode()?),
        )?;
    } else {
        send(stream, &Frame::new(Packet::RpcOk.as_u8(), Vec::new()))?;
    }
    Ok(Session {
        peer,
        protocol_version: helo.protocol_version,
        username: accept.username,
        is_admin: accept.is_admin,
        features: accept.features,
        open: accept.open,
    })
}

/// Why `session` may not run packet `id`, if it may not.
pub fn refusal(id: u8, session: &Session) -> Option<&'static str> {
    let mask = auth_mask(id)?;
    if mask & ADMIN_BIT != 0 && !session.is_admin {
        return Some("Operation not permitted: administrator only");
    }
    let gated = mask & (features::METADATA | features::DECOMPILE | features::TELEMETRY);
    if gated & !session.features != 0 {
        return Some("Operation not permitted: feature not enabled for this user");
    }
    None
}

/// A listing's row count from its request: one `dd`, an empty payload means `default`.
fn read_count_arg(payload: &[u8], default: u32) -> io::Result<u32> {
    if payload.is_empty() {
        return Ok(default);
    }
    let mut pos = 0;
    read_vuint32(payload, &mut pos)
}

/// A count followed by that many 16-byte function keys; an empty payload is no keys.
fn read_key_list(payload: &[u8]) -> io::Result<Vec<[u8; 16]>> {
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    let mut pos = 0;
    let count = read_vuint32(payload, &mut pos)?.min(MAX_QUERY_ITEMS);
    let mut keys = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let end = pos + 16;
        let bytes = payload
            .get(pos..end)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "short function key"))?;
        let mut key = [0u8; 16];
        key.copy_from_slice(bytes);
        keys.push(key);
        pos = end;
    }
    Ok(keys)
}

/// A filtered listing's row limit: an empty or zero count means `DEFAULT_QUERY_ITEMS`.
fn read_query_limit(payload: &[u8]) -> io::Result<u32> {
    let n = read_count_arg(payload, 0)?;
    let n = if n == 0 { DEFAULT_QUERY_ITEMS } else { n };
    Ok(n.min(MAX_QUERY_ITEMS))
}

fn write_record(out: &mut Vec<u8>, row: &FuncRecord) -> io::Result<()> {
    write_raw_bytes(out, &row.key);
    write_cstring(out, &row.info.name)?;
    write_u64_split(out, u64::from(row.info.size));
    write_raw_bytes(out, &row.info.metadata);
    write_vuint32(out, row.popularity);
    Ok(())
}

fn records_frame(packet: Packet, rows: &[FuncRecord]) -> io::Result<Frame> {
    let mut out = Vec::new();
    write_vuint32(&mut out, rows.len() as u32);
    for row in rows {
        write_record(&mut out, row)?;
    }
    Ok(Frame::new(packet.as_u8(), out))
}

fn dispatch<H: Handler + ?Sized>(
    frame: &Frame,
    session: &Session,
    handler: &H,
) -> io::Result<Frame> {
    if let Some(why) = refusal(frame.id, session) {
        return Ok(RpcFail::new(why).to_frame());
    }
    match Packet::from_u8(frame.id) {
        Some(Packet::PullMd) => {
            let req = PullMd::decode(&frame.payload)?;
            // Stores key on MD5 data alone; another pattern kind gets no answer.
            let keys: Vec<Vec<u8>> = req
                .patterns
                .into_iter()
                .map(|p| {
                    if p.kind == PATTERN_MD5 {
                        p.data
                    } else {
                        Vec::new()
                    }
                })
                .collect();
            let answers = handler.pull(session, &keys)?;
            if answers.len() != keys.len() {
                return Err(io::Error::other(
                    "store answered a different number of keys",
                ));
            }
            PullMdResult::from_answers(answers).to_frame()
        }
        Some(Packet::PushMd) => {
            let req = PushMd::decode(&frame.payload)?;
            let codes = handler.push(session, &req)?;
            PushMdResult { codes }.to_frame()
        }
        Some(Packet::GetLuminaInfo) => {
            let mut out = Vec::new();
            write_cstring(&mut out, &handler.lumina_info(session)?)?;
            Ok(Frame::new(Packet::GetLuminaInfoResult.as_u8(), out))
        }
        Some(Packet::GetLuminaStats) => {
            let s = handler.lumina_stats(session)?;
            let mut out = Vec::new();
            for v in [s.funcs, s.pushes, s.history, s.users] {
                write_u64_split(&mut out, v);
            }
            Ok(Frame::new(Packet::GetLuminaStatsResult.as_u8(), out))
        }
        Some(Packet::GetPop) => {
            let limit = read_count_arg(&frame.payload, 10)?.min(MAX_QUERY_ITEMS);
            let rows = handler.get_pop(session, limit)?;
            records_frame(Packet::GetPopResult, &rows)
        }
        Some(Packet::ShowHistory) => {
            let max = read_query_limit(&frame.payload)?;
            let rows = handler.show_history(session, max)?;
            let mut out = Vec::new();
            write_vuint32(&mut out, rows.len() as u32);
            for row in &rows {
                write_u64_split(&mut out, row.id);
                write_u64_split(&mut out, row.timestamp);
                write_cstring(&mut out, &row.username)?;
                write_record(&mut out, &row.func)?;
            }
            Ok(Frame::new(Packet::ShowHistoryResult.as_u8(), out))
        }
        Some(Packet::ShowPushes) => {
            let max = read_query_limit(&frame.payload)?;
            let rows = handler.show_pushes(session, max)?;
            let mut out = Vec::new();
            write_vuint32(&mut out, rows.len() as u32);
            for row in &rows {
                write_u64_split(&mut out, row.id);
                write_u64_split(&mut out, row.timestamp);
                write_cstring(&mut out, &row.username)?;
                write_cstring(&mut out, &row.idb)?;
                write_cstring(&mut out, &row.input_path)?;
                out.extend_from_slice(&row.input_md5);
                write_vuint32(&mut out, row.funcs.len() as u32);
                for func in &row.funcs {
                    write_record(&mut out, func)?;
                }
            }
            Ok(Frame::new(Packet::ShowPushesResult.as_u8(), out))
        }
        Some(Packet::DumpMd) => {
            let max = read_query_limit(&frame.payload)?;
            let rows = handler.dump_md(session, max)?;
            records_frame(Packet::DumpMdResult, &rows)
        }
        Some(Packet::GetFuncHistories) => {
            let keys = read_key_list(&frame.payload)?;
            let rows = handler.get_func_histories(session, &keys)?;
            let mut out = Vec::new();
            write_vuint32(&mut out, rows.len() as u32);
            for (key, history) in keys.iter().zip(rows) {
                out.extend_from_slice(key);
                write_vuint32(&mut out, history.len() as u32);
                for row in &history {
                    write_u64_split(&mut out, row.id);
                    write_u64_split(&mut out, row.timestamp);
                    write_cstring(&mut out, &row.username)?;
                    write_record(&mut out, &row.func)?;
                }
            }
            Ok(Frame::new(Packet::GetFuncHistoriesResult.as_u8(), out))
        }
        Some(p) => {
            Ok(RpcFail::new(format!("{} is not implemented by this server", p.name())).to_frame())
        }
        None => Ok(RpcFail::new(format!("Unknown command {}", frame.id)).to_frame()),
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn log(args: std::fmt::Arguments<'_>) {
    eprintln!("[lumina] {args}");
}

/// A function record as the in-memory and sqlite stores keep it.
pub fn record(info: &FuncInfo, popularity: u32) -> FuncInfoAndFrequency {
    FuncInfoAndFrequency {
        info: info.clone(),
        popularity,
    }
}

#[cfg(test)]
mod tests;
