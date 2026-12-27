//! Hook runtime (§8): always exit 0, stdout is empty or exactly one JSON
//! object, stderr is always empty, panics are contained, and an internal
//! watchdog abandons work rather than delaying Claude Code (§4).

use crate::home;
use crate::log;
use crate::normalize::{self, FileResponse, HookInput, ShellResponse, ToolInput};
use crate::options::{Feature, Options};
use crate::{gitcmd, held, pickup, settings, statefile};
use handtrue_core::db::{is_corrupt, Db, DbError, Role};
use handtrue_core::event::{
    limits, FileObservation, GitObservation, NewEvent, Payload, ProjectInfo,
};
use handtrue_core::model::{hook_event as he, tools};
use handtrue_core::reducer::{self, ReduceOptions};
use handtrue_core::{
    changes, coauthor, eventlog, evidence, git, handoff, hash, paths, shell, spool, text, time,
    todo,
};
use std::io::{Read, Write};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Watchdog for synchronous hooks (§4).
const WATCHDOG_SYNC_MS: u64 = 250;
/// Watchdog for the async reducer (§4).
const WATCHDOG_REDUCE_MS: u64 = 1_000;
/// Reducer deadline, inside the async watchdog.
const REDUCE_DEADLINE_MS: u64 = 900;
/// When a synchronous hook stops looking at the disk and the ledger for what
/// it shows, counted from its start and inside the watchdog: what is not
/// known by then is said to be unknown (DECISIONS D158).
const LOOK_UNTIL_MS: u64 = 170;
/// The latest a synchronous hook starts writing the state file.
const STATE_FILE_UNTIL_MS: u64 = 200;
/// When the reducer stops reading files to remember what they hold.
const REMEMBER_UNTIL_MS: u64 = 700;
/// Longest wait for `git log` after a commit.
const GIT_LOG_MS: u64 = 120;
/// Hard cap on stdin (§8.1 rule 4).
const MAX_STDIN: usize = 64 * 1024 * 1024;
/// Stdin a `UserPromptSubmit` is parsed from. Larger input is not parsed:
/// the event records only that a prompt of that size arrived
/// ([`user_prompt_oversize`]).
///
/// Set from measurement on the release build (DECISIONS D81): parsing a
/// prompt's JSON costs up to ~4 ms per MB when the text is escape-heavy
/// (`\n` everywhere), so a prompt near the 64 MiB cap spent the whole 250 ms
/// watchdog in reading and parsing, before any record of it could be armed,
/// and was lost outright. At this bound the worst shape measured, read,
/// parsed, examined and written, finishes in about two thirds of the
/// deadline. A prompt of 16 MiB is some four million tokens: no model's
/// context holds it, so no turn anyone can take is cut off.
const PROMPT_MAX_STDIN: usize = 16 * 1024 * 1024;
/// Files rehashed around a git restore-family command (§8.3).
const GIT_HASH_MAX_FILES: usize = 64;

/// Guards stdout so the watchdog can never truncate a partial write.
static EMITTED: Mutex<bool> = Mutex::new(false);

/// Whether this hook has written its one object already.
fn emitted() -> bool {
    *EMITTED.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit(json: &str) -> bool {
    let mut guard = EMITTED.lock().unwrap_or_else(|e| e.into_inner());
    if *guard {
        return false;
    }
    let mut out = std::io::stdout().lock();
    if out.write_all(json.as_bytes()).is_err() || out.write_all(b"\n").is_err() {
        return false;
    }
    let _ = out.flush();
    *guard = true;
    true
}

/// The events currently being persisted. The watchdog spools them on the way
/// out, so a deadline that fires mid-write still loses nothing (§10.3).
///
/// A handler arms its event before it opens the database, not after: the
/// open can wait out a lock, and a deadline there left nothing to spool --
/// 20 of 200 events in a storm of hooks, lost without a trace (D145).
static PENDING: Mutex<Vec<(PathBuf, NewEvent)>> = Mutex::new(Vec::new());

fn arm_pending(dir: PathBuf, ev: &NewEvent) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = vec![(dir, ev.clone())];
}

