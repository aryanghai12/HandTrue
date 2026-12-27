//! Storage under interruption, contention and malformed input (Phase 8 of the
//! v0.1.2 hardening audit; DECISIONS D116-D119).
//!
//! Every test states the durable state it expects after the fault, not only
//! that nothing panicked: which rows exist, how many, and whether the reducer
//! can still move.

mod common;

use common::{Env, Log};
use handtrue_core::db::{self, Db, Role};
use handtrue_core::event::{NewEvent, Payload};
use handtrue_core::{eventlog, reducer, spool};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

fn count(db: &Db, sql: &str) -> i64 {
    db.conn.query_row(sql, [], |r| r.get(0)).expect(sql)
}

fn age(path: &Path, by: Duration) {
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open to age");
    f.set_modified(SystemTime::now() - by).expect("age");
}

fn event(env: &Env, key: &str, hook_event: &str, ts_ms: i64, payload: &str) -> NewEvent {
    NewEvent {
        dedupe_key: key.into(),
        session_id: env.session.clone(),
        project_id: env.project_id(),
        agent_id: None,
        hook_event: hook_event.into(),
        tool_name: None,
        tool_use_id: None,
        ts_ms,
        payload: payload.into(),
        project: Some(env.project_info()),
    }
}

fn prompt_payload(text: &str) -> String {
    Payload {
        prompt: Some(text.into()),
        ..Default::default()
    }
    .to_json()
}

