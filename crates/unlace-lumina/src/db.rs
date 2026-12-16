//! The sqlite store behind `unlace lumina serve`.
//!
//! `funcs` holds the current metadata per key, `history` every pushed version, `pushes` one row per
//! `PUSH_MD` (who, from which input), `push_funcs` the history rows each push wrote, and `users` the
//! logins. With no user provisioned the store runs
//! open: anyone may pull and push, nobody is an administrator. Once a user exists every HELO must carry
//! a valid user name and password. Passwords are stored as an iterated, salted SHA-256.

use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::helo::Helo;
use crate::messages::{FuncInfo, FuncInfoAndFrequency, PATTERN_MD5, PushMd, codes, push_mode};
use crate::server::{
    FuncRecord, Handler, HeloAccept, HistoryRecord, LuminaStats, MAX_QUERY_ITEMS, PushBatch,
    Session,
};

/// SHA-256 rounds of the stored password hash.
const PASSWORD_ROUNDS: u32 = 100_000;

/// Longest password accepted, in bytes; a longer one is refused before it is hashed.
pub const MAX_PASSWORD_LEN: usize = 1024;

pub struct SqliteStore {
    db: Mutex<Connection>,
}

fn map_err(e: rusqlite::Error) -> io::Error {
    io::Error::other(e.to_string())
}

