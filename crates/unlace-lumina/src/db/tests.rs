use super::*;
use crate::messages::{FuncInfoAndPattern, PatternId};
use std::net::{IpAddr, Ipv4Addr};

fn peer() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1)
}

fn session() -> Session {
    Session {
        peer: peer(),
        protocol_version: 6,
        username: "alice".into(),
        is_admin: false,
        features: u32::MAX,
        open: false,
    }
}

fn push_of(name: &str, metadata: Vec<u8>, mode: u32) -> PushMd {
    PushMd {
        flags: mode,
        contents: vec![FuncInfoAndPattern {
            info: FuncInfo {
                name: name.into(),
                size: 0x20,
                metadata,
            },
            pattern: PatternId::md5([5; 16]),
        }],
        ..PushMd::default()
    }
}

#[test]
fn push_then_pull() {
    let db = SqliteStore::open_in_memory().unwrap();
    let s = session();
    assert_eq!(
        db.push(&s, &push_of("f", vec![1], push_mode::OVERRIDE))
            .unwrap(),
        vec![codes::ADDED]
    );
    let got = db.pull(&s, &[vec![5; 16], vec![6; 16]]).unwrap();
    assert_eq!(got[0].as_ref().unwrap().info.name, "f");
    assert_eq!(got[0].as_ref().unwrap().popularity, 1);
    assert!(got[1].is_none());
}

#[test]
fn push_modes_decide_who_wins() {
    let db = SqliteStore::open_in_memory().unwrap();
    let s = session();
    db.push(&s, &push_of("rich", vec![1, 2, 3], push_mode::OVERRIDE))
        .unwrap();
    db.push(&s, &push_of("poor", vec![1], push_mode::OVERRIDE_IF_BETTER))
        .unwrap();
    assert_eq!(db.get(&[5; 16]).unwrap().unwrap().info.name, "rich");
    db.push(&s, &push_of("kept", vec![9; 8], push_mode::DO_NOT_OVERRIDE))
        .unwrap();
    assert_eq!(db.get(&[5; 16]).unwrap().unwrap().info.name, "rich");
    assert_eq!(
        db.push(&s, &push_of("forced", vec![], push_mode::OVERRIDE))
            .unwrap(),
        vec![codes::OK]
    );
    let rec = db.get(&[5; 16]).unwrap().unwrap();
    assert_eq!(rec.info.name, "forced");
    assert_eq!(rec.popularity, 4);
    assert_eq!(db.lumina_stats(&s).unwrap().history, 4);
    assert_eq!(db.lumina_stats(&s).unwrap().pushes, 4);
}

#[test]
fn logins_are_required_once_a_user_exists() {
    let db = SqliteStore::open_in_memory().unwrap();
    let helo = |user: &str, pass: &str| Helo {
        protocol_version: 6,
        username: Some(user.into()),
        password: Some(pass.into()),
        ..Helo::default()
    };
    assert!(!db.handle_helo(peer(), &helo("x", "")).unwrap().is_admin);
    db.upsert_user("root", "hunter2", true).unwrap();
    assert!(
        db.handle_helo(peer(), &helo("root", "hunter2"))
            .unwrap()
            .is_admin
    );
    assert!(db.handle_helo(peer(), &helo("root", "wrong")).is_err());
    assert!(db.handle_helo(peer(), &helo("x", "")).is_err());
}

#[test]
fn listings_read_the_funcs_and_history_tables() {
    let db = SqliteStore::open_in_memory().unwrap();
    let s = session();
    db.push(&s, &push_of("first", vec![1], push_mode::OVERRIDE))
        .unwrap();
    db.push(&s, &push_of("second", vec![2], push_mode::OVERRIDE))
        .unwrap();
    let popular = db.get_pop(&s, 10).unwrap();
    assert_eq!(popular.len(), 1);
    assert_eq!(popular[0].key, vec![5; 16]);
    assert_eq!(popular[0].info.name, "second");
    assert_eq!(popular[0].popularity, 2);
    assert!(db.get_pop(&s, 0).unwrap().is_empty());
    let hist = db.show_history(&s, 100).unwrap();
    assert_eq!(hist.len(), 2);
    assert!(hist[0].id > hist[1].id);
    assert_eq!(hist[0].func.info.name, "second");
    assert_eq!(hist[1].func.info.name, "first");
    assert_eq!(hist[0].username, "alice");
    assert_eq!(db.show_history(&s, 1).unwrap().len(), 1);
    let dumped = db.dump_md(&s, 100).unwrap();
    assert_eq!(dumped.len(), 1);
    assert_eq!(dumped[0].info.name, "second");
}

#[test]
fn func_histories_list_the_requested_keys_newest_first() {
    let db = SqliteStore::open_in_memory().unwrap();
    let s = session();
    db.push(&s, &push_of("first", vec![1], push_mode::OVERRIDE))
        .unwrap();
    db.push(&s, &push_of("second", vec![2], push_mode::OVERRIDE))
        .unwrap();
    let got = db.get_func_histories(&s, &[[5; 16], [9; 16]]).unwrap();
    assert_eq!(got.len(), 2);
    let names: Vec<&str> = got[0].iter().map(|r| r.func.info.name.as_str()).collect();
    assert_eq!(names, ["second", "first"]);
    assert!(got[1].is_empty());
}