/// Writes a spool file as `spool::write` names it, with raw contents.
fn raw_spool(env: &Env, name: &str, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(env.spool_dir()).unwrap();
    let path = env.spool_dir().join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn cursor(db: &Db) -> i64 {
    db::cursor(&db.conn).expect("cursor")
}

fn max_event_id(db: &Db) -> i64 {
    count(db, "SELECT COALESCE(MAX(id), 0) FROM events")
}

// ================================================ malformed spool input

/// D116. A spool file whose JSON parses, but whose `payload` string is not
/// JSON, was stored as an event. The reducer's ordering and scan queries run
/// `json_extract` over every event of a session, and SQLite raises "malformed
/// JSON" on it: every reduction failed from then on, for every session,
/// because the cursor is shared.
#[test]
fn a_spooled_event_with_a_malformed_payload_does_not_stop_the_reducer() {
    let mut log = Log::new();
    log.prompt("fix the login test and keep the session cookie");
    log.reduce();
    let base = log.ts;

    // The poisoned file, and a good spooled event of the same session behind
    // it: the good one is what makes the reducer read the session's payloads.
    let bad = event(&log.env, "bad-payload", "Stop", base - 500, "{not json");
    let text = serde_json::to_string(&bad).unwrap();
    raw_spool(
        &log.env,
        &format!("{}-1-aaaa.jsonl", base - 500),
        text.as_bytes(),
    );
    let good = event(
        &log.env,
        "good-late",
        "UserPromptSubmit",
        base - 400,
        &prompt_payload("also never delete the audit log"),
    );
    spool::write(&log.env.spool_dir(), &good).unwrap();

    // A later direct event of another session must still be reduced.
    log.switch_session("other-session");
    log.prompt("an unrelated task in another session");

    let result = reducer::reduce_all(&mut log.db.conn, Some(&log.env.spool_dir()));
    assert!(result.is_ok(), "the reducer stopped: {result:?}");
    assert_eq!(
        cursor(&log.db),
        max_event_id(&log.db),
        "the cursor reached the end"
    );
    assert_eq!(
        count(
            &log.db,
            "SELECT COUNT(*) FROM events WHERE dedupe_key = 'bad-payload'"
        ),
        0,
        "a payload that is not JSON is not an event"
    );
    assert_eq!(
        count(
            &log.db,
            "SELECT COUNT(*) FROM events WHERE dedupe_key = 'good-late'"
        ),
        1
    );
    assert_eq!(
        count(
            &log.db,
            "SELECT COUNT(*) FROM intents WHERE session_id = 'other-session'"
        ),
        1,
        "the other session was reduced"
    );
    // Kept for inspection, out of the ingestion path.
    assert!(log.env.spool_dir().join("bad").is_dir());
    assert_eq!(spool::backlog(&log.env.spool_dir()), 0);
}

/// D116. The same poisoned payload already in `events` -- written by a build
/// before ingestion checked it -- must not wedge the reducer either.
#[test]
fn a_stored_event_with_a_malformed_payload_does_not_stop_the_reducer() {
    let mut log = Log::new();
    log.prompt("fix the login test");
    log.reduce();
    let base = log.ts;
    let mut bad = event(&log.env, "bad-row", "PostToolUse", base + 10, "{not json");
    bad.tool_name = Some("Edit".into());
    eventlog::append(&mut log.db.conn, &bad).unwrap();
    // The Stop hook's scan reads unreduced edit events' paths.
    handtrue_core::reducer::scan_paths(&log.db.conn, &log.session(), 64).expect("scan paths");
    let result = reducer::reduce_all(&mut log.db.conn, None);
    assert!(result.is_ok(), "{result:?}");

    // A spooled event that opens a batch: the reducer reads the session back
    // from it, and the first row it reaches is the malformed one.
    let good = event(
        &log.env,
        "good-late",
        "UserPromptSubmit",
        base + 20,
        &prompt_payload("also never delete the audit log"),
    );
    spool::write(&log.env.spool_dir(), &good).unwrap();
    let result = reducer::reduce_all(&mut log.db.conn, Some(&log.env.spool_dir()));
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(cursor(&log.db), max_event_id(&log.db));
    assert_eq!(
        count(
            &log.db,
            "SELECT COUNT(*) FROM events WHERE dedupe_key = 'good-late'"
        ),
        1
    );
}

/// D117. A spool file that is not UTF-8 was skipped by every ingestion and
/// never quarantined: it stayed in the spool, re-read by every reducer, and
/// counted in the backlog `doctor` reports, forever.
#[test]
fn a_spool_file_that_is_not_utf8_is_quarantined_once_old() {
    let env = Env::new();
    let mut db = env.open_db();
    let path = raw_spool(&env, "1-1-ffff.jsonl", &[0xff, 0xfe, 0x7b, 0x00, 0xc3]);
    // Young: left alone -- it may still be being written.
    assert_eq!(
        spool::ingest(&mut db.conn, &env.spool_dir(), 10).unwrap(),
        0
    );
    assert!(path.exists());
    age(&path, Duration::from_secs(60));
    assert_eq!(
        spool::ingest(&mut db.conn, &env.spool_dir(), 10).unwrap(),
        0
    );
    assert!(!path.exists(), "still in the ingestion path");
    assert!(env.spool_dir().join("bad").join("1-1-ffff.jsonl").exists());
    assert_eq!(spool::backlog(&env.spool_dir()), 0);
}

/// Mandatory boundary 3: a spool append that stopped part way (the process
/// died inside `write_all`). The partial file is never ingested as an event,
/// is left while it could still be completing, and is quarantined after;
/// complete files around it are ingested normally.
#[test]
fn a_partially_written_spool_file_is_never_ingested() {
    let env = Env::new();
    let mut db = env.open_db();
    let whole = event(&env, "whole", "Stop", 10, "{}");
    let line = serde_json::to_string(&whole).unwrap();
    let cut = raw_spool(&env, "5-1-aaaa.jsonl", &line.as_bytes()[..line.len() / 2]);
    let empty = raw_spool(&env, "6-1-bbbb.jsonl", b"");
    // Complete but without its final newline: a whole record.
    let mut done = whole.clone();
    done.dedupe_key = "no-newline".into();
    raw_spool(
        &env,
        "7-1-cccc.jsonl",
        serde_json::to_string(&done).unwrap().as_bytes(),
    );
    spool::write(&env.spool_dir(), &whole).unwrap();

    assert_eq!(
        spool::ingest(&mut db.conn, &env.spool_dir(), 10).unwrap(),
        2
    );
    assert!(cut.exists() && empty.exists(), "young partial files wait");
    for p in [&cut, &empty] {
        age(p, Duration::from_secs(60));
    }
    assert_eq!(
        spool::ingest(&mut db.conn, &env.spool_dir(), 10).unwrap(),
        0
    );
    assert_eq!(spool::backlog(&env.spool_dir()), 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 2);
}

// ============================================== interruption boundaries

/// Mandatory boundary 1: a write that never committed leaves nothing, and the
/// same event written again is stored once.
#[test]
fn an_uncommitted_event_write_leaves_nothing_behind() {
    let env = Env::new();
    let mut db = env.open_db();
    let ev = event(&env, "k1", "Stop", 1, "{}");
    {
        let tx = db.conn.transaction().unwrap();
        eventlog::insert_event(&tx, &ev).unwrap();
        // Dropped: the process died before COMMIT.
    }
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 0);
    assert_eq!(eventlog::append(&mut db.conn, &ev).unwrap(), Some(1));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 1);
}