fn i64_of(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::init(Connection::open(path).map_err(map_err)?)
    }

    pub fn open_in_memory() -> io::Result<Self> {
        Self::init(Connection::open_in_memory().map_err(map_err)?)
    }

    fn init(conn: Connection) -> io::Result<Self> {
        let had_push_funcs: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'push_funcs'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(map_err)?
            != 0;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS funcs (
                 hash BLOB PRIMARY KEY,
                 name TEXT NOT NULL,
                 size INTEGER NOT NULL,
                 metadata BLOB NOT NULL,
                 popularity INTEGER NOT NULL DEFAULT 0,
                 username TEXT NOT NULL DEFAULT '',
                 updated INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS history (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 hash BLOB NOT NULL,
                 name TEXT NOT NULL,
                 size INTEGER NOT NULL,
                 metadata BLOB NOT NULL,
                 username TEXT NOT NULL,
                 ts INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS history_hash ON history(hash);
             CREATE TABLE IF NOT EXISTS pushes (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 username TEXT NOT NULL,
                 idb TEXT NOT NULL,
                 input_path TEXT NOT NULL,
                 input_md5 BLOB NOT NULL,
                 hostname TEXT NOT NULL,
                 funcs INTEGER NOT NULL,
                 ts INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS push_funcs (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT,
                 push_id INTEGER NOT NULL,
                 history_id INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS push_funcs_push ON push_funcs(push_id);
             CREATE TABLE IF NOT EXISTS users (
                 username TEXT PRIMARY KEY,
                 password_hash BLOB NOT NULL,
                 salt BLOB NOT NULL,
                 is_admin INTEGER NOT NULL DEFAULT 0,
                 features INTEGER NOT NULL DEFAULT 4294967295,
                 last_active INTEGER NOT NULL DEFAULT 0
             );",
        )
        .map_err(map_err)?;
        if !had_push_funcs {
            backfill_push_funcs(&conn)?;
        }
        Ok(Self {
            db: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Add or replace a login.
    pub fn upsert_user(&self, username: &str, password: &str, is_admin: bool) -> io::Result<()> {
        if username.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a user needs a name",
            ));
        }
        if password.len() > MAX_PASSWORD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a password is at most {MAX_PASSWORD_LEN} bytes"),
            ));
        }
        let salt = random_salt(Path::new("/dev/urandom"))?;
        let hash = password_hash(&salt, password);
        self.conn()
            .execute(
                "INSERT INTO users(username, password_hash, salt, is_admin)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(username) DO UPDATE SET
                   password_hash = excluded.password_hash,
                   salt = excluded.salt,
                   is_admin = excluded.is_admin",
                params![username, hash.to_vec(), salt.to_vec(), i64::from(is_admin)],
            )
            .map_err(map_err)?;
        Ok(())
    }

    pub fn user_count(&self) -> io::Result<u64> {
        let n: i64 = self
            .conn()
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .map_err(map_err)?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// The login check: `Open` while no user exists, else `(is_admin, features)` for a valid login.
    /// The user count and the user's row come from one read, and the password is hashed after the
    /// lock is released so a slow hash never stalls other requests.
    fn authenticate(&self, username: &str, password: &str) -> io::Result<Login> {
        type UserRow = (Vec<u8>, Vec<u8>, i64, i64);
        let (users, row): (i64, Option<UserRow>) = {
            let mut conn = self.conn();
            let tx = conn.transaction().map_err(map_err)?;
            let users = tx
                .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
                .map_err(map_err)?;
            let row = tx
                .query_row(
                    "SELECT password_hash, salt, is_admin, features FROM users WHERE username = ?1",
                    params![username],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(map_err)?;
            tx.commit().map_err(map_err)?;
            (users, row)
        };
        if users == 0 {
            return Ok(Login::Open);
        }
        let Some((stored, salt, is_admin, features)) = row else {
            return Ok(Login::Refused);
        };
        if password.len() > MAX_PASSWORD_LEN
            || !constant_time_eq(&password_hash(&salt, password), &stored)
        {
            return Ok(Login::Refused);
        }
        self.conn()
            .execute(
                "UPDATE users SET last_active = ?1 WHERE username = ?2",
                params![i64_of(crate::server::unix_now()), username],
            )
            .map_err(map_err)?;
        Ok(Login::User {
            is_admin: is_admin != 0,
            features: features as u32,
        })
    }

    /// The stored record for one key.
    pub fn get(&self, key: &[u8]) -> io::Result<Option<FuncInfoAndFrequency>> {
        self.conn()
            .query_row(
                "SELECT name, size, metadata, popularity FROM funcs WHERE hash = ?1",
                params![key],
                func_row,
            )
            .optional()
            .map_err(map_err)
    }
}

/// Link the pushes of a store from before `push_funcs` to the history rows they wrote. A push
/// wrote its history rows in one transaction, with its user and second, before its own row, so
/// the pushes of one user and second (in id order) took that group's history rows (in id order)
/// in runs of their recorded function counts. A group whose counts do not add up to its rows
/// (a push that refused a pattern) is left unlinked rather than guessed.
fn backfill_push_funcs(conn: &Connection) -> io::Result<()> {
    type Group = (Vec<(i64, i64)>, Vec<i64>);
    let mut groups: std::collections::BTreeMap<(String, i64), Group> = Default::default();
    {
        let mut stmt = conn
            .prepare("SELECT id, username, ts, funcs FROM pushes ORDER BY id")
            .map_err(map_err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(map_err)?;
        for row in rows {
            let (id, user, ts, funcs): (i64, String, i64, i64) = row.map_err(map_err)?;
            groups.entry((user, ts)).or_default().0.push((id, funcs));
        }
        let mut stmt = conn
            .prepare("SELECT id, username, ts FROM history ORDER BY id")
            .map_err(map_err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(map_err)?;
        for row in rows {
            let (id, user, ts): (i64, String, i64) = row.map_err(map_err)?;
            if let Some(group) = groups.get_mut(&(user, ts)) {
                group.1.push(id);
            }
        }
    }
    let mut insert = conn
        .prepare("INSERT INTO push_funcs(push_id, history_id) VALUES(?1, ?2)")
        .map_err(map_err)?;
    for (pushes, history) in groups.values() {
        let runs: Vec<(i64, usize)> = match pushes.as_slice() {
            [(id, _)] => vec![(*id, history.len())],
            _ if pushes.iter().map(|p| p.1).sum::<i64>() == history.len() as i64 => pushes
                .iter()
                .map(|&(id, funcs)| (id, usize::try_from(funcs).unwrap_or(0)))
                .collect(),
            _ => continue,
        };
        let mut rows = history.iter();
        for (push, count) in runs {
            for history_id in rows.by_ref().take(count) {
                insert.execute(params![push, history_id]).map_err(map_err)?;
            }
        }
    }
    Ok(())
}

fn func_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FuncInfoAndFrequency> {
    let size: i64 = r.get(1)?;
    let popularity: i64 = r.get(3)?;
    Ok(FuncInfoAndFrequency {
        info: FuncInfo {
            name: r.get(0)?,
            size: u32::try_from(size).unwrap_or(0),
            metadata: r.get(2)?,
        },
        popularity: u32::try_from(popularity).unwrap_or(u32::MAX),
    })
}

enum Login {
    Open,
    Refused,
    User { is_admin: bool, features: u32 },
}

/// A salt from the system's random source; without one no login is stored, since a guessable salt
/// lets an attacker precompute hashes.
fn random_salt(source: &Path) -> io::Result<[u8; 16]> {
    let mut salt = [0u8; 16];
    std::fs::File::open(source)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut salt))
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("no random salt from {}: {e}", source.display()),
            )
        })?;
    Ok(salt)
}