/// A write to the spool that takes longer than the deadline leaves.
fn stall_spool_write() {
    #[cfg(feature = "fault-injection")]
    if let Some(ms) = std::env::var("HANDTRUE_TEST_STALL_SPOOL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

fn disarm_pending() {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Writes any armed events to the spool, returning whether there were any.
/// Duplicates are harmless: ingestion deduplicates on `dedupe_key`.
///
/// The lock is held until the files are whole. The watchdog and the end of the
/// hook both come here and both end the process, so one that found the list
/// already taken would cut off the other's write.
fn flush_pending() -> bool {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let any = !pending.is_empty();
    for (dir, ev) in pending.iter() {
        let _ = spool::write(dir, ev);
    }
    pending.clear();
    any
}

/// Writes `ev` to the spool in place of what is armed. What is armed is let go
/// of only once the file is whole, and the watchdog waits for that: it used to
/// be let go of first, and a deadline during the write lost the event (D174).
fn spool_armed(dir: &Path, ev: &NewEvent) -> std::io::Result<()> {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    stall_spool_write();
    spool::write(dir, ev)?;
    pending.clear();
    Ok(())
}

/// How far a hook has got, for the watchdog's report when it leaves with
/// nothing armed: an event it never got to record is lost, and that is
/// written to `errors.log` rather than passing in silence (D145).
static STAGE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const STAGE_STARTED: u8 = 0;
const STAGE_READ: u8 = 1;
const STAGE_PARSED: u8 = 2;
const STAGE_CONTEXT: u8 = 3;
const STAGE_DONE: u8 = 4;

fn stage(s: u8) {
    STAGE.store(s, std::sync::atomic::Ordering::SeqCst);
}

fn stage_name(s: u8) -> &'static str {
    match s {
        STAGE_STARTED => "reading its input",
        STAGE_READ => "parsing its input",
        STAGE_PARSED => "resolving the workspace",
        STAGE_CONTEXT => "the handler, before its event was armed",
        _ => "finishing",
    }
}

fn start_watchdog(ms: u64, home: Option<PathBuf>, label: String) {
    let _ = std::thread::Builder::new()
        .name("handtrue-watchdog".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            // Wait for any in-flight write, then leave without further work.
            let _guard = EMITTED.lock().unwrap_or_else(|e| e.into_inner());
            let spooled = flush_pending();
            let at = STAGE.load(std::sync::atomic::Ordering::SeqCst);
            if !spooled && at != STAGE_DONE && label != "reduce" {
                log::error(
                    home.as_deref(),
                    &label,
                    None,
                    format!(
                        "deadline ({ms} ms) reached in {} with no event armed: whatever this \
                         hook would have recorded is lost",
                        stage_name(at)
                    ),
                );
            }
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        });
}

/// Replaces the default panic hook so nothing ever reaches stderr (§8.1).
fn silence_panics(home: Option<PathBuf>, label: String) {
    std::panic::set_hook(Box::new(move |info| {
        log::error(home.as_deref(), &label, None, format!("panic: {info}"));
    }));
}

/// Stdin up to `cap` bytes, and how many bytes arrived in all.
fn read_stdin_capped(cap: usize) -> (Vec<u8>, usize) {
    let mut buf: Vec<u8> = Vec::with_capacity(8 * 1024);
    let mut chunk = [0u8; 64 * 1024];
    let mut stdin = std::io::stdin().lock();
    let mut total = 0usize;
    loop {
        match stdin.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                if buf.len() < cap {
                    let take = n.min(cap - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                }
                // Beyond the cap we keep draining so the writer never blocks.
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (buf, total)
}

#[cfg(feature = "fault-injection")]
fn fault_injection(sub: &str) {
    if let Ok(target) = std::env::var("HANDTRUE_TEST_PANIC") {
        if target == "all" || target == sub {
            panic!("injected panic in {sub}");
        }
    }
    if let Ok(ms) = std::env::var("HANDTRUE_TEST_STALL_MS") {
        if let Ok(ms) = ms.parse::<u64>() {
            std::thread::sleep(Duration::from_millis(ms));
        }
    }
}

#[cfg(not(feature = "fault-injection"))]
fn fault_injection(_sub: &str) {}

/// The watchdog deadline, overridable only in fault-injection builds so that
/// storage tests can saturate the machine without the deadline firing.
fn watchdog_ms(default: u64) -> u64 {
    #[cfg(feature = "fault-injection")]
    if let Ok(ms) = std::env::var("HANDTRUE_TEST_WATCHDOG_MS") {
        if let Ok(ms) = ms.parse::<u64>() {
            return ms;
        }
    }
    default
}

/// Entry point for `handtrue hook <event>` and `handtrue reduce`.
pub fn run(command: &str, subcommand: Option<String>, ts_ms: i64) {
    let home = home::handtrue_home();
    if home::is_disabled(home.as_deref()) {
        return;
    }
    let sub = if command == "reduce" {
        "reduce".to_string()
    } else {
        subcommand.unwrap_or_default()
    };
    // An installation that has not run `handtrue enable` since the hooks for
    // compaction were dropped still calls them. There is nothing to do.
    if matches!(sub.as_str(), "pre-compact" | "post-compact") {
        return;
    }
    let label = if command == "reduce" {
        "reduce".to_string()
    } else {
        format!("hook {sub}")
    };
    silence_panics(home.clone(), label.clone());
    start_watchdog(
        watchdog_ms(if command == "reduce" {
            WATCHDOG_REDUCE_MS
        } else {
            WATCHDOG_SYNC_MS
        }),
        home.clone(),
        label.clone(),
    );
    let started = Instant::now();
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
        dispatch(&sub, ts_ms, home.as_deref(), &started)
    }));
    stage(STAGE_DONE);
    // A panic between arming and persisting still leaves the event spooled.
    flush_pending();
    if let Ok(Err(e)) = outcome {
        log::error(home.as_deref(), &label, None, e);
    }
    log::debug(
        home.as_deref(),
        &label,
        None,
        format!("{} us{}", started.elapsed().as_micros(), phases()),
    );
}