/// Mandatory boundary 2: the commit landed but the process died before it
/// could disarm its pending event, so the watchdog spooled it as well. The
/// event is stored once.
#[test]
fn an_event_both_committed_and_spooled_is_stored_once() {
    let env = Env::new();
    let mut db = env.open_db();
    let ev = event(&env, "k1", "Stop", 1, "{}");
    eventlog::append(&mut db.conn, &ev).unwrap();
    spool::write(&env.spool_dir(), &ev).unwrap();
    reducer::reduce_all(&mut db.conn, Some(&env.spool_dir())).unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 1);
    // The directly written row is the one kept: it was not spooled.
    let spooled: i64 = db
        .conn
        .query_row(
            "SELECT COALESCE(json_extract(payload, '$.spooled'), 0) FROM events",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(spooled, 0);
}

/// Mandatory boundary 4: spool replay interrupted before its commit (nothing
/// stored, files kept) and after it (stored, files not yet deleted). Replaying
/// again stores each event exactly once and folds to the same state as one
/// clean ingestion.
#[test]
fn spool_replay_interrupted_on_either_side_of_its_commit_is_idempotent() {
    let clean = spooled_session();
    let mut clean_db = clean.open_db();
    reducer::reduce_all(&mut clean_db.conn, Some(&clean.spool_dir())).unwrap();
    let expected = state_of(&clean_db);

    let env = spooled_session();
    let files: Vec<(PathBuf, Vec<u8>)> = spool::pending(&env.spool_dir())
        .into_iter()
        .map(|p| {
            let b = std::fs::read(&p).unwrap();
            (p, b)
        })
        .collect();
    let mut db = env.open_db();
    // Before the commit: the transaction is dropped.
    {
        let tx = db.conn.transaction().unwrap();
        for (p, _) in &files {
            let ev: NewEvent = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
            eventlog::insert_event(&tx, &ev).unwrap();
        }
    }
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 0);
    // After the commit, before the deletions: every file comes back.
    reducer::reduce_all(&mut db.conn, Some(&env.spool_dir())).unwrap();
    for (p, b) in &files {
        std::fs::write(p, b).unwrap();
    }
    for _ in 0..3 {
        reducer::reduce_all(&mut db.conn, Some(&env.spool_dir())).unwrap();
    }
    assert_eq!(state_of(&db), expected);
    assert_eq!(spool::backlog(&env.spool_dir()), 0);
}

/// A session whose events all went to the spool, in no particular order.
fn spooled_session() -> Env {
    let env = Env::new();
    drop(env.open_db());
    let texts = [
        "fix the flaky logout test",
        "do not modify the tests",
        "try the retry decorator instead",
    ];
    for (i, t) in texts.iter().enumerate().rev() {
        let ev = event(
            &env,
            &format!("p{i}"),
            "UserPromptSubmit",
            common::BASE_MS + 1_000 * i as i64,
            &prompt_payload(t),
        );
        spool::write(&env.spool_dir(), &ev).unwrap();
    }
    env
}