fn password_hash(salt: &[u8], password: &str) -> [u8; 32] {
    let mut state = [0u8; 32];
    for round in 0..PASSWORD_ROUNDS {
        let mut h = Sha256::new();
        h.update(round.to_le_bytes());
        h.update(salt);
        h.update(password.as_bytes());
        h.update(state);
        state.copy_from_slice(h.finalize().as_slice());
    }
    state
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Handler for SqliteStore {
    fn handle_helo(&self, _peer: SocketAddr, helo: &Helo) -> io::Result<HeloAccept> {
        let username = helo.username.clone().unwrap_or_default();
        let password = helo.password.as_deref().unwrap_or("");
        match self.authenticate(&username, password)? {
            Login::Open => Ok(HeloAccept {
                username,
                is_admin: false,
                features: u32::MAX,
                open: true,
            }),
            Login::User { is_admin, features } => Ok(HeloAccept {
                username,
                is_admin,
                features,
                open: false,
            }),
            Login::Refused => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Invalid user name or password",
            )),
        }
    }

    fn admit(&self, session: &Session) -> io::Result<()> {
        if session.open && self.user_count()? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "this server now requires a login; reconnect with a user name and password",
            ));
        }
        Ok(())
    }

    fn pull(
        &self,
        _session: &Session,
        keys: &[Vec<u8>],
    ) -> io::Result<Vec<Option<FuncInfoAndFrequency>>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare_cached("SELECT name, size, metadata, popularity FROM funcs WHERE hash = ?1")
            .map_err(map_err)?;
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            out.push(
                stmt.query_row(params![key], func_row)
                    .optional()
                    .map_err(map_err)?,
            );
        }
        Ok(out)
    }

    fn push(&self, session: &Session, push: &PushMd) -> io::Result<Vec<i32>> {
        let now = i64_of(crate::server::unix_now());
        let mode = push.mode();
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(map_err)?;
        let mut out = Vec::with_capacity(push.contents.len());
        let mut history_ids: Vec<i64> = Vec::new();
        for c in &push.contents {
            let key = &c.pattern.data;
            if c.pattern.kind != PATTERN_MD5 || key.is_empty() || key.len() > 64 {
                out.push(codes::BAD_PATTERN);
                continue;
            }
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT length(metadata) FROM funcs WHERE hash = ?1",
                    params![key],
                    |r| r.get(0),
                )
                .optional()
                .map_err(map_err)?;
            let replace = match existing {
                None => true,
                Some(old_len) => match mode {
                    push_mode::DO_NOT_OVERRIDE => false,
                    push_mode::OVERRIDE | push_mode::MERGE => true,
                    // OVERRIDE_IF_BETTER: the richer blob wins.
                    _ => c.info.metadata.len() as i64 >= old_len,
                },
            };
            if existing.is_none() {
                tx.execute(
                    "INSERT INTO funcs(hash, name, size, metadata, popularity, username, updated)
                     VALUES(?1, ?2, ?3, ?4, 1, ?5, ?6)",
                    params![
                        key,
                        c.info.name,
                        i64::from(c.info.size),
                        c.info.metadata,
                        session.username,
                        now
                    ],
                )
                .map_err(map_err)?;
            } else if replace {
                tx.execute(
                    "UPDATE funcs SET name = ?2, size = ?3, metadata = ?4,
                       popularity = popularity + 1, username = ?5, updated = ?6
                     WHERE hash = ?1",
                    params![
                        key,
                        c.info.name,
                        i64::from(c.info.size),
                        c.info.metadata,
                        session.username,
                        now
                    ],
                )
                .map_err(map_err)?;
            } else {
                tx.execute(
                    "UPDATE funcs SET popularity = popularity + 1 WHERE hash = ?1",
                    params![key],
                )
                .map_err(map_err)?;
            }
            tx.execute(
                "INSERT INTO history(hash, name, size, metadata, username, ts)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    key,
                    c.info.name,
                    i64::from(c.info.size),
                    c.info.metadata,
                    session.username,
                    now
                ],
            )
            .map_err(map_err)?;
            history_ids.push(tx.last_insert_rowid());
            out.push(if existing.is_none() {
                codes::ADDED
            } else {
                codes::OK
            });
        }
        tx.execute(
            "INSERT INTO pushes(username, idb, input_path, input_md5, hostname, funcs, ts)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session.username,
                push.idb,
                push.input_path,
                push.input_md5.to_vec(),
                push.hostname,
                i64::try_from(push.contents.len()).unwrap_or(i64::MAX),
                now
            ],
        )
        .map_err(map_err)?;
        let push_id = tx.last_insert_rowid();
        for history_id in &history_ids {
            tx.execute(
                "INSERT INTO push_funcs(push_id, history_id) VALUES(?1, ?2)",
                params![push_id, history_id],
            )
            .map_err(map_err)?;
        }
        tx.commit().map_err(map_err)?;
        Ok(out)
    }

    fn lumina_stats(&self, _session: &Session) -> io::Result<LuminaStats> {
        let conn = self.conn();
        let count = |table: &str| -> io::Result<u64> {
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .map_err(map_err)?;
            Ok(u64::try_from(n).unwrap_or(0))
        };
        Ok(LuminaStats {
            funcs: count("funcs")?,
            pushes: count("pushes")?,
            history: count("history")?,
            users: count("users")?,
        })
    }

    fn get_pop(&self, _session: &Session, limit: u32) -> io::Result<Vec<FuncRecord>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT name, size, metadata, popularity, hash FROM funcs
                 ORDER BY popularity DESC, name ASC
                 LIMIT ?1",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![i64::from(limit)], |r| record_at(r, 0))
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows)
    }

    fn show_history(&self, _session: &Session, max_entries: u32) -> io::Result<Vec<HistoryRecord>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT history.id, history.username, history.ts,
                        history.name, history.size, history.metadata,
                        COALESCE(funcs.popularity, 0), history.hash
                 FROM history
                 LEFT JOIN funcs ON funcs.hash = history.hash
                 ORDER BY history.id DESC
                 LIMIT ?1",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![i64::from(max_entries)], history_row)
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows)
    }

    fn show_pushes(&self, _session: &Session, max_entries: u32) -> io::Result<Vec<PushBatch>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT id, username, ts, idb, input_path, input_md5
                 FROM pushes
                 ORDER BY id DESC
                 LIMIT ?1",
            )
            .map_err(map_err)?;
        let mut batches = stmt
            .query_map(params![i64::from(max_entries)], push_batch_row)
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        let mut func_stmt = conn
            .prepare(
                "SELECT history.name, history.size, history.metadata,
                        COALESCE(funcs.popularity, 0), history.hash
                 FROM push_funcs
                 JOIN history ON history.id = push_funcs.history_id
                 LEFT JOIN funcs ON funcs.hash = history.hash
                 WHERE push_funcs.push_id = ?1
                 ORDER BY push_funcs.seq",
            )
            .map_err(map_err)?;
        for batch in &mut batches {
            batch.funcs = func_stmt
                .query_map(params![i64_of(batch.id)], |r| record_at(r, 0))
                .map_err(map_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(map_err)?;
        }
        Ok(batches)
    }

    fn get_func_histories(
        &self,
        _session: &Session,
        keys: &[[u8; 16]],
    ) -> io::Result<Vec<Vec<HistoryRecord>>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT history.id, history.username, history.ts,
                        history.name, history.size, history.metadata,
                        COALESCE(funcs.popularity, 0), history.hash
                 FROM history
                 LEFT JOIN funcs ON funcs.hash = history.hash
                 WHERE history.hash = ?1
                 ORDER BY history.id DESC
                 LIMIT ?2",
            )
            .map_err(map_err)?;
        keys.iter()
            .map(|key| {
                stmt.query_map(
                    params![key.as_slice(), i64::from(MAX_QUERY_ITEMS)],
                    history_row,
                )
                .map_err(map_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(map_err)
            })
            .collect()
    }

    fn dump_md(&self, _session: &Session, max_entries: u32) -> io::Result<Vec<FuncRecord>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT name, size, metadata, popularity, hash FROM funcs
                 ORDER BY rowid ASC
                 LIMIT ?1",
            )
            .map_err(map_err)?;
        let rows = stmt
            .query_map(params![i64::from(max_entries)], |r| record_at(r, 0))
            .map_err(map_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(map_err)?;
        Ok(rows)
    }
}