/// Per-phase timing for `HANDTRUE_LOG=debug`. A mark costs one `Instant::now()`
/// and is only recorded, or formatted, when debug logging is on.
struct Phases {
    cursor: Instant,
    items: Vec<(&'static str, u128)>,
}

static PHASES: Mutex<Option<Phases>> = Mutex::new(None);

/// Records the time since the previous mark. `origin` seeds the cursor for
/// the first mark of the process.
fn mark(name: &'static str, origin: &Instant) {
    if !log::debug_enabled() {
        return;
    }
    let mut guard = PHASES.lock().unwrap_or_else(|e| e.into_inner());
    let phases = guard.get_or_insert_with(|| Phases {
        cursor: *origin,
        items: Vec::new(),
    });
    let now = Instant::now();
    let delta = now.saturating_duration_since(phases.cursor);
    phases.items.push((name, delta.as_micros()));
    phases.cursor = now;
}

fn phases() -> String {
    let taken = PHASES.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(phases) = taken else {
        return String::new();
    };
    let mut out = String::new();
    for (name, us) in phases.items {
        out.push_str(&format!(" {name}={us}us"));
    }
    out
}

fn dispatch(sub: &str, ts_ms: i64, home: Option<&Path>, started: &Instant) -> Result<(), String> {
    fault_injection(sub);
    let Some(home) = home else { return Ok(()) };
    let cap = if sub == "user-prompt-submit" {
        PROMPT_MAX_STDIN
    } else {
        MAX_STDIN
    };
    let (raw, total) = read_stdin_capped(cap);
    stage(STAGE_READ);
    mark("stdin", started);
    if sub == "reduce" {
        return run_reduce(home, ts_ms, &raw, started);
    }
    if sub == "user-prompt-submit" && total > cap {
        return user_prompt_oversize(home, ts_ms, &raw, total);
    }
    let parsed = normalize::parse(&raw);
    stage(STAGE_PARSED);
    mark("parse", started);
    let malformed = parsed.is_none();
    let input = parsed.unwrap_or_default();
    let session_id = match input
        .session_id
        .clone()
        .or_else(|| normalize::salvage_session_id(&raw))
    {
        Some(s) if !s.is_empty() => s,
        // §8.2: no session id → no-op.
        _ => return Ok(()),
    };
    if home::ensure_home(home).is_err() {
        return Ok(()); // read-only home: fail open
    }
    // From here on a deadline keeps at least a record of what happened: the
    // disk may be slow from the next line on (D153).
    if let Some(ev) = early_event(sub, ts_ms, &input, &session_id) {
        arm_pending(home::spool_dir(home), &ev);
    }
    #[cfg(feature = "fault-injection")]
    if let Some(ms) = std::env::var("HANDTRUE_TEST_STALL_CONTEXT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::sleep(Duration::from_millis(ms));
    }
    let mut ctx = Ctx::new(home, sub, ts_ms, input, session_id, malformed);
    ctx.started = *started;
    stage(STAGE_CONTEXT);
    mark("context", started);
    if malformed {
        let payload = Payload::default();
        let mut ev = ctx.new_event(payload);
        ev.hook_event = he::MALFORMED.to_string();
        ctx.store(ev, Role::HookAppend);
        return Ok(());
    }
    let result = match sub {
        "session-start" => session_start(&ctx),
        "user-prompt-submit" => user_prompt_submit(&ctx),
        "pre-tool-use" => pre_tool_use(&ctx),
        "post-tool-use" => post_tool_use(&ctx, false),
        "post-tool-use-failure" => post_tool_use(&ctx, true),
        "stop" => stop(&ctx),
        "session-end" => session_end(&ctx),
        // Unknown event: record a minimal event (§18).
        _ => {
            ctx.store(ctx.new_event(Payload::default()), Role::HookAppend);
            Ok(())
        }
    };
    mark("handler", started);
    result
}

/// What can be recorded of a tool call, a prompt or a turn's end from its
/// input alone, before the workspace is resolved and any file is read: the
/// event as it will be stored, without its hashes, output or project row.
///
/// `None` when the handler may store nothing, or when losing the event is the
/// smaller harm. A `SessionStart` files its session under a workspace, and the
/// workspace here is as spelled, not as resolved; the session's next event
/// files it correctly.
fn early_event(sub: &str, ts_ms: i64, input: &HookInput<'_>, session_id: &str) -> Option<NewEvent> {
    let tool = input.tool_name.as_deref().unwrap_or("");
    let root = std::env::var("CLAUDE_PROJECT_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| input.cwd.clone())?;
    let mut payload = Payload {
        prompt_id: input.prompt_id.clone(),
        ..Default::default()
    };
    let hook_event = match sub {
        "user-prompt-submit" => {
            let p = input.prompt.as_deref().filter(|p| !p.is_empty())?;
            payload.prompt_truncated = Some(true);
            payload.prompt_facts = Some(handtrue_core::prompt::unprocessed_record(p.len()));
            he::USER_PROMPT_SUBMIT
        }
        "post-tool-use" | "post-tool-use-failure" => {
            let ti = ToolInput::parse(input.tool_input);
            payload.path = ti.target_path().map(|p| {
                let abs = match input.cwd.as_deref() {
                    Some(cwd) if !paths::is_absolute_str(p) => Path::new(cwd).join(p),
                    _ => PathBuf::from(p),
                };
                normalize::display_path(&abs.to_string_lossy(), &paths::normalize_abs(&root)).0
            });
            if tools::is_shell(tool) {
                payload.command = ti
                    .command
                    .as_deref()
                    .map(|c| normalize::redact_capped(c, limits::COMMAND));
                payload.cwd = input.cwd.clone();
            }
            if sub == "post-tool-use" {
                he::POST_TOOL_USE
            } else {
                he::POST_TOOL_USE_FAILURE
            }
        }
        "stop" => he::STOP,
        _ => return None,
    };
    Some(NewEvent {
        dedupe_key: handtrue_core::event::dedupe_key(
            hook_event,
            session_id,
            input.tool_use_id.as_deref(),
            input.prompt_id.as_deref(),
            ts_ms,
            input.agent_id.as_deref(),
        ),
        session_id: session_id.to_string(),
        project_id: handtrue_core::workspace::id(&paths::normalize_abs(&root)),
        agent_id: input.agent_id.clone(),
        hook_event: hook_event.to_string(),
        tool_name: input.tool_name.clone(),
        tool_use_id: input.tool_use_id.clone(),
        ts_ms,
        payload: payload.to_json(),
        project: None,
    })
}

struct Ctx<'a> {
    home: &'a Path,
    sub: &'a str,
    label: String,
    ts_ms: i64,
    input: HookInput<'a>,
    session_id: String,
    agent_id: Option<String>,
    root: PathBuf,
    root_str: String,
    project_id: String,
    is_git: bool,
    /// When the process started, which its deadlines count from.
    started: Instant,
}

impl<'a> Ctx<'a> {
    fn new(
        home: &'a Path,
        sub: &'a str,
        ts_ms: i64,
        input: HookInput<'a>,
        session_id: String,
        _malformed: bool,
    ) -> Ctx<'a> {
        let cwd = input.cwd.clone();
        let root = project_root(cwd.as_deref());
        let canonical = paths::canonical(&root).unwrap_or_else(|| root.clone());
        let root_str = handtrue_core::workspace::root_string(&canonical);
        let project_id = handtrue_core::workspace::id(&root_str);
        let is_git = git::git_dir(&canonical).is_some();
        Ctx {
            home,
            sub,
            label: format!("hook {sub}"),
            ts_ms,
            agent_id: input.agent_id.clone(),
            input,
            session_id,
            root: canonical,
            root_str,
            project_id,
            is_git,
            started: Instant::now(),
        }
    }

    /// Whether `feature` runs in this workspace (`crate::options`).
    fn on(&self, feature: Feature) -> bool {
        Options::load(self.home).is_some_and(|o| o.on(feature, &self.project_id))
    }

    /// The moment `ms` after the hook started.
    fn at(&self, ms: u64) -> Instant {
        #[cfg(feature = "fault-injection")]
        if std::env::var_os("HANDTRUE_TEST_WATCHDOG_MS").is_some() {
            return self.started + Duration::from_millis(watchdog_ms(ms));
        }
        self.started + Duration::from_millis(ms)
    }