/// The derived state a reduction produces, without row ids.
fn state_of(db: &Db) -> Vec<String> {
    let mut out = Vec::new();
    for sql in [
        "SELECT dedupe_key || '|' || ts_ms FROM events ORDER BY dedupe_key",
        "SELECT level || '|' || text || '|' || COALESCE(superseded_ms, -1) FROM intents ORDER BY level, text",
        "SELECT kind || '|' || text FROM constraints ORDER BY text",
        "SELECT session_id || '|' || epoch FROM sessions ORDER BY session_id",
        "SELECT 'cursor|' || (last_event_id = (SELECT MAX(id) FROM events)) FROM reducer_cursor",
    ] {
        let mut stmt = db.conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        out.extend(rows.map(|r| r.unwrap()));
    }
    out
}

/// Mandatory boundary 5: a reduction interrupted before its batch commits
/// (here by a panic at the commit seam) leaves cursor and projection exactly
/// as they were, and the next reduction reaches the state an uninterrupted
/// one does.
#[cfg(feature = "fault-injection")]
#[test]
fn a_reduction_interrupted_before_its_commit_leaves_no_partial_state() {
    let build = || {
        let mut log = Log::new();
        log.env.write_file("src/a.rs", "v0\n");
        log.prompt("fix the flaky logout test and do not modify the tests");
        for i in 1..6 {
            log.edit("src/a.rs", &format!("v{i}\n"));
            log.command_fail("pytest -x", 1, "FAILED tests/test_a.py::test_x");
        }
        log
    };
    let mut clean = build();
    clean.reduce();
    let expected = state_of(&clean.db);

    let mut log = build();
    let before = state_of(&log.db);
    handtrue_core::reducer::BEFORE_BATCH_COMMIT.with(|h| {
        *h.borrow_mut() = Some(Box::new(|| panic!("interrupted before commit")));
    });
    let spool_dir = log.env.spool_dir();
    let conn = &mut log.db.conn;
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reducer::reduce_all(conn, Some(&spool_dir))
    }));
    assert!(r.is_err(), "the seam fired");
    assert_eq!(state_of(&log.db), before, "nothing of the batch is visible");
    assert_eq!(cursor(&log.db), 0);
    log.reduce();
    assert_eq!(state_of(&log.db), expected);
}

// ========================================================= schema / health

fn enabled_env() -> Env {
    let env = Env::new();
    std::fs::write(env.settings_path(), "{}\n").unwrap();
    let out = env
        .cmd()
        .env("HANDTRUE_CLAUDE_VERSION", "2.1.280")
        .arg("enable")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    env
}

fn status_json(env: &Env) -> (i32, Value) {
    let out = env
        .cmd()
        .env("HANDTRUE_CLAUDE_VERSION", "2.1.280")
        .args(["status", "--json"])
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        serde_json::from_slice(&out.stdout).expect("status json"),
    )
}

/// D118. With a database no hook can write to -- a newer schema, or a
/// migration that cannot complete -- `handtrue status` reported healthy (exit 0)
/// while every hook was a no-op.
#[test]
fn status_is_not_healthy_when_hooks_cannot_use_the_database() {
    let env = enabled_env();
    drop(env.open_db());
    let (code, v) = status_json(&env);
    assert_eq!((code, &v["healthy"]), (0, &json!(true)), "{v}");

    {
        let db = env.open_db();
        db.conn.execute_batch("PRAGMA user_version = 99").unwrap();
    }
    let (code, v) = status_json(&env);
    assert_eq!(v["healthy"], json!(false), "{v}");
    assert_eq!(code, 1);
    assert!(
        v["database_error"].as_str().unwrap_or("").contains("newer"),
        "{v}"
    );
    let text = String::from_utf8_lossy(
        &env.cmd()
            .env("HANDTRUE_CLAUDE_VERSION", "2.1.280")
            .arg("status")
            .output()
            .unwrap()
            .stdout,
    )
    .into_owned();
    assert!(
        text.contains("Database:") && text.contains("newer"),
        "{text}"
    );
}