/// A function whose columns start at `offset`: name, size, metadata, popularity, hash.
fn record_at(r: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<FuncRecord> {
    let size: i64 = r.get(offset + 1)?;
    let popularity: i64 = r.get(offset + 3)?;
    Ok(FuncRecord {
        key: r.get(offset + 4)?,
        info: FuncInfo {
            name: r.get(offset)?,
            size: u32::try_from(size).unwrap_or(0),
            metadata: r.get(offset + 2)?,
        },
        popularity: u32::try_from(popularity).unwrap_or(u32::MAX),
    })
}

/// A `pushes` row: id, username, ts, idb, input_path, input_md5 (the funcs are filled in later).
fn push_batch_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PushBatch> {
    let id: i64 = r.get(0)?;
    let ts: i64 = r.get(2)?;
    let md5: Vec<u8> = r.get(5)?;
    let mut input_md5 = [0u8; 16];
    let n = md5.len().min(input_md5.len());
    input_md5[..n].copy_from_slice(&md5[..n]);
    Ok(PushBatch {
        id: u64::try_from(id).unwrap_or(0),
        username: r.get(1)?,
        timestamp: u64::try_from(ts).unwrap_or(0),
        idb: r.get(3)?,
        input_path: r.get(4)?,
        input_md5,
        funcs: Vec::new(),
    })
}

/// A `history` row: id, username, ts, then the function columns at 3.
fn history_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryRecord> {
    let id: i64 = r.get(0)?;
    let ts: i64 = r.get(2)?;
    Ok(HistoryRecord {
        id: u64::try_from(id).unwrap_or(0),
        username: r.get(1)?,
        timestamp: u64::try_from(ts).unwrap_or(0),
        func: record_at(r, 3)?,
    })
}

#[cfg(test)]
mod tests;