    /// Folds what is recorded into the ledger's tables. Whether all of it is;
    /// an error when the ledger cannot be read.
    fn catch_up(&self, db: &mut Db, with_spool: bool) -> Result<bool, DbError> {
        let opts = ReduceOptions {
            deadline: Some(self.at(LOOK_UNTIL_MS)),
            batch: 50,
            spool_dir: with_spool.then(|| home::spool_dir(self.home)),
        };
        match reducer::reduce(&mut db.conn, &opts) {
            Ok(s) => Ok(s.caught_up),
            Err(DbError::Busy) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Adds `text` to the conversation, if nothing was written yet.
    fn add_context(&self, text: &str) -> bool {
        let json = serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": self.hook_event(),
                "additionalContext": text,
            }
        });
        emit(&json.to_string())
    }

    fn hook_event(&self) -> &'static str {
        match self.sub {
            "session-start" => he::SESSION_START,
            "user-prompt-submit" => he::USER_PROMPT_SUBMIT,
            "pre-tool-use" => he::PRE_TOOL_USE,
            "post-tool-use" => he::POST_TOOL_USE,
            "post-tool-use-failure" => he::POST_TOOL_USE_FAILURE,
            "stop" => he::STOP,
            "session-end" => he::SESSION_END,
            _ => "Unknown",
        }
    }

    fn tool_name(&self) -> &str {
        self.input.tool_name.as_deref().unwrap_or("")
    }

    /// Absolute path for a tool-supplied path (already absolute in practice).
    fn resolve(&self, p: &str) -> PathBuf {
        if paths::is_absolute_str(p) {
            PathBuf::from(p)
        } else {
            match self.input.cwd.as_deref() {
                Some(cwd) => Path::new(cwd).join(p),
                None => self.root.join(p),
            }
        }
    }

    /// The reported `cwd` resolved on disk, when it resolves to something
    /// spelled differently (`Payload::cwd_real`). One syscall, taken only for
    /// commands with a git effect.
    fn cwd_real(&self) -> Option<String> {
        let cwd = self.input.cwd.as_deref()?;
        let real = paths::canonical(Path::new(cwd))?;
        let real = paths::normalize_abs(&real.to_string_lossy());
        let spelled = paths::normalize_abs(cwd);
        (!paths::paths_equal(spelled.trim_end_matches('/'), real.trim_end_matches('/')))
            .then_some(real)
    }

    fn display_path(&self, abs: &Path) -> (String, bool) {
        normalize::display_path(&abs.to_string_lossy(), &self.root_str)
    }

    fn new_event(&self, payload: Payload) -> NewEvent {
        let hook_event = self.hook_event();
        NewEvent {
            dedupe_key: handtrue_core::event::dedupe_key(
                hook_event,
                &self.session_id,
                self.input.tool_use_id.as_deref(),
                self.input.prompt_id.as_deref(),
                self.ts_ms,
                self.agent_id.as_deref(),
            ),
            session_id: self.session_id.clone(),
            project_id: self.project_id.clone(),
            agent_id: self.agent_id.clone(),
            hook_event: hook_event.to_string(),
            tool_name: self.input.tool_name.clone(),
            tool_use_id: self.input.tool_use_id.clone(),
            ts_ms: self.ts_ms,
            payload: payload.to_json(),
            project: Some(ProjectInfo {
                project_id: self.project_id.clone(),
                root_path: self.root_str.clone(),
                is_git: self.is_git,
            }),
        }
    }

    fn spool(&self, ev: &NewEvent) {
        if let Err(e) = spool_armed(&home::spool_dir(self.home), ev) {
            log::error(
                Some(self.home),
                &self.label,
                Some(&self.session_id),
                format!("spool failed: {e}"),
            );
        }
    }

    /// Opens the database, or `None` when the caller should spool instead.
    fn open_db(&self, role: Role) -> Option<Db> {
        // An open that waits out a lock, for tests of a deadline there.
        #[cfg(feature = "fault-injection")]
        if let Some(ms) = std::env::var("HANDTRUE_TEST_STALL_OPEN_DB_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            std::thread::sleep(Duration::from_millis(ms));
        }
        let at = Instant::now();
        let opened = Db::open(&home::db_path(self.home), role);
        mark("db-open", &at);
        match opened {
            Ok(db) => {
                if let Some(rotated) = &db.rotated_corrupt {
                    log::warn(
                        Some(self.home),
                        &self.label,
                        Some(&self.session_id),
                        format!("corrupt database rotated to {}", rotated.display()),
                    );
                }
                Some(db)
            }
            Err(DbError::NewerSchema(v)) => {
                self.log_newer_schema(v);
                None
            }
            Err(e) => {
                log::debug(
                    Some(self.home),
                    &self.label,
                    Some(&self.session_id),
                    format!("db unavailable: {e}"),
                );
                None
            }
        }
    }

    /// Logs the "newer schema" no-op at most once per hour (§10.5).
    fn log_newer_schema(&self, version: i64) {
        let marker = home::logs_dir(self.home).join(".newer-schema");
        let recent = std::fs::metadata(&marker)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d < Duration::from_secs(3600));
        if recent {
            return;
        }
        let _ = home::ensure_dir(&home::logs_dir(self.home));
        let _ = std::fs::write(&marker, b"");
        log::warn(
            Some(self.home),
            &self.label,
            Some(&self.session_id),
            format!("database schema {version} is newer than this binary; hooks are no-ops until upgrade"),
        );
    }

    /// Appends via an open database, spooling on failure. Returns the event id.
    fn append_with(&self, db: &mut Db, ev: &NewEvent) -> Option<i64> {
        arm_pending(home::spool_dir(self.home), ev);
        let at = Instant::now();
        let appended = eventlog::append(&mut db.conn, ev);
        mark("db-append", &at);
        match appended {
            Ok(id) => {
                disarm_pending();
                id
            }
            Err(e) => {
                log::debug(
                    Some(self.home),
                    &self.label,
                    Some(&self.session_id),
                    format!("append failed: {e}"),
                );
                self.spool(ev);
                None
            }
        }
    }

    /// Opens, appends and returns the database for follow-up work.
    fn store(&self, ev: NewEvent, role: Role) -> Option<Db> {
        arm_pending(home::spool_dir(self.home), &ev);
        match self.open_db(role) {
            Some(mut db) => {
                self.append_with(&mut db, &ev);
                Some(db)
            }
            None => {
                self.spool(&ev);
                None
            }
        }
    }
}

/// §8.2: `CLAUDE_PROJECT_DIR`, else the first ancestor with `.git`, else cwd.
///
/// Delegates to `handtrue_core::workspace` so the hook and `handtrue pickup` cannot
/// drift apart about which project this is — see that module for why the
/// consequence of drift would be silent.
fn project_root(cwd: Option<&str>) -> PathBuf {
    handtrue_core::workspace::root(cwd)
}

/// Hashes the files edited in this session's current epoch (§8.3), including
/// edits that the reducer has not processed yet.
fn hash_session_files(
    conn: &rusqlite::Connection,
    session_id: &str,
    root: &Path,
) -> Vec<FileObservation> {
    hash_session_files_until(conn, session_id, root, None)
}

/// [`hash_session_files`], stopping at `deadline`: the files not reached are
/// not observed, and absent from the result rather than guessed at.
fn hash_session_files_until(
    conn: &rusqlite::Connection,
    session_id: &str,
    root: &Path,
    deadline: Option<Instant>,
) -> Vec<FileObservation> {
    let Ok(paths_) = handtrue_core::reducer::scan_paths(conn, session_id, GIT_HASH_MAX_FILES)
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(paths_.len());
    for path in paths_ {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            break;
        }
        let (hash, size) = hash::hash_file(&paths::resolve(&path, root));
        out.push(FileObservation { path, hash, size });
    }
    out
}

fn session_start(ctx: &Ctx<'_>) -> Result<(), String> {
    let source = ctx.input.source.clone().unwrap_or_default();
    let payload = Payload {
        source: Some(source.clone()),
        model: ctx.input.model.clone(),
        transcript_path: ctx.input.transcript_path.clone(),
        ..Default::default()
    };
    let ev = ctx.new_event(payload);
    ctx.store(ev, Role::HookAppend);
    if matches!(source.as_str(), "startup" | "clear") && ctx.on(Feature::PlanSuggestion) {
        ctx.add_context(PLAN_SUGGESTION);
    }
    Ok(())
}