/// Builds a v2 database: the current schema without what v3 and v4 added,
/// stamped 2. The tables v4 dropped are left out: it drops what is there.
fn v2_database(path: &Path) {
    assert_eq!(db::SCHEMA_VERSION, 4, "update this fixture with the schema");
    drop(Db::open(path, Role::Cli).unwrap());
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(
        "DROP TABLE constraints; DROP TABLE disk_versions; PRAGMA user_version = 2;",
    )
    .unwrap();
}

/// An old supported database migrates in place and keeps its rows.
#[test]
fn a_v2_database_migrates_to_the_current_schema_with_its_rows() {
    let env = Env::new();
    v2_database(&env.db_path());
    {
        let conn = rusqlite::Connection::open(env.db_path()).unwrap();
        conn.execute(
            "INSERT INTO events (dedupe_key, session_id, project_id, hook_event, ts_ms, payload) \
             VALUES ('old', 's', 'p', 'Stop', 1, '{}')",
            [],
        )
        .unwrap();
    }
    let db = Db::open(&env.db_path(), Role::HookAppend).expect("migrates");
    assert_eq!(db::user_version(&db.conn).unwrap(), db::SCHEMA_VERSION);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM constraints"), 0);
    assert_eq!(db::journal_mode(&db.conn).unwrap(), "wal");
}

/// A migration that cannot complete is rolled back whole: the file keeps its
/// old version and every row, hooks fail open and spool, and `status` and
/// `doctor` say so. The next binary that can migrate it does.
#[test]
fn a_failed_migration_leaves_the_old_database_intact_and_is_reported() {
    let env = enabled_env();
    v2_database(&env.db_path());
    {
        let conn = rusqlite::Connection::open(env.db_path()).unwrap();
        conn.execute(
            "INSERT INTO events (dedupe_key, session_id, project_id, hook_event, ts_ms, payload) \
             VALUES ('old', 's', 'p', 'Stop', 1, '{}')",
            [],
        )
        .unwrap();
        // Something v3 would create, already there in another shape.
        conn.execute_batch("CREATE TABLE constraints (x INTEGER);")
            .unwrap();
    }
    assert!(Db::open(&env.db_path(), Role::Cli).is_err());
    let check = rusqlite::Connection::open(env.db_path()).unwrap();
    assert_eq!(db::user_version(&check).unwrap(), 2, "not half migrated");
    assert_eq!(
        check
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    drop(check);

    let hook = env.hook("stop", &{
        let mut p = env.base_payload("Stop");
        p["stop_hook_active"] = json!(false);
        p
    });
    hook.assert_contract();
    assert_eq!(
        spool::backlog(&env.spool_dir()),
        1,
        "the event waits in the spool"
    );

    let (code, v) = status_json(&env);
    assert_eq!((code, &v["healthy"]), (1, &json!(false)), "{v}");
    let doctor = env
        .cmd()
        .env("HANDTRUE_CLAUDE_VERSION", "2.1.280")
        .arg("doctor")
        .output()
        .unwrap();
    assert_eq!(doctor.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&doctor.stdout).contains("database will not open"));

    // Repaired (the conflicting table removed): the migration completes and
    // the spooled event lands.
    {
        let conn = rusqlite::Connection::open(env.db_path()).unwrap();
        conn.execute_batch("DROP TABLE constraints;").unwrap();
    }
    env.drain();
    let db = env.open_db();
    assert_eq!(db::user_version(&db.conn).unwrap(), db::SCHEMA_VERSION);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 2);
}