#[test]
fn push_batches_list_the_versions_each_push_carried() {
    use crate::messages::{FuncInfoAndPattern, PatternId};
    let db = SqliteStore::open_in_memory().unwrap();
    let s = session();
    db.push(&s, &push_of("first", vec![1], push_mode::OVERRIDE))
        .unwrap();
    let mut second = push_of("second", vec![2], push_mode::OVERRIDE);
    second.contents.push(FuncInfoAndPattern {
        info: FuncInfo {
            name: "third".into(),
            size: 0x10,
            metadata: vec![3],
        },
        pattern: PatternId::md5([6; 16]),
    });
    db.push(&s, &second).unwrap();
    let batches = db.show_pushes(&s, 100).unwrap();
    assert_eq!(batches.len(), 2);
    assert!(batches[0].id > batches[1].id);
    assert_eq!(batches[0].username, "alice");
    let names: Vec<&str> = batches[0]
        .funcs
        .iter()
        .map(|f| f.info.name.as_str())
        .collect();
    assert_eq!(names, ["second", "third"]);
    assert_eq!(batches[1].funcs.len(), 1);
    assert_eq!(batches[1].funcs[0].info.name, "first");
    assert_eq!(batches[1].funcs[0].info.metadata, vec![1]);
    assert_eq!(db.show_pushes(&s, 1).unwrap().len(), 1);
}

#[test]
fn an_empty_key_is_a_bad_pattern() {
    let db = SqliteStore::open_in_memory().unwrap();
    let mut p = push_of("f", vec![], push_mode::OVERRIDE);
    p.contents[0].pattern.data.clear();
    assert_eq!(db.push(&session(), &p).unwrap(), vec![codes::BAD_PATTERN]);
}

#[test]
fn an_overlong_password_is_refused_before_hashing() {
    let db = SqliteStore::open_in_memory().unwrap();
    let long = "x".repeat(MAX_PASSWORD_LEN + 1);
    assert!(db.upsert_user("root", &long, false).is_err());
    db.upsert_user("root", "hunter2", false).unwrap();
    let helo = Helo {
        protocol_version: 6,
        username: Some("root".into()),
        password: Some("y".repeat(1 << 20)),
        ..Helo::default()
    };
    let started = std::time::Instant::now();
    assert!(db.handle_helo(peer(), &helo).is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn a_missing_random_source_stores_no_login() {
    assert!(random_salt(Path::new("/nonexistent/unlace-random")).is_err());
    assert!(random_salt(Path::new("/dev/urandom")).is_ok());
}

#[test]
fn an_open_session_is_revoked_once_a_user_exists() {
    let db = SqliteStore::open_in_memory().unwrap();
    let helo = Helo {
        protocol_version: 6,
        username: Some("guest".into()),
        ..Helo::default()
    };
    let accept = db.handle_helo(peer(), &helo).unwrap();
    assert!(accept.open);
    let s = Session {
        open: accept.open,
        ..session()
    };
    db.admit(&s).unwrap();
    db.upsert_user("root", "hunter2", true).unwrap();
    assert_eq!(
        db.admit(&s).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    db.admit(&session()).unwrap();
}

#[test]
fn a_non_md5_pattern_is_a_bad_pattern() {
    let db = SqliteStore::open_in_memory().unwrap();
    let mut p = push_of("f", vec![], push_mode::OVERRIDE);
    p.contents[0].pattern.kind = 2;
    assert_eq!(db.push(&session(), &p).unwrap(), vec![codes::BAD_PATTERN]);
    assert!(db.get(&[5; 16]).unwrap().is_none());
}

#[test]
fn a_store_from_before_push_funcs_links_its_old_pushes() {
    let dir = std::env::temp_dir().join(format!("unlace-lumina-mig-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.db");
    let _ = std::fs::remove_file(&path);
    {
        let db = SqliteStore::open(&path).unwrap();
        db.push(&session(), &push_of("f", vec![1], push_mode::OVERRIDE))
            .unwrap();
        let mut two = push_of("g", vec![2], push_mode::OVERRIDE);
        two.contents.push(FuncInfoAndPattern {
            info: FuncInfo {
                name: "h".into(),
                size: 4,
                metadata: vec![3],
            },
            pattern: PatternId::md5([8; 16]),
        });
        db.push(&session(), &two).unwrap();
        // Both pushes in one second, as two quick pushes are.
        db.conn()
            .execute_batch(
                "UPDATE pushes SET ts = 7; UPDATE history SET ts = 7; DROP TABLE push_funcs",
            )
            .unwrap();
    }
    let db = SqliteStore::open(&path).unwrap();
    let batches = db.show_pushes(&session(), 10).unwrap();
    assert_eq!(batches.len(), 2);
    let names = |b: &PushBatch| {
        b.funcs
            .iter()
            .map(|f| f.info.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&batches[0]), ["g", "h"]);
    assert_eq!(names(&batches[1]), ["f"]);
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