/// What an agent is asked at the start of a session: an open list is what the
/// next session gets under "Open" (DECISIONS D157). Never asked twice, and
/// nothing waits for it.
const PLAN_SUGGESTION: &str =
    "From HandTrue, which keeps a local record of this work so that a later \
session can continue it: for work that takes several steps, write a short task list with your task \
tool before the first edit, and mark items as they are finished. Without such a tool, say in the \
last message of a turn what comes next. Skip it for small fixes and for questions. No need to \
mention this.";

/// A typed `/pickup`: adds the handoff, or the list to choose from, to the
/// message. Without it -- no time, no database -- the skill has the agent run
/// `handtrue pickup` instead.
fn pick_up(ctx: &Ctx<'_>, db: &mut Db, arg: &str) {
    // A damaged database has nothing to say about earlier work; `handtrue
    // pickup`, which the skill runs then, replaces it and says so.
    match ctx.catch_up(db, true) {
        Err(_) => return,
        Ok(false) if Instant::now() >= ctx.at(LOOK_UNTIL_MS) => return,
        Ok(_) => {}
    }
    let request = pickup::Request {
        project_id: &ctx.project_id,
        current: Some(&ctx.session_id),
        arg,
        now_ms: ctx.ts_ms,
        deadline: Some(ctx.at(LOOK_UNTIL_MS)),
    };
    let answer = match pickup::answer(&db.conn, &request) {
        Ok(a) => a,
        Err(e) => {
            log::debug(
                Some(ctx.home),
                &ctx.label,
                Some(&ctx.session_id),
                format!("pickup: {e}"),
            );
            return;
        }
    };
    let source = match &answer {
        pickup::Answer::Handoff { session_id, .. } => Some(session_id.clone()),
        _ => None,
    };
    let bin = home::State::load(ctx.home)
        .bin_path
        .unwrap_or_else(|| "handtrue".to_string());
    let delivered = ctx.add_context(&pickup::for_agent(answer, &bin, ctx.ts_ms));
    if let Some(source) = source.filter(|_| delivered) {
        let ev = pickup::event(&ctx.session_id, &ctx.project_id, &source, ctx.ts_ms);
        ctx.append_with(db, &ev);
    }
}

fn user_prompt_submit(ctx: &Ctx<'_>) -> Result<(), String> {
    // Split, redact, extract, then bound: a cut or a redaction applied to the
    // whole prompt can remove an injected block's closing tag and turn the
    // block into the user's words, and state extracted from a cut copy loses
    // everything past the cut (`handtrue_core::prompt::for_storage`). The facts
    // read from the whole prompt are stored beside the bounded text.
    //
    // Processing is bounded (`prompt::SCAN_LIMIT`, `prompt::MAX_EDGE_BLOCKS`)
    // and measured well inside the watchdog, but the watchdog, not the
    // measurement, is the guarantee: until the real event is armed, an event
    // that records only that a prompt of this size arrived is. A deadline that
    // fires mid-processing then spools that record instead of nothing.
    if let Some(p) = ctx.input.prompt.as_deref().filter(|p| !p.is_empty()) {
        let placeholder = Payload {
            prompt_truncated: Some(true),
            prompt_facts: Some(handtrue_core::prompt::unprocessed_record(p.len())),
            prompt_id: ctx.input.prompt_id.clone(),
            ..Default::default()
        };
        arm_pending(home::spool_dir(ctx.home), &ctx.new_event(placeholder));
    }
    // Before the prompt is recorded: one that is held never reached the model,
    // and the user sends it again (D161).
    if let Some(prompt) = ctx
        .input
        .prompt
        .as_deref()
        .filter(|_| ctx.agent_id.is_none())
    {
        if ctx.on(Feature::HeldMessage) {
            let transcript = ctx.input.transcript_path.as_deref();
            let text = held::hold(ctx.home, &ctx.session_id, transcript, prompt, ctx.ts_ms);
            let json = |t| serde_json::json!({ "decision": "block", "reason": t }).to_string();
            if text.is_some_and(|t| emit(&json(t))) {
                disarm_pending();
                return Ok(());
            }
        }
    }
    // A deadline that fires while the prompt is being processed, on demand.
    #[cfg(feature = "fault-injection")]
    if let Some(ms) = std::env::var("HANDTRUE_TEST_STALL_PROMPT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::sleep(Duration::from_millis(ms));
    }
    let stored = ctx
        .input
        .prompt
        .as_deref()
        .map(|p| handtrue_core::prompt::for_storage(p, limits::PROMPT));
    // `Stored::omitted` lists at most `prompt::OMITTED_LISTED` blocks; the
    // facts count them all, so a prompt of thousands of tiny blocks cannot
    // turn the record of what was left out into the bulk of the payload.
    let omitted = stored.as_ref().map(|s| {
        s.omitted
            .iter()
            .map(|(tag, bytes)| handtrue_core::event::OmittedBlock {
                tag: tag.clone(),
                bytes: *bytes as u64,
            })
            .collect::<Vec<_>>()
    });
    let payload = Payload {
        prompt_truncated: stored
            .as_ref()
            .and_then(|s| s.authored_truncated.then_some(true)),
        prompt_facts: stored.as_ref().map(handtrue_core::prompt::facts_record),
        prompt: stored.map(|s| s.text),
        prompt_omitted: omitted.filter(|o| !o.is_empty()),
        prompt_id: ctx.input.prompt_id.clone(),
        ..Default::default()
    };
    let ev = ctx.new_event(payload);
    let Some(mut db) = ctx.store(ev, Role::HookDelivery) else {
        return Ok(());
    };
    if let Some(arg) = ctx.input.prompt.as_deref().and_then(pickup::typed) {
        pick_up(ctx, &mut db, &arg);
    }
    Ok(())
}

/// A `UserPromptSubmit` whose input exceeds [`PROMPT_MAX_STDIN`]: recorded
/// without parsing, as a prompt of `total` bytes that was not processed.
///
/// Nothing of the prompt is stored -- none of it has been redacted or
/// classified -- and nothing is delivered. What the event keeps is that a
/// prompt arrived, how large it was, and whose session and workspace it
/// belongs to, read from the raw input (`normalize::salvage_json_string`).
/// Without a session id there is nothing to attach it to, as for any hook.
fn user_prompt_oversize(home: &Path, ts_ms: i64, raw: &[u8], total: usize) -> Result<(), String> {
    let Some(session_id) = normalize::salvage_session_id(raw).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if home::ensure_home(home).is_err() {
        return Ok(());
    }
    let input = HookInput {
        cwd: normalize::salvage_json_string(raw, "cwd"),
        prompt_id: normalize::salvage_json_string(raw, "prompt_id"),
        agent_id: normalize::salvage_json_string(raw, "agent_id"),
        ..Default::default()
    };
    let ctx = Ctx::new(home, "user-prompt-submit", ts_ms, input, session_id, false);
    let payload = Payload {
        prompt_truncated: Some(true),
        prompt_facts: Some(handtrue_core::prompt::unprocessed_record(total)),
        prompt_id: ctx.input.prompt_id.clone(),
        ..Default::default()
    };
    ctx.store(ctx.new_event(payload), Role::HookAppend);
    Ok(())
}