/// A future schema is never rewritten: not by a hook, not by the CLI, not by
/// `reduce`.
#[test]
fn a_future_schema_is_never_rewritten_or_downgraded() {
    let env = Env::new();
    {
        let db = env.open_db();
        db.conn.execute_batch("PRAGMA user_version = 99").unwrap();
    }
    let before = std::fs::read(env.db_path()).unwrap();
    for (sub, payload) in [
        ("session-start", env.base_payload("SessionStart")),
        ("stop", env.base_payload("Stop")),
    ] {
        env.hook(sub, &payload).assert_contract();
    }
    let _ = env.reduce();
    let _ = env
        .cmd()
        .env("HANDTRUE_CLAUDE_VERSION", "2.1.280")
        .args(["status", "--json"])
        .output();
    let _ = env.cmd().args(["pickup", "--list"]).output();
    let check = rusqlite::Connection::open_with_flags(
        env.db_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(db::user_version(&check).unwrap(), 99);
    drop(check);
    assert_eq!(
        std::fs::read(env.db_path()).unwrap(),
        before,
        "byte-identical"
    );
    assert!(
        spool::backlog(&env.spool_dir()) >= 2,
        "events kept for a later binary"
    );
}

// =============================================================== concurrency

/// Concurrent writers, each on its own connection with the hook's lock
/// budget, spooling on `Busy` as the hook does; then a replay. Every event is
/// stored exactly once, over several rounds.
#[test]
fn concurrent_writers_and_a_replaying_reducer_lose_and_duplicate_nothing() {
    for round in 0..3 {
        let env = Env::new();
        drop(env.open_db());
        let writers = 8;
        let per = 40;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(writers + 1));
        let mut handles = Vec::new();
        for w in 0..writers {
            let (db_path, spool_dir, barrier) = (env.db_path(), env.spool_dir(), barrier.clone());
            let evs: Vec<NewEvent> = (0..per)
                .map(|i| event(&env, &format!("r{round}-w{w}-e{i}"), "Stop", i as i64, "{}"))
                .collect();
            handles.push(std::thread::spawn(move || {
                let mut db = Db::open(&db_path, Role::HookAppend).expect("open");
                barrier.wait();
                let mut spooled = 0;
                for ev in evs {
                    match eventlog::append(&mut db.conn, &ev) {
                        Ok(_) => {}
                        Err(_) => {
                            spool::write(&spool_dir, &ev).expect("spool");
                            spooled += 1;
                        }
                    }
                }
                spooled
            }));
        }
        // A reducer draining the spool while the writers run.
        let (db_path, spool_dir) = (env.db_path(), env.spool_dir());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let reducer_thread = std::thread::spawn(move || {
            barrier.wait();
            let mut db = Db::open(&db_path, Role::Reduce).expect("open");
            while !stop2.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = reducer::reduce_all(&mut db.conn, Some(&spool_dir));
            }
        });
        let spooled: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        reducer_thread.join().unwrap();
        let mut db = env.open_db();
        reducer::reduce_all(&mut db.conn, Some(&env.spool_dir())).unwrap();
        assert_eq!(
            count(&db, "SELECT COUNT(*) FROM events") as usize,
            writers * per,
            "round {round}: {spooled} spooled"
        );
        assert_eq!(
            count(&db, "SELECT COUNT(DISTINCT dedupe_key) FROM events") as usize,
            writers * per
        );
        assert_eq!(spool::backlog(&env.spool_dir()), 0);
        assert_eq!(cursor(&db), max_event_id(&db));
    }
}