/// A commit message kept in a file, up to a size no message reaches.
fn message_file(ctx: &Ctx<'_>, path: &str) -> Option<String> {
    let path = ctx.resolve(path);
    // Asked before it is opened: opening a named pipe waits for its writer.
    if !path.is_file() {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(256 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// After a commit: asks the agent to amend a commit it just made that names
/// an AI as co-author, when it is not pushed. The line can come from where no
/// command shows it, a commit template or a script (DECISIONS D160). HandTrue
/// changes no commit itself.
fn ask_to_amend(ctx: &Ctx<'_>, command: &str) {
    // An amend that kept the line is not asked about again: something in the
    // repository puts it there, and asking would go on for ever.
    if emitted() || command.contains("--amend") || !ctx.on(Feature::CoAuthor) {
        return;
    }
    let left = ctx
        .at(LOOK_UNTIL_MS + 40)
        .saturating_duration_since(Instant::now());
    if left < Duration::from_millis(20) || settings::attribution_wanted(&ctx.root) {
        return;
    }
    let dir = ctx
        .input
        .cwd
        .as_deref()
        .map_or(ctx.root.clone(), PathBuf::from);
    // Commit times have whole seconds. Without a duration the command may
    // have run for as long as a tool call may.
    let began = ctx.ts_ms - ctx.input.duration_ms.unwrap_or(10 * 60 * 1000) - 1_000;
    let wait = if cfg!(feature = "fault-injection") {
        left
    } else {
        left.min(Duration::from_millis(GIT_LOG_MS))
    };
    let named: Vec<(gitcmd::Commit, String)> = gitcmd::unpushed(&dir, wait)
        .into_iter()
        .filter(|c| c.ts_ms >= began)
        .filter_map(|c| coauthor::attribution(&c.message).map(|line| (c, line)))
        .collect();
    let Some((head, line)) = named.iter().find(|(c, _)| c.is_head) else {
        return;
    };
    ctx.add_context(&format!(
        "HandTrue: commit {} carries an AI attribution line (`{line}`), and the user has chosen not to \
         have those. It is not pushed. Amend it now: `git commit --amend` with the same message \
         without that line. Keep human co-authors, the content and everything else as it is.",
        text::prefix_bytes(&head.sha, 8)
    ));
}

/// What a git command does, before any file is looked at: this much is in the
/// event from the start, so a deadline costs only the hashes. The text is a
/// piece of the command line, which can hold a credential (`git -c
/// http.extraHeader=…`), and is redacted like it.
fn git_observation(effects: &shell::GitEffects) -> GitObservation {
    GitObservation {
        restore: effects
            .restore
            .as_deref()
            .map(|r| normalize::redact_capped(r, limits::COMMAND)),
        commit: effects.commit,
        files: Vec::new(),
    }
}

fn pre_tool_use(ctx: &Ctx<'_>) -> Result<(), String> {
    let tool = ctx.tool_name().to_string();
    let ti = ToolInput::parse(ctx.input.tool_input);
    if tools::is_edit(&tool) {
        let Some(target) = ti.target_path() else {
            return Ok(());
        };
        let abs = ctx.resolve(target);
        let (hash, size) = hash::hash_file(&abs);
        let (path, _sensitive) = ctx.display_path(&abs);
        let payload = Payload {
            path: Some(path),
            pre_hash: Some(hash),
            size: Some(size),
            ..Default::default()
        };
        ctx.store(ctx.new_event(payload), Role::HookAppend);
        return Ok(());
    }
    if !tools::is_shell(&tool) {
        return Ok(());
    }
    let Some(command) = ti.command.as_deref() else {
        return Ok(());
    };
    let dialect = shell::Dialect::for_tool(&tool);
    if let Some(line) = coauthor::in_command(command, dialect, &|p| message_file(ctx, p)) {
        // The option is read only now: nearly every command has no such line.
        if ctx.on(Feature::CoAuthor) && !settings::attribution_wanted(&ctx.root) {
            let json = serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": he::PRE_TOOL_USE,
                    "permissionDecision": "deny",
                    "permissionDecisionReason": format!(
                        "HandTrue: this puts an AI attribution line into the commit or pull request \
                         (`{line}`), and the user has chosen not to have those. Run it again \
                         without that line; keep any human co-authors and everything else as it \
                         is. If this repository requires the line, the user can run `handtrue set \
                         coauthor off --here`."
                    ),
                }
            });
            // The command does not run, so there is nothing to observe.
            if emit(&json.to_string()) {
                return Ok(());
            }
        }
    }
    let effects = shell::git_effects_in(command, dialect, &|p| ctx.resolve(p).is_file());
    if !effects.any() {
        // Not a restore-family or commit command: nothing to observe.
        return Ok(());
    }
    let mut payload = Payload {
        command: Some(normalize::redact_capped(command, limits::COMMAND)),
        cwd: ctx.input.cwd.clone(),
        cwd_real: ctx.cwd_real(),
        git: Some(git_observation(&effects)),
        ..Default::default()
    };
    // Armed without its file hashes, which need the database: a deadline
    // while it opens still keeps the command (D145).
    arm_pending(home::spool_dir(ctx.home), &ctx.new_event(payload.clone()));
    match ctx.open_db(Role::HookAppend) {
        Some(mut db) => {
            if let Some(git) = payload.git.as_mut() {
                git.files = hash_session_files(&db.conn, &ctx.session_id, &ctx.root);
            }
            normalize::enforce_budget(&mut payload, limits::PAYLOAD);
            let ev = ctx.new_event(payload);
            ctx.append_with(&mut db, &ev);
        }
        None => ctx.spool(&ctx.new_event(payload)),
    }
    Ok(())
}