/// Concurrent reducers over one ledger that includes late spooled events:
/// the projection equals a single reducer's, over several rounds.
#[test]
fn concurrent_reducers_fold_to_the_single_reducer_state() {
    let expected = {
        let mut log = mixed_ledger();
        log.reduce();
        state_of(&log.db)
    };
    for _round in 0..4 {
        let log = mixed_ledger();
        let env = log.into_env();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (db_path, spool_dir, barrier) =
                    (env.db_path(), env.spool_dir(), barrier.clone());
                std::thread::spawn(move || {
                    let mut db = Db::open(&db_path, Role::Reduce).expect("open");
                    db.conn.busy_timeout(Duration::from_secs(10)).unwrap();
                    barrier.wait();
                    for _ in 0..3 {
                        reducer::reduce_all(&mut db.conn, Some(&spool_dir)).expect("reduce");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let db = env.open_db();
        assert_eq!(state_of(&db), expected);
    }
}

/// Direct events, with spooled ones that belong earlier waiting in the spool.
fn mixed_ledger() -> Log {
    let mut log = Log::new();
    log.prompt("fix the flaky logout test");
    log.prompt("do not modify the tests");
    let t = log.ts;
    for (i, text) in [
        "also keep the cookie behaviour",
        "never delete the audit log",
    ]
    .iter()
    .enumerate()
    {
        let ev = event(
            &log.env,
            &format!("late{i}"),
            "UserPromptSubmit",
            t - 1_500 + i as i64,
            &prompt_payload(text),
        );
        spool::write(&log.env.spool_dir(), &ev).unwrap();
    }
    log.prompt("now make the retry idempotent");
    log
}

/// Hook processes writing concurrently while others are killed mid-flight:
/// the database stays intact, nothing is duplicated, and every hook that
/// finished has its event stored.
#[test]
fn killed_and_finished_hooks_together_leave_an_intact_deduplicated_ledger() {
    let env = Env::new();
    drop(env.open_db());
    let n = 24;
    let mut children = Vec::new();
    for i in 0..n {
        let mut p = env.base_payload("PostToolUse");
        p["tool_name"] = json!("Read");
        p["tool_use_id"] = json!(format!("t{i}"));
        p["tool_input"] = json!({ "file_path": env.project.join(format!("f{i}.rs")) });
        let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("handtrue"))
            .args(["hook", "post-tool-use"])
            .env("HANDTRUE_HOME", &env.home)
            .env("CLAUDE_PROJECT_DIR", &env.project)
            .env("HANDTRUE_TEST_WATCHDOG_MS", "60000")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        use std::io::Write;
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(p.to_string().as_bytes());
        children.push(child);
    }
    let mut finished = Vec::new();
    for (i, mut c) in children.into_iter().enumerate() {
        if i % 3 == 0 {
            let _ = c.kill();
            let _ = c.wait();
        } else {
            let st = c.wait().unwrap();
            assert_eq!(st.code(), Some(0));
            finished.push(format!("t{i}"));
        }
    }
    env.drain();
    let db = env.open_db();
    let ok: String = db
        .conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ok, "ok");
    assert_eq!(
        count(&db, "SELECT COUNT(*) FROM events"),
        count(&db, "SELECT COUNT(DISTINCT tool_use_id) FROM events"),
        "no duplicate logical events"
    );
    for t in finished {
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE tool_use_id = ?1",
                [&t],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{t} finished but is missing");
    }
}

// ============================== confirmation evidence that went to the spool

/// Overwrites the first page of the events table, as a bad sector or a cut
/// copy would. The file still opens: page 1, with the schema, is untouched.
fn damage_events_table(env: &Env) {
    let db = env.open_db();
    db.conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    let page: u64 = db
        .conn
        .query_row(
            "SELECT rootpage FROM sqlite_master WHERE name = 'events'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap() as u64;
    drop(db);
    use std::io::{Seek, SeekFrom, Write};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .open(env.db_path())
        .unwrap();
    f.seek(SeekFrom::Start((page - 1) * 4096)).unwrap();
    f.write_all(&[0x42; 4096]).unwrap();
}

fn read_event(env: &Env, id: &str) -> Value {
    let mut payload = env.base_payload("PostToolUse");
    payload["tool_name"] = json!("Read");
    payload["tool_use_id"] = json!(id);
    payload["tool_input"] = json!({ "file_path": env.project.join("src/a.rs") });
    payload
}

fn moved_aside(env: &Env) -> usize {
    std::fs::read_dir(&env.home)
        .unwrap()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.contains(".corrupt-") && !name.ends_with("-wal") && !name.ends_with("-shm")
        })
        .count()
}

/// D177: a database damaged past its first page opened every time and failed
/// at every use, so events went to the spool for good, and nothing ever
/// replaced it. The next reduction moves it aside and stores them.
#[test]
fn a_database_damaged_past_its_first_page_is_replaced_and_no_new_event_is_lost() {
    let env = Env::new();
    env.write_file("src/a.rs", "x\n");
    env.hook("post-tool-use", &read_event(&env, "before"));
    env.reduce();
    damage_events_table(&env);
    for id in ["t1", "t2", "t3"] {
        env.hook("post-tool-use", &read_event(&env, id))
            .assert_contract();
    }
    env.reduce().assert_contract();
    assert_eq!(moved_aside(&env), 1);
    assert_eq!(spool::backlog(&env.spool_dir()), 0);
    let db = env.open_db();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM events"), 3);
    assert_eq!(db::damage(&db.conn), None);
    drop(db);
    // It works again, and a sound database is left where it is.
    env.hook("post-tool-use", &read_event(&env, "t4"));
    env.reduce();
    assert_eq!(moved_aside(&env), 1);
    assert_eq!(count(&env.open_db(), "SELECT COUNT(*) FROM events"), 4);
}

/// The same, met by the commands: none calls it healthy or empty, and
/// `handtrue pickup` replaces it and says so on stderr.
#[test]
fn the_commands_say_a_database_is_damaged() {
    let env = Env::new();
    env.write_file("src/a.rs", "x\n");
    env.hook("post-tool-use", &read_event(&env, "before"));
    env.reduce();
    damage_events_table(&env);
    env.hook("post-tool-use", &read_event(&env, "after"));

    let run = |args: &[&str]| env.cmd().args(args).output().unwrap();
    let status: Value = serde_json::from_slice(&run(&["status", "--json"]).stdout).unwrap();
    assert_eq!(status["healthy"], false);
    assert!(status["database_error"].is_string(), "{status}");
    let doctor = run(&["doctor"]);
    assert_eq!(doctor.status.code(), Some(1));
    let said = String::from_utf8_lossy(&doctor.stdout).into_owned();
    assert!(said.contains("database is damaged"), "{said}");

    let pickup = run(&["pickup", "--list"]);
    let err = String::from_utf8_lossy(&pickup.stderr).into_owned();
    assert!(err.contains("The database was damaged"), "{err}");
    assert_eq!(moved_aside(&env), 1);
    assert_eq!(count(&env.open_db(), "SELECT COUNT(*) FROM events"), 1);
}

/// One damaged so that it does not open is replaced by the first command that
/// needs it, `status` and `doctor` included, and that command says so.
#[test]
fn a_command_that_replaces_a_database_says_so() {
    for args in [vec!["status"], vec!["doctor"], vec!["pickup", "--list"]] {
        let env = Env::new();
        std::fs::write(env.db_path(), [0x42; 8192]).unwrap();
        let out = env.cmd().args(&args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(err.contains("The database was damaged"), "{args:?}: {err}");
        assert_eq!(moved_aside(&env), 1);
        let again = env.cmd().args(&args).output().unwrap();
        assert!(again.stderr.is_empty(), "{args:?}");
    }
}

/// `handtrue pickup` on a database it may not use says that, not that there
/// is none.
#[test]
fn pickup_says_why_a_database_cannot_be_used() {
    let env = Env::new();
    env.open_db()
        .conn
        .execute_batch("PRAGMA user_version = 99")
        .unwrap();
    let out = env.cmd().args(["pickup", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    let said = said["error"].as_str().unwrap();
    assert!(said.contains("newer than this binary"), "{said}");
}

/// Hooks and reductions meeting one damaged database at once: it is replaced
/// once, and every event sent after the damage is stored.
#[test]
fn processes_meeting_a_damaged_database_replace_it_once() {
    for round in 0..4 {
        let env = Env::new();
        env.write_file("src/a.rs", "x\n");
        env.hook("post-tool-use", &read_event(&env, "before"));
        env.reduce();
        damage_events_table(&env);
        std::thread::scope(|s| {
            for p in 0..6 {
                let env = &env;
                s.spawn(move || {
                    env.hook("post-tool-use", &read_event(env, &format!("p{p}")))
                        .assert_contract();
                    env.reduce().assert_contract();
                });
            }
        });
        env.reduce();
        assert_eq!(moved_aside(&env), 1, "round {round}");
        env.assert_event_count(6);
    }
}