fn post_tool_use(ctx: &Ctx<'_>, failure: bool) -> Result<(), String> {
    let tool = ctx.tool_name().to_string();
    let ti = ToolInput::parse(ctx.input.tool_input);
    let response = ctx.input.tool_response.or(ctx.input.tool_output);
    let mut payload = Payload::default();
    if failure {
        payload.tool_name = Some(tool.clone());
        payload.error = ctx
            .input
            .error_text()
            .map(|e| normalize::redact_capped(e, limits::ERROR));
        payload.error_type = ctx.input.error_type.clone();
        payload.is_interrupt = ctx.input.is_interrupt;
    }
    if tools::is_edit(&tool) {
        if let Some(target) = ti.target_path() {
            let abs = ctx.resolve(target);
            let (path, sensitive) = ctx.display_path(&abs);
            payload.path = Some(path);
            if !failure {
                let (hash, size) = hash::hash_file(&abs);
                payload.post_hash = Some(hash);
                payload.size = Some(size);
                let fr = FileResponse::parse(response);
                if let Some(original) = fr.original_file.as_deref() {
                    payload.original_hash = Some(hash::content_hash(original.as_bytes()));
                }
                let (added, removed) = ti.line_counts(&tool);
                payload.lines_added = added;
                payload.lines_removed = removed;
                if !sensitive {
                    payload.excerpt = ti.excerpt(&tool).map(|e| normalize::redact_capped(&e, 512));
                }
            }
        }
    } else if tool == "Read" {
        if let Some(target) = ti.target_path() {
            let abs = ctx.resolve(target);
            payload.path = Some(ctx.display_path(&abs).0);
            payload.offset = ti.offset;
            payload.limit = ti.limit;
        }
    } else if tool == "Grep" || tool == "Glob" {
        // Redacted whole, then cut: cut first, a token straddling the cap
        // matched no detector and the part of it that fit was stored (D139).
        payload.pattern = ti.pattern.as_deref().map(|p| {
            let redacted = handtrue_core::redact::redact(p);
            text::prefix_bytes(
                &text::truncate_chars(&redacted, limits::PATTERN_CHARS),
                1024,
            )
            .to_string()
        });
        payload.path = ti
            .path
            .as_deref()
            .or(ti.file_path.as_deref())
            .map(|p| normalize::redact_capped(p, limits::COMMAND));
    } else if tools::is_shell(&tool) {
        let command = ti.command.clone().unwrap_or_default();
        let dialect = shell::Dialect::for_tool(&tool);
        payload.command = Some(normalize::redact_capped(&command, limits::COMMAND));
        payload.cwd = ctx.input.cwd.clone();
        if !failure {
            let sr = ShellResponse::parse(response);
            payload.exit_code = sr.exit_code;
            payload.interrupted = sr.interrupted;
            payload.background = sr.background_task_id.map(|_| true);
            payload.stdout_tail = sr
                .stdout
                .as_deref()
                .map(|s| normalize::redact_tail(s, limits::OUTPUT_TAIL));
            payload.stderr_tail = sr
                .stderr
                .as_deref()
                .map(|s| normalize::redact_tail(s, limits::OUTPUT_TAIL));
        }
        if normalize::shows_sensitive_file(&command, dialect) {
            payload.stdout_tail = None;
            payload.stderr_tail = None;
            payload.error = payload.error.as_deref().map(normalize::status_line);
        }
        // Observed for failed calls as well: `git restore x && pytest` fails
        // as a whole whenever the suite still fails, and that is the usual
        // shape of discarding an attempt. The file hashes below are taken
        // after the call returned either way (D57).
        let effects = shell::git_effects_in(&command, dialect, &|p| ctx.resolve(p).is_file());
        if effects.any() {
            payload.git = Some(git_observation(&effects));
            payload.cwd_real = ctx.cwd_real();
        }
    } else if tools::is_todo(&tool) && !failure {
        let json = |raw: Option<&serde_json::value::RawValue>| {
            raw.and_then(|r| serde_json::from_str(r.get()).ok())
                .unwrap_or(serde_json::Value::Null)
        };
        payload.todo = todo::read(&tool, &json(ctx.input.tool_input), &json(response));
    }
    let committed = payload.git.as_ref().is_some_and(|g| g.commit);
    normalize::enforce_budget(&mut payload, limits::PAYLOAD);
    if tools::is_shell(&tool) {
        // Which workspace files a test, build or lint run's output names is a
        // fact about the disk when the command returned, so it is checked
        // now, on the output as stored, and carried in the event. The reducer
        // runs later -- after files were created, deleted or moved -- and
        // reads only this record.
        record_mentions(ctx, &mut payload, failure);
    }
    let role = if failure {
        Role::HookAppend
    } else {
        Role::HookDelivery
    };
    // Armed before the open, which can wait out a lock (D145); a git
    // command's file hashes, which need the database, are added after.
    arm_pending(home::spool_dir(ctx.home), &ctx.new_event(payload.clone()));
    let Some(mut db) = ctx.open_db(role) else {
        ctx.spool(&ctx.new_event(payload));
        return Ok(());
    };
    if let Some(git) = payload.git.as_mut() {
        git.files = hash_session_files(&db.conn, &ctx.session_id, &ctx.root);
        normalize::enforce_budget(&mut payload, limits::PAYLOAD);
    }
    let ev = ctx.new_event(payload);
    ctx.append_with(&mut db, &ev);
    if committed {
        ask_to_amend(ctx, ti.command.as_deref().unwrap_or(""));
    }
    Ok(())
}

/// `Payload::mentioned` for a shell event whose command is a test, build or
/// lint run (the only runs whose failures pin files). Left `None` otherwise,
/// which the reducer reads as "no check was made".
fn record_mentions(ctx: &Ctx<'_>, payload: &mut Payload, failure: bool) {
    let Some(command) = payload.command.as_deref() else {
        return;
    };
    let kind = handtrue_core::commands::classify(command).kind;
    if !matches!(
        kind,
        handtrue_core::model::CommandKind::Test
            | handtrue_core::model::CommandKind::Build
            | handtrue_core::model::CommandKind::Lint
    ) {
        return;
    }
    let (_, output) = handtrue_core::commands::stored_output(payload, failure);
    let cwd = ctx.input.cwd.as_deref().map(Path::new);
    payload.mentioned = Some(handtrue_core::commands::mentioned_files(
        &output, cwd, &ctx.root,
    ));
}

/// Time the Stop hook spends hashing files for its turn-end scan.
const STOP_SCAN_BUDGET_MS: u64 = 80;

fn stop(ctx: &Ctx<'_>) -> Result<(), String> {
    let mut payload = Payload {
        stop_hook_active: ctx.input.stop_hook_active,
        agent_message: ctx
            .input
            .last_assistant_message
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .map(normalize::message_ends),
        ..Default::default()
    };
    // The turn-end scan is taken here, when the turn ends, and carried in the
    // event. The reducer used to hash the disk whenever it ran -- possibly
    // long after, and after the files had changed again -- and file what it
    // found under this event's time, so present content posed as the state
    // the turn ended in. Without a database there is no list of files to
    // scan, and the event says no observation was made (`turn_scan: None`).
    // Until the scan is done -- from before the database is opened (D145) --
    // a deadline spools the event without one.
    arm_pending(home::spool_dir(ctx.home), &ctx.new_event(payload.clone()));
    let Some(mut db) = ctx.open_db(Role::HookAppend) else {
        ctx.spool(&ctx.new_event(payload));
        return Ok(());
    };
    let deadline = Instant::now() + Duration::from_millis(STOP_SCAN_BUDGET_MS);
    payload.turn_scan = Some(hash_session_files_until(
        &db.conn,
        &ctx.session_id,
        &ctx.root,
        Some(deadline),
    ));
    ctx.append_with(&mut db, &ctx.new_event(payload));
    if ctx.agent_id.is_none() {
        turn_ended(ctx, &mut db);
    }
    Ok(())
}

/// The evidence line and the state file, once the turn is recorded. Whatever
/// cannot be known in time is left unsaid; the turn is over either way.
fn turn_ended(ctx: &Ctx<'_>, db: &mut Db) {
    let line_on = ctx.on(Feature::EvidenceLine);
    let file_on = ctx.is_git && ctx.on(Feature::StateFile);
    if !(line_on || file_on) || !ctx.catch_up(db, false).unwrap_or(false) {
        return;
    }
    let done = (|| -> rusqlite::Result<()> {
        let conn = &db.conn;
        let sid = ctx.session_id.as_str();
        let since = handoff::since_ms(conn, sid)?;
        let until = Some(ctx.at(LOOK_UNTIL_MS));
        let seen = changes::look(conn, &ctx.project_id, &ctx.root, since, until)?;
        let tz = time::local_offset_secs(ctx.ts_ms);
        if line_on {
            if let Some(line) = evidence::turn_line(conn, sid, &ctx.root, &seen, ctx.ts_ms, tz)? {
                emit(&serde_json::json!({ "systemMessage": line }).to_string());
            }
        }
        if file_on && Instant::now() < ctx.at(STATE_FILE_UNTIL_MS) {
            write_state_file(ctx, conn, &seen, tz)?;
        }
        Ok(())
    })();
    if let Err(e) = done {
        log::debug(
            Some(ctx.home),
            &ctx.label,
            Some(&ctx.session_id),
            format!("turn summary: {e}"),
        );
    }
}

fn write_state_file(
    ctx: &Ctx<'_>,
    conn: &rusqlite::Connection,
    seen: &changes::Changes,
    tz: i32,
) -> rusqlite::Result<()> {
    let Some(h) = handoff::load_seen(conn, &ctx.session_id, ctx.ts_ms, tz, seen)? else {
        return Ok(());
    };
    // A session that only read or talked has no state to keep, and must not
    // replace that of the one that worked.
    if !h.worked {
        return Ok(());
    }
    if let Err(e) = statefile::write(ctx.home, &ctx.root, &ctx.project_id, &h.for_state_file()) {
        log::debug(
            Some(ctx.home),
            &ctx.label,
            Some(&ctx.session_id),
            format!("state file: {e}"),
        );
    }
    Ok(())
}

fn session_end(ctx: &Ctx<'_>) -> Result<(), String> {
    let reason = ctx.input.reason.clone().unwrap_or_default();
    let payload = Payload {
        reason: Some(reason),
        ..Default::default()
    };
    ctx.store(ctx.new_event(payload), Role::HookAppend);
    Ok(())
}

/// The asynchronous reduction, and after it what the disk shows: what changed
/// files hold, and the state file. An agent killed in the middle of a turn
/// never reaches the Stop hook.
fn run_reduce(home: &Path, ts_ms: i64, raw: &[u8], started: &Instant) -> Result<(), String> {
    if home::ensure_home(home).is_err() {
        return Ok(());
    }
    let Ok(mut db) = Db::open(&home::db_path(home), Role::Reduce) else {
        return Ok(());
    };
    let opts = ReduceOptions {
        deadline: Some(Instant::now() + Duration::from_millis(REDUCE_DEADLINE_MS)),
        batch: reducer::BATCH,
        spool_dir: Some(home::spool_dir(home)),
    };
    let mut reduced = reducer::reduce(&mut db.conn, &opts);
    if matches!(&reduced, Err(DbError::Sqlite(e)) if is_corrupt(e)) {
        drop(db);
        let path = home::db_path(home);
        let moved = Db::replace_damaged(
            &path,
            Role::Reduce,
            |db| matches!(reducer::reduce(&mut db.conn, &opts), Err(DbError::Sqlite(e)) if is_corrupt(&e)),
        );
        match moved {
            Ok(Some(to)) => log::warn(
                Some(home),
                "reduce",
                None,
                format!("damaged database moved to {}", to.display()),
            ),
            Ok(None) => {}
            Err(DbError::Busy) => return Ok(()), // in use: next time
            Err(e) => return Err(format!("damaged database not replaced: {e}")),
        }
        let Ok(again) = Db::open(&path, Role::Reduce) else {
            return Ok(());
        };
        db = again;
        reduced = reducer::reduce(&mut db.conn, &opts);
    }
    match reduced {
        Ok(stats) => {
            log::debug(
                Some(home),
                "reduce",
                None,
                format!(
                    "processed {} spool {}",
                    stats.processed, stats.spool_ingested
                ),
            );
            let input = normalize::parse(raw).unwrap_or_default();
            let session_id = input.session_id.clone().filter(|s| !s.is_empty());
            if let (Some(session_id), true) = (session_id, stats.caught_up) {
                let mut ctx = Ctx::new(home, "reduce", ts_ms, input, session_id, false);
                ctx.started = *started;
                let file_on = ctx.is_git && ctx.on(Feature::StateFile);
                let looked = handoff::since_ms(&db.conn, &ctx.session_id).and_then(|since| {
                    let until = Some(ctx.at(REDUCE_DEADLINE_MS));
                    let all = changes::all(&ctx.root, until);
                    let hashing = Some(ctx.at(REMEMBER_UNTIL_MS));
                    changes::remember(&db.conn, &ctx.project_id, &ctx.root, &all, hashing)?;
                    if file_on {
                        let mut seen = all.later_than(since);
                        seen.add_gone(&db.conn, &ctx.project_id, &ctx.root, until)?;
                        write_state_file(&ctx, &db.conn, &seen, time::local_offset_secs(ts_ms))?;
                    }
                    Ok(())
                });
                if let Err(e) = looked {
                    log::debug(Some(home), "reduce", None, format!("after reducing: {e}"));
                }
            }
            Ok(())
        }
        Err(DbError::Busy) => Ok(()),
        Err(e) => Err(format!("reduce failed: {e}")),
    }
}
