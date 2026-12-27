//! User-facing commands (§7). The hook path never reaches this module.

use crate::compat::{self, Features};
use crate::home::{self, State};
use crate::options::{Feature, Options};
use crate::pickup::{self, Answer};
use crate::settings;
use crate::setup;
use clap::{Parser, Subcommand};
use handtrue_core::db::{is_corrupt, Db, DbError, Role};
use handtrue_core::reducer;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

// ------------------------------------------------------------ stdout

/// Stdout has gone away: the reader closed it (`handtrue doctor | head -1`), or
/// a write failed. Nothing more is written to it.
static STDOUT_CLOSED: AtomicBool = AtomicBool::new(false);

/// A write to stdout failed for a reason other than its reader leaving.
static STDOUT_FAILED: AtomicBool = AtomicBool::new(false);

/// Every line this module prints goes through here, by way of the `println!`
/// and `print!` below, which shadow std's in this module.
///
/// std's `println!` panics when the write fails -- `failed printing to
/// stdout`, on stderr, exit 101 -- and a closed pipe makes it fail on every
/// platform, because Rust ignores SIGPIPE. A reader that stops reading is
/// the end of the output, not an error. Any other failure (a full disk under
/// a redirect) is reported once the command is done, and makes it fail.
fn emit(args: std::fmt::Arguments<'_>) {
    if STDOUT_CLOSED.load(Ordering::Relaxed) {
        return;
    }
    let mut out = std::io::stdout().lock();
    if let Err(e) = out.write_fmt(args).and_then(|()| out.flush()) {
        STDOUT_CLOSED.store(true, Ordering::Relaxed);
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            STDOUT_FAILED.store(true, Ordering::Relaxed);
        }
    }
}

macro_rules! println {
    () => {
        emit(format_args!("\n"))
    };
    ($($arg:tt)*) => {
        emit(format_args!("{}\n", format_args!($($arg)*)))
    };
}

macro_rules! print {
    ($($arg:tt)*) => {
        emit(format_args!($($arg)*))
    };
}

/// A `--json` document: pretty-printed, and ASCII only -- every other
/// character is written as a `\u` escape. The values are the same; what
/// changes is that no shell can misread them. PowerShell decodes a program's
/// output with the console code page (437 on a default US install), so a
/// workspace root `proj é 日本` reached `ConvertFrom-Json` as other text
/// (reproduced under PowerShell 7.6 and 5.1).
fn json_text<T: serde::Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    let mut out = Vec::new();
    let formatter = AsciiPretty(serde_json::ser::PrettyFormatter::new());
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut out, formatter,
    ))?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// [`serde_json::ser::PrettyFormatter`] with non-ASCII string content
/// escaped.
struct AsciiPretty<'a>(serde_json::ser::PrettyFormatter<'a>);

impl serde_json::ser::Formatter for AsciiPretty<'_> {
    fn write_string_fragment<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        fragment: &str,
    ) -> std::io::Result<()> {
        let mut rest = fragment;
        while let Some(at) = rest.find(|c: char| !c.is_ascii()) {
            w.write_all(&rest.as_bytes()[..at])?;
            let c = rest[at..].chars().next().unwrap_or_default();
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(w, "\\u{unit:04x}")?;
            }
            rest = &rest[at + c.len_utf8()..];
        }
        w.write_all(rest.as_bytes())
    }

    fn begin_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_array(w)
    }

    fn end_array<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array(w)
    }

    fn begin_array_value<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        self.0.begin_array_value(w, first)
    }

    fn end_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_array_value(w)
    }

    fn begin_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object(w)
    }

    fn end_object<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object(w)
    }

    fn begin_object_key<W: ?Sized + std::io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        self.0.begin_object_key(w, first)
    }

    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.begin_object_value(w)
    }

    fn end_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
        self.0.end_object_value(w)
    }
}

/// A failure that ends the command, exit 1. The human line goes to stdout
/// (`docs/CLI.md`); with `--json` the document stdout carries is
/// `{"error": "<message>"}`, so a JSON reader never gets a line of prose.
fn fail(json: bool, message: impl std::fmt::Display) -> i32 {
    if json {
        let value = serde_json::json!({ "error": message.to_string() });
        println!("{}", json_text(&value).unwrap_or_default());
    } else {
        println!("{} {message}", fail_mark());
    }
    1
}

/// A warning that does not stop the command. With `--json` it goes to
/// stderr: stdout is the document, and a line ahead of it makes it unreadable.
fn remark(json: bool, message: impl std::fmt::Display) {
    if json {
        let _ = writeln!(std::io::stderr(), "{} {message}", warn_mark());
    } else {
        println!("{} {message}", warn_mark());
    }
}

pub const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("HANDTRUE_GIT_SHA"),
    ", ",
    env!("HANDTRUE_TARGET"),
    ")"
);

#[derive(Parser)]
#[command(
    name = "handtrue",
    version = VERSION,
    about = "Move your work to a fresh Claude Code session, with evidence of what was done, what was checked and what is still open.",
    max_term_width = 100
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show everything HandTrue would change, ask once, and set it up.
    ///
    /// This is what `npx handtrue` runs. `handtrue disable` takes it all out again.
    Setup {
        /// Do not ask.
        #[arg(long)]
        yes: bool,
    },
    /// Continue earlier work: print what a session of this project left.
    ///
    /// In Claude Code, type `/pickup`. Without an argument this lists the
    /// recent work when there is more than one session, and prints the handoff
    /// when there is one.
    Pickup {
        /// A number from the list, a session id, or the start of one.
        which: Vec<String>,
        /// Only list the sessions.
        #[arg(long)]
        list: bool,
        #[arg(long)]
        json: bool,
    },
    /// Turn one part of HandTrue on or off; without arguments, list them.
    Set {
        /// coauthor, evidence-line, held-message, state-file or
        /// plan-suggestion.
        feature: Option<String>,
        /// on or off.
        value: Option<String>,
        /// Only in the current project.
        #[arg(long)]
        here: bool,
    },
    /// Set HandTrue up without asking: hooks, skill and defaults.
    Enable {
        /// Print the change as a diff without writing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove everything HandTrue added, and restore your settings.
    Disable {
        /// Also delete ~/.handtrue (backups are kept).
        #[arg(long)]
        purge: bool,
        /// Skip the confirmation prompt for --purge.
        #[arg(long)]
        yes: bool,
        /// Print the change as a diff without writing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show whether HandTrue is enabled and what it is tracking.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Diagnose the installation.
    Doctor {
        #[arg(long)]
        json: bool,
    },
}

// ------------------------------------------------------------------- output

fn color_enabled() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn paint(text: &str, code: &str) -> String {
    if color_enabled() {
        format!("\u{1b}[{code}m{text}\u{1b}[0m")
    } else {
        text.to_string()
    }
}

fn ok_mark() -> String {
    paint("\u{2713}", "32")
}
fn warn_mark() -> String {
    paint("!", "33")
}
fn fail_mark() -> String {
    paint("\u{2717}", "31")
}

enum Check {
    Ok(String),
    Warn(String),
    Fail(String),
}

impl Check {
    fn print(&self) {
        match self {
            Check::Ok(m) => println!("{} {m}", ok_mark()),
            Check::Warn(m) => println!("{} {m}", warn_mark()),
            Check::Fail(m) => println!("{} {m}", fail_mark()),
        }
    }

    fn level(&self) -> &'static str {
        match self {
            Check::Ok(_) => "ok",
            Check::Warn(_) => "warn",
            Check::Fail(_) => "fail",
        }
    }

    fn message(&self) -> &str {
        match self {
            Check::Ok(m) | Check::Warn(m) | Check::Fail(m) => m,
        }
    }
}

// ------------------------------------------------------------- binary path

/// Stable path to register in settings (§5.3): prefer a PATH entry that
/// resolves to this executable without following symlinks, when the canonical
/// path lives inside a versioned package-manager directory.
pub fn stable_bin_path() -> String {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("handtrue"));
    let canonical = handtrue_core::paths::canonical(&exe).unwrap_or_else(|| exe.clone());
    let canonical_str = canonical.to_string_lossy().replace('\\', "/");
    let versioned = [
        "/cellar/",
        "/nix/store/",
        "/registry/src/",
        "/.cargo/registry/",
        "/versions/",
        "/pkgs/",
    ]
    .iter()
    .any(|marker| canonical_str.to_lowercase().contains(marker));
    if versioned {
        if let Some(path_entry) = path_entry_resolving_to(&canonical) {
            return path_entry.to_string_lossy().into_owned();
        }
    }
    canonical.to_string_lossy().into_owned()
}

fn path_entry_resolving_to(canonical: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "handtrue.exe"
    } else {
        "handtrue"
    };
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(name);
        if !candidate.exists() {
            continue;
        }
        if handtrue_core::paths::canonical(&candidate).as_deref() == Some(canonical) {
            return Some(candidate);
        }
    }
    None
}

// ---------------------------------------------------------------- commands

pub fn run() -> i32 {
    let code = dispatch(Cli::parse().command);
    if STDOUT_FAILED.load(Ordering::Relaxed) {
        let _ = writeln!(
            std::io::stderr(),
            "handtrue: could not write the output to stdout"
        );
        return code.max(1);
    }
    code
}

fn dispatch(command: Command) -> i32 {
    match command {
        Command::Setup { yes } => cmd_setup(yes),
        Command::Pickup { which, list, json } => cmd_pickup(&which.join(" "), list, json),
        Command::Set {
            feature,
            value,
            here,
        } => cmd_set(feature.as_deref(), value.as_deref(), here),
        Command::Enable { dry_run } => cmd_enable(dry_run),
        Command::Disable {
            purge,
            yes,
            dry_run,
        } => cmd_disable(purge, yes, dry_run),
        Command::Status { json } => cmd_status(json),
        Command::Doctor { json } => cmd_doctor(json),
    }
}

fn require_home(json: bool) -> Option<PathBuf> {
    match home::handtrue_home() {
        Some(h) => Some(h),
        None => {
            fail(
                json,
                "Could not determine your home directory. Set HANDTRUE_HOME and retry.",
            );
            None
        }
    }
}

/// `pickup` without a database. Human output keeps its
/// second line of advice; `--json` gets one error.
fn no_database(json: bool, home: &Path) -> i32 {
    let message = format!(
        "No HandTrue database yet at {}.",
        home::db_path(home).display()
    );
    if json {
        return fail(true, message);
    }
    println!("{} {message}", warn_mark());
    println!("  Start Claude Code with HandTrue enabled and try again.");
    1
}

fn cmd_setup(yes: bool) -> i32 {
    let Some(home) = require_home(false) else {
        return 1;
    };
    let Some(settings_path) = settings::settings_path() else {
        return fail(false, "Could not determine the Claude Code settings path.");
    };
    println!("{}", setup::screen(&home, &settings_path));
    if !yes && !confirm("Set this up?") {
        println!(
            "Nothing was changed. Run `handtrue setup --yes` to set it up without being asked."
        );
        return 1;
    }
    // After the question, on a line of its own; without one, the screen
    // already ends with a blank line.
    if !yes {
        println!();
    }
    cmd_enable(false)
}

fn cmd_set(feature: Option<&str>, value: Option<&str>, here: bool) -> i32 {
    let Some(home) = require_home(false) else {
        return 1;
    };
    let loaded = Options::load(&home);
    let conn = open_db(&home);
    let (project_id, root) = workspace_for_cwd(conn.as_ref().map(|d| &d.conn));
    let Some(name) = feature else {
        let Some(options) = loaded else {
            return fail(false, "Not set up yet. Run `handtrue setup`.");
        };
        for f in Feature::ALL {
            let state = match (options.on(*f, ""), options.on(*f, &project_id)) {
                (true, true) => "on",
                (true, false) => "off in this project",
                (false, _) => "off",
            };
            println!("  {:<16} {state:<20} {}", f.name(), f.about());
        }
        println!(
            "\nChange one with `handtrue set <name> on|off`, or add --here for this project only."
        );
        return 0;
    };
    let Some(f) = Feature::parse(name) else {
        let names: Vec<&str> = Feature::ALL.iter().map(|f| f.name()).collect();
        return fail(
            false,
            format!("Unknown name {name}. Use one of: {}.", names.join(", ")),
        );
    };
    let on = match value {
        Some("on") => true,
        Some("off") => false,
        _ => return fail(false, format!("Say `handtrue set {name} on` or `off`.")),
    };
    // A file that is there and cannot be read holds choices; it is not
    // replaced with ones the user did not make.
    let Some(mut options) = loaded else {
        return fail(
            false,
            if crate::options::path(&home).exists() {
                format!(
                    "{} cannot be read. Fix or delete it, then run `handtrue enable`.",
                    crate::options::path(&home).display()
                )
            } else {
                "Not set up yet. Run `handtrue setup`.".to_string()
            },
        );
    };
    options.set(f, on, here.then_some((project_id.as_str(), root.as_str())));
    if let Err(e) = options.save(&home) {
        return fail(false, format!("Could not save the change: {e}"));
    }
    if f == Feature::CoAuthor && !here {
        if let Err(e) = setup::sync_attribution(&home, on) {
            println!(
                "{} The attribution setting was not changed: {e}",
                warn_mark()
            );
        }
    }
    if f == Feature::StateFile && !on {
        let root = here.then(|| Path::new(root.as_str()));
        crate::statefile::remove(&home, root);
    }
    println!(
        "{} {} is {}{}.",
        ok_mark(),
        f.name(),
        if on { "on" } else { "off" },
        if here {
            format!(" in {root}")
        } else {
            String::new()
        }
    );
    if on && here && !options.on(f, &project_id) {
        println!(
            "{} It is still off everywhere: `handtrue set {} on`.",
            warn_mark(),
            f.name()
        );
    }
    if f == Feature::CoAuthor && here && !on {
        println!(
            "  Claude Code's own line stays off through your user settings. For this project, set\n  \
             \"includeCoAuthoredBy\": true in its .claude/settings.json."
        );
    }
    0
}

fn cmd_pickup(which: &str, list: bool, json: bool) -> i32 {
    let Some(home) = require_home(json) else {
        return 1;
    };
    if !home::db_path(&home).exists() {
        return no_database(json, &home);
    }
    // Remarks go to stderr: stdout is the handoff an agent reads.
    let opened = open_told(&home).and_then(|db| catch_up(&home, db));
    let mut db = match opened {
        Ok(db) => db,
        Err(e) => {
            return fail(
                json,
                format!("The database cannot be used: {e}. See `handtrue doctor`."),
            )
        }
    };
    let now = handtrue_core::time::now_ms();
    let (project_id, root) = workspace_for_cwd(Some(&db.conn));
    // Set by Claude Code in the commands an agent runs.
    let session = std::env::var("CLAUDE_CODE_SESSION_ID")
        .ok()
        .filter(|s| !s.is_empty());
    let deadline = Some(std::time::Instant::now() + Duration::from_secs(5));
    let answer = if list {
        handtrue_core::handoff::entries(&db.conn, &project_id, session.as_deref(), 20, deadline)
            .map(Answer::List)
    } else {
        let request = pickup::Request {
            project_id: &project_id,
            current: session.as_deref(),
            arg: which,
            now_ms: now,
            deadline,
        };
        pickup::answer(&db.conn, &request)
    };
    let answer = match answer {
        Ok(a) => a,
        Err(e) => return fail(json, e),
    };
    match answer {
        Answer::Handoff { session_id, text } => {
            if let Some(current) = session.filter(|s| *s != session_id) {
                let ev = pickup::event(&current, &project_id, &session_id, now);
                if handtrue_core::eventlog::append(&mut db.conn, &ev).is_err() {
                    let _ = handtrue_core::spool::write(&home::spool_dir(&home), &ev);
                }
            }
            if json {
                let value = serde_json::json!({
                    "session_id": session_id,
                    "tokens": handtrue_core::text::estimate_tokens(&text),
                    "handoff": text,
                });
                println!("{}", json_text(&value).unwrap_or_default());
            } else {
                println!("{text}");
            }
            0
        }
        Answer::List(entries) if !entries.is_empty() => {
            let entries = pickup::with_titles(entries);
            if json {
                let rows: Vec<serde_json::Value> = entries
                    .iter()
                    .map(|e| {
                        serde_json::json!({
                            "session_id": e.session_id,
                            "title": e.title,
                            "last_event_ms": e.last_event_ms,
                            "evidence": e.brief,
                        })
                    })
                    .collect();
                let value = serde_json::json!({ "workspace_root": root, "sessions": rows });
                println!("{}", json_text(&value).unwrap_or_default());
            } else {
                println!("Recent work in this project");
                print!("{}", pickup::rows(&entries, now));
                if session.is_some() {
                    println!("\nAsk the user which one, then run `handtrue pickup <id>`.");
                } else {
                    println!("\nIn Claude Code, type `/pickup <number>`, or see one here with `handtrue pickup <number>`.");
                }
            }
            0
        }
        Answer::List(_) | Answer::Nothing if json => {
            let value = serde_json::json!({ "workspace_root": root, "sessions": [] });
            println!("{}", json_text(&value).unwrap_or_default());
            0
        }
        Answer::List(_) | Answer::Nothing => {
            println!("No earlier work is recorded for {root}.");
            0
        }
        Answer::NoSuch(why) => fail(json, format!("Nothing was picked up: {why}.")),
    }
}

fn cmd_enable(dry_run: bool) -> i32 {
    let Some(home) = require_home(false) else {
        return 1;
    };
    let Some(settings_path) = settings::settings_path() else {
        println!(
            "{} Could not determine the Claude Code settings path.",
            fail_mark()
        );
        return 1;
    };
    // Velra's record is taken over first, so that the first hook finds it --
    // but not when the settings cannot be edited: Velra then goes on
    // recording, and what it records would be missed.
    if !dry_run && crate::legacy::pending(&home).is_some() {
        let features = Features::for_version(None);
        if let Err(e) = settings::enable(&settings_path, &home, "handtrue", &features, false, true)
        {
            println!("{} {e}", fail_mark());
            return 1;
        }
    }
    // A dry run writes nothing: not even `$HANDTRUE_HOME`, which creating (or
    // tightening the mode of) is a write.
    if !dry_run {
        if let Err(e) = home::ensure_home(&home) {
            println!("{} Could not create {}: {e}", fail_mark(), home.display());
            return 1;
        }
    }
    let mut moved = None;
    if !dry_run {
        match crate::legacy::import(&home) {
            Ok(from) => moved = from,
            Err(e) => {
                println!("{} {e}", fail_mark());
                return 1;
            }
        }
    }
    // §6.2 step 1: create the settings directory if Claude Code is absent.
    let mut claude_missing = false;
    if let Some(dir) = settings_path.parent() {
        if !dir.exists() {
            claude_missing = true;
            if !dry_run {
                if let Err(e) = std::fs::create_dir_all(dir) {
                    println!("{} Could not create {}: {e}", fail_mark(), dir.display());
                    return 1;
                }
            }
        }
    }
    let detection = compat::detect(Duration::from_secs(3));
    let features = Features::for_version(detection.version());
    let bin = stable_bin_path();
    let options = Options::load(&home);
    let first_time = options.is_none();
    let options = options.unwrap_or_default();
    let attribution = options.on(Feature::CoAuthor, "");
    match settings::enable(&settings_path, &home, &bin, &features, attribution, dry_run) {
        Ok(outcome) => {
            if let Some(diff) = outcome.diff {
                if diff.trim().is_empty() {
                    println!("{} HandTrue already enabled; no changes.", ok_mark());
                } else {
                    print!("{diff}");
                    println!("\n(dry run: nothing was written)");
                }
                println!();
                println!("{}", setup::others(&home, &settings_path));
                if let Some(plan) = crate::legacy::plan(&home) {
                    println!("\n{plan}");
                }
                return 0;
            }
            if claude_missing {
                println!("{} Claude Code not detected; hooks registered and will activate when it is installed.", warn_mark());
            }
            // The state file is refreshed even when the settings file needed
            // no change, so that a moved binary is repaired by `handtrue enable`.
            let mut state = State::load(&home);
            if state.hooks_existed_before.is_none() {
                state.hooks_existed_before = Some(outcome.hooks_existed_before);
            }
            state.bin_path = Some(bin.clone());
            state.settings_path = Some(outcome.target.display().to_string());
            state.claude_version = detection.version().map(|v| v.to_string());
            state.handtrue_version = Some(env!("CARGO_PKG_VERSION").to_string());
            if outcome.changed {
                state.enabled_ms = Some(handtrue_core::time::now_ms());
                state.last_backup = outcome.backup.as_ref().map(|p| p.display().to_string());
            }
            state.attribution_added |= outcome.attribution;
            let _ = state.save(&home);
            // A file that is there but cannot be read holds the user's
            // choices; it is left for them to look at.
            if first_time {
                if crate::options::path(&home).exists() {
                    println!(
                        "{} {} cannot be read, so the parts it controls stay off. Fix or delete it, then run `handtrue enable`.",
                        warn_mark(),
                        crate::options::path(&home).display()
                    );
                } else if let Err(e) = options.save(&home) {
                    println!("{} Could not save the options: {e}", warn_mark());
                }
            }
            let skill = setup::install_skill(&settings_path, &bin);
            match &skill {
                Ok(setup::Skill::Foreign(p)) => println!(
                    "{} {} is not HandTrue's, so it was left alone and /pickup is not installed. \
                     `handtrue pickup` does the same.",
                    warn_mark(),
                    p.display()
                ),
                Err(e) => println!(
                    "{} Could not install /pickup: {e}. `handtrue pickup` does the same.",
                    warn_mark()
                ),
                Ok(_) => {}
            }

            let cleaned = crate::legacy::clean_repositories();
            if let Some(old) = &moved {
                println!(
                    "{} Took over from Velra. Its record was copied from {}, and the original is still there.",
                    ok_mark(),
                    old.display()
                );
                println!(
                    "  Restart open Claude Code sessions: until then they may still record there."
                );
            }
            if cleaned > 0 {
                println!("  Removed Velra's state file from {cleaned} repository(s).");
            }

            if !outcome.changed && !first_time {
                println!("{} HandTrue already enabled.", ok_mark());
                return 0;
            }

            println!("{} HandTrue enabled for Claude Code.", ok_mark());
            if outcome.created_file {
                println!("  Created {}", outcome.target.display());
            }
            match &outcome.backup {
                Some(b) => println!(
                    "  Settings: {}  (backup: {})",
                    outcome.target.display(),
                    b.display()
                ),
                None => println!("  Settings: {}", outcome.target.display()),
            }
            if !outcome.changes.skipped.is_empty() {
                println!(
                    "  Skipped (needs a newer Claude Code, {}): {}",
                    detection.describe(),
                    outcome.changes.skipped.join(", ")
                );
            }
            if outcome.disable_all_hooks {
                println!(
                    "{} \"disableAllHooks\": true is set, so no hooks run until you remove it.",
                    warn_mark()
                );
            }
            println!();
            if first_time {
                println!("{}\n", setup::others(&home, &settings_path));
            }
            println!("Nothing else required. Keep coding normally.");
            println!("Tip: to continue earlier work, start a new Claude Code session and type /pickup in its message box.");
            0
        }
        Err(e) => {
            println!("{} {e}", fail_mark());
            1
        }
    }
}

fn confirm(prompt: &str) -> bool {
    use std::io::Write;
    if !std::io::stdin().is_terminal() {
        return false;
    }
    print!("{prompt} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
}

fn cmd_disable(purge: bool, yes: bool, dry_run: bool) -> i32 {
    let Some(home) = require_home(false) else {
        return 1;
    };
    let Some(settings_path) = settings::settings_path() else {
        println!(
            "{} Could not determine the Claude Code settings path.",
            fail_mark()
        );
        return 1;
    };
    // Velra may be set up without HandTrue having taken over. What it changed
    // is then recorded in its own directory.
    let velra = crate::legacy::pending(&home);
    let state = match &velra {
        Some(old) if !home::state_path(&home).exists() => State::load(old),
        _ => State::load(&home),
    };
    // Remove the `hooks` key only if it did not exist before `enable` (§6.4).
    let remove_hooks_key = state.hooks_existed_before == Some(false);
    match settings::disable(
        &settings_path,
        &home,
        remove_hooks_key,
        state.attribution_added,
        dry_run,
    ) {
        Ok(outcome) => {
            if let Some(diff) = outcome.diff {
                if diff.trim().is_empty() {
                    println!("{} HandTrue is not enabled; no changes.", ok_mark());
                } else {
                    print!("{diff}");
                    println!("\n(dry run: nothing was written)");
                }
                for line in setup::removable(&home, &settings_path) {
                    println!("  Would also remove {line}");
                }
                return 0;
            }
            // Not when nothing was enabled by this home: there is no state
            // then, and nothing of it to update.
            if state.attribution_added {
                let mut state = state;
                state.attribution_added = false;
                let _ = state.save(&home);
            }
            let removed = setup::remove_extras(&home, &settings_path);
            crate::legacy::clean_repositories();
            if outcome.changed {
                println!(
                    "{} HandTrue disabled. Claude Code is otherwise untouched.",
                    ok_mark()
                );
                if let Some(b) = &outcome.backup {
                    println!(
                        "  Settings: {}  (backup: {})",
                        outcome.target.display(),
                        b.display()
                    );
                }
            } else {
                println!("{} HandTrue was not enabled; nothing to remove.", ok_mark());
            }
            for line in &removed {
                println!("  Removed {line}");
            }
            if purge {
                if !yes && !confirm(&format!("Delete {} (backups are kept)?", home.display())) {
                    println!("  Kept {}. Re-run with --yes to delete it.", home.display());
                    return 0;
                }
                match purge_home(&home) {
                    Ok(()) => {
                        println!("{} Removed {} (backups kept).", ok_mark(), home.display());
                        if let Some(old) = crate::legacy::velra_home() {
                            println!(
                                "  Velra's record is still in {}. Delete it too if you want none kept.",
                                old.display()
                            );
                        }
                    }
                    Err(e) => {
                        println!(
                            "{} Could not fully remove {}: {e}",
                            warn_mark(),
                            home.display()
                        );
                        return 1;
                    }
                }
            }
            0
        }
        Err(e) => {
            println!("{} {e}", fail_mark());
            1
        }
    }
}

/// Deletes `$HANDTRUE_HOME` except `backups/`.
fn purge_home(home: &Path) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(home) {
        // Nothing to delete.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name() == "backups" {
            continue;
        }
        let path = entry.path();
        let result = if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        result?;
    }
    Ok(())
}

struct Installed {
    handlers: Vec<settings::InstalledHandler>,
    /// How many handlers of Velra, the earlier name, are registered.
    velras: usize,
    settings_text: Option<String>,
    settings_path: Option<PathBuf>,
}

const VELRA_REGISTERED: &str = "the hooks of Velra, HandTrue's earlier name, are registered — run `handtrue enable` to replace them and keep what they recorded";

fn read_installed() -> Installed {
    let path = settings::settings_path().map(|p| settings::resolve_target(&p));
    // Without its byte order mark, which `enable` keeps but no parser takes.
    let text = path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| settings::split_bom(&t).1.to_string());
    let (handlers, velras) = text
        .as_deref()
        .map(settings::installed_handlers)
        .unwrap_or_default();
    Installed {
        handlers,
        velras,
        settings_text: text,
        settings_path: path,
    }
}

fn open_db(home: &Path) -> Option<Db> {
    home::db_path(home)
        .exists()
        .then(|| open_told(home).ok())
        .flatten()
}

/// Opens the database. One that does not open for damage is replaced by the
/// opening itself, and whoever ran the command is told.
fn open_told(home: &Path) -> Result<Db, DbError> {
    let db = Db::open(&home::db_path(home), Role::Cli)?;
    if let Some(to) = &db.rotated_corrupt {
        remark(true, moved_aside(to));
    }
    Ok(db)
}

fn moved_aside(to: &Path) -> String {
    format!(
        "The database was damaged. It was moved to {}, and a new one was started.",
        to.display()
    )
}

/// Folds in what is recorded. A database that turns out to be damaged is moved
/// aside, and what waits in the spool goes into the new one.
fn catch_up(home: &Path, mut db: Db) -> Result<Db, DbError> {
    let spool = home::spool_dir(home);
    let corrupt = |db: &mut Db| matches!(reducer::reduce_all(&mut db.conn, Some(&spool)), Err(DbError::Sqlite(e)) if is_corrupt(&e));
    if !corrupt(&mut db) {
        // Again for the other errors, which are not worth a second path.
        if let Err(e) = reducer::reduce_all(&mut db.conn, Some(&spool)) {
            remark(true, format!("Could not catch up the reducer: {e}"));
        }
        return Ok(db);
    }
    drop(db);
    let path = home::db_path(home);
    if let Some(to) = Db::replace_damaged(&path, Role::Cli, corrupt)? {
        remark(true, moved_aside(&to));
    }
    let mut db = Db::open(&path, Role::Cli)?;
    reducer::reduce_all(&mut db.conn, Some(&spool))?;
    Ok(db)
}

fn cmd_status(json: bool) -> i32 {
    let Some(home) = require_home(json) else {
        return 1;
    };
    let installed = read_installed();
    let detection = compat::detect(Duration::from_secs(3));
    let features = Features::for_version(detection.version());
    let expected = settings::REGISTRATIONS
        .iter()
        .filter(|r| (r.supported)(&features))
        .count();
    let bin = State::load(&home).bin_path;
    let bin_ok = bin
        .as_deref()
        .map(|b| Path::new(b).exists())
        .unwrap_or(false);
    let enabled = !installed.handlers.is_empty();

    // A database the hooks cannot use -- a newer schema, a migration that
    // cannot complete -- means every hook is a no-op that spools; status is
    // not healthy then, whatever the settings say (DECISIONS D118).
    let (db, mut database_error) = if home::db_path(&home).exists() {
        match open_told(&home) {
            Ok(db) => (Some(db), None),
            Err(e) => (None, Some(e.to_string())),
        }
    } else {
        (None, None)
    };
    let mut sessions = 0i64;
    let mut events = 0i64;
    let mut last_event_ms = 0i64;
    if let Some(db) = &db {
        let counts = db.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM sessions), COUNT(*), COALESCE(MAX(ts_ms), 0) FROM events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        );
        match counts {
            Ok(found) => (sessions, events, last_event_ms) = found,
            Err(e) => database_error = Some(e.to_string()),
        }
        if let Some(what) = handtrue_core::db::damage(&db.conn) {
            database_error = Some(format!("it is damaged: {what}"));
        }
    }
    let db_size = std::fs::metadata(home::db_path(&home))
        .map(|m| m.len())
        .unwrap_or(0);
    let healthy = enabled
        && bin_ok
        && installed.handlers.len() >= expected.min(1)
        && database_error.is_none();
    let (workspace_id, workspace_root) = workspace_for_cwd(db.as_ref().map(|d| &d.conn));

    if json {
        let value = serde_json::json!({
            "enabled": enabled,
            "handlers": installed.handlers.len(),
            "velra_handlers": installed.velras,
            "expected_handlers": expected,
            "binary": bin,
            "binary_exists": bin_ok,
            "claude_code": detection.describe(),
            "db_path": home::db_path(&home).display().to_string(),
            "db_bytes": db_size,
            "sessions": sessions,
            "events": events,
            "last_event_age": (last_event_ms > 0).then(|| handtrue_core::time::human_age(handtrue_core::time::now_ms() - last_event_ms)),
            "features": Options::load(&home).map(|o| Feature::ALL.iter().map(|f| (f.name(), o.on(*f, &workspace_id))).collect::<std::collections::BTreeMap<_, _>>()),
            "database_error": database_error,
            "workspace_root": workspace_root,
            "healthy": healthy,
        });
        println!("{}", json_text(&value).unwrap_or_default());
        return i32::from(!healthy);
    }

    if enabled {
        println!(
            "{} Enabled ({} hook handlers registered)",
            ok_mark(),
            installed.handlers.len()
        );
    } else {
        println!("{} Not enabled. Run `handtrue enable`.", fail_mark());
    }
    if installed.velras > 0 {
        println!("{} {}", warn_mark(), VELRA_REGISTERED);
    }
    println!("  Claude Code: {}", detection.describe());
    match (&bin, bin_ok) {
        (Some(b), true) => println!("  Binary:      {b}"),
        (Some(b), false) => println!(
            "{} Binary:      {b} (missing — run `handtrue enable` to repair)",
            warn_mark()
        ),
        (None, _) => println!("  Binary:      (not recorded; run `handtrue enable`)"),
    }
    match &database_error {
        None => println!(
            "  Database:    {} ({} KiB)",
            home::db_path(&home).display(),
            db_size / 1024
        ),
        Some(e) => println!(
            "{} Database:    {} cannot be used: {e}. Hooks keep their events aside until it can; see `handtrue doctor`.",
            fail_mark(),
            home::db_path(&home).display()
        ),
    }
    println!("  Tracking:    {sessions} session(s), {events} event(s)");
    if last_event_ms > 0 {
        println!(
            "  Last event:  {} ago",
            handtrue_core::time::human_age(handtrue_core::time::now_ms() - last_event_ms)
        );
    } else {
        println!("  Last event:  none yet");
    }
    match Options::load(&home) {
        Some(o) => {
            let off: Vec<&str> = Feature::ALL
                .iter()
                .filter(|f| !o.on(**f, &workspace_id))
                .map(|f| f.name())
                .collect();
            if off.is_empty() {
                println!("  Features:    all on (`handtrue set` lists them)");
            } else {
                println!("  Features:    off here: {}", off.join(", "));
            }
        }
        None if enabled => println!(
            "{} Features:    /pickup and the evidence line are not set up; run `handtrue enable`",
            warn_mark()
        ),
        None => {}
    }
    i32::from(!healthy)
}

/// Best-effort network-filesystem detection (WAL is unreliable there).
fn on_network_fs(path: &Path) -> bool {
    let display = path.to_string_lossy();
    display.starts_with("\\\\") || display.starts_with("//") || on_network_mount(&display)
}

/// Whether the mount holding `path` is a network one, from `/proc/mounts`.
#[cfg(target_os = "linux")]
fn on_network_mount(path: &str) -> bool {
    let Ok(mounts) = std::fs::read_to_string("/proc/mounts") else {
        return false;
    };
    let mut best: Option<(usize, String)> = None;
    for line in mounts.lines() {
        let mut parts = line.split_whitespace();
        let (_dev, mount, fstype) = (parts.next(), parts.next(), parts.next());
        let (Some(mount), Some(fstype)) = (mount, fstype) else {
            continue;
        };
        // `/mnt/nfs` does not hold `/mnt/nfs2/home`.
        let under = path
            .strip_prefix(mount)
            .is_some_and(|rest| mount.ends_with('/') || rest.is_empty() || rest.starts_with('/'));
        if under && best.as_ref().is_none_or(|(len, _)| mount.len() > *len) {
            best = Some((mount.len(), fstype.to_string()));
        }
    }
    best.is_some_and(|(_, fs)| {
        matches!(
            fs.as_str(),
            "nfs" | "nfs4" | "cifs" | "smbfs" | "afpfs" | "fuse.sshfs" | "9p"
        )
    })
}

#[cfg(not(target_os = "linux"))]
fn on_network_mount(_path: &str) -> bool {
    false
}

/// The workspace the current directory belongs to: `(project_id, root)`.
///
/// The hook's mapping (`handtrue_core::workspace::resolve`), except that inside a
/// repository the nearest directory the ledger recorded a session in wins
/// (`resolve_recorded`): Claude Code started in a subdirectory records it
/// as the workspace, and a terminal there has no `CLAUDE_PROJECT_DIR` to say
/// so. Without a ledger it is the plain mapping.
fn workspace_for_cwd(conn: Option<&rusqlite::Connection>) -> (String, String) {
    handtrue_core::workspace::resolve_recorded(None, |id| {
        conn.is_some_and(|c| handtrue_core::sessions::is_recorded_workspace(c, id))
    })
}

fn cmd_doctor(json: bool) -> i32 {
    let Some(home) = require_home(json) else {
        return 1;
    };
    let mut checks: Vec<Check> = Vec::new();
    let installed = read_installed();
    let detection = compat::detect(Duration::from_secs(3));
    let features = Features::for_version(detection.version());
    let state = State::load(&home);

    match &installed.settings_path {
        Some(p) if p.exists() => match &installed.settings_text {
            Some(text) => {
                match jsonc_parser::parse_to_ast(text, &Default::default(), &Default::default()) {
                    Ok(_) => checks.push(Check::Ok(format!("settings parse: {}", p.display()))),
                    Err(e) => checks.push(Check::Fail(format!(
                        "settings parse failed at line {}, column {}: {}",
                        e.line_display(),
                        e.column_display(),
                        e.kind()
                    ))),
                }
            }
            None => checks.push(Check::Fail(format!("settings unreadable: {}", p.display()))),
        },
        Some(p) => checks.push(Check::Warn(format!(
            "no settings file yet at {}",
            p.display()
        ))),
        None => checks.push(Check::Fail("could not determine the settings path".into())),
    }

    match state.bin_path.as_deref() {
        Some(bin) if Path::new(bin).exists() => checks.push(Check::Ok(format!("binary: {bin}"))),
        Some(bin) => checks.push(Check::Fail(format!(
            "binary missing: {bin} — run `handtrue enable` to repair"
        ))),
        None => checks.push(Check::Warn(
            "binary path not recorded; run `handtrue enable`".into(),
        )),
    }

    let expected: Vec<&settings::Registration> = settings::REGISTRATIONS
        .iter()
        .filter(|r| (r.supported)(&features))
        .collect();
    let missing: Vec<String> = expected
        .iter()
        .filter(|r| {
            !installed.handlers.iter().any(|(event, args, _)| {
                event == r.event && args.iter().map(String::as_str).eq(r.args.iter().copied())
            })
        })
        .map(|r| format!("{} ({})", r.event, r.args.join(" ")))
        .collect();
    if installed.handlers.is_empty() {
        checks.push(Check::Fail(
            "no HandTrue hooks registered — run `handtrue enable`".into(),
        ));
    } else if missing.is_empty() {
        // One event can carry several handlers (`Stop` runs both the hook and
        // the async reducer), so counting registrations and calling them events
        // overstates the coverage.
        let mut events: Vec<&str> = expected.iter().map(|r| r.event).collect();
        events.sort_unstable();
        events.dedup();
        checks.push(Check::Ok(format!(
            "{} hook handlers registered across {} events",
            expected.len(),
            events.len()
        )));
    } else {
        checks.push(Check::Warn(format!(
            "missing hook registrations: {}",
            missing.join(", ")
        )));
    }

    if installed.velras > 0 {
        checks.push(Check::Warn(VELRA_REGISTERED.into()));
    }

    if !installed.handlers.is_empty() {
        let skill = settings::settings_path().map(|p| setup::skill_path(&p));
        match skill {
            Some(p) if setup::is_our_skill(&p) => {
                checks.push(Check::Ok(format!("/pickup: {}", p.display())))
            }
            _ => checks.push(Check::Warn(
                "/pickup is not installed — run `handtrue enable`; `handtrue pickup` does the same"
                    .into(),
            )),
        }
        if Options::load(&home).is_none() {
            checks.push(Check::Warn(
                "options.json is missing or unreadable, so the evidence line, state file, held message and co-author checks are off — run `handtrue enable`".into(),
            ));
        }
    }

    if installed
        .settings_text
        .as_deref()
        .is_some_and(settings::disable_all_hooks)
    {
        checks.push(Check::Warn(
            "\"disableAllHooks\": true is set; no hooks run".into(),
        ));
    }

    if !features.prompt_id {
        checks.push(Check::Warn(format!(
            "Claude Code {} does not send prompt_id; delivery keys fall back to timestamps",
            detection.describe()
        )));
    }

    let db_path = home::db_path(&home);
    if db_path.exists() {
        match open_told(&home) {
            Ok(db) => {
                if let Some(what) = handtrue_core::db::damage(&db.conn) {
                    checks.push(Check::Fail(format!(
                        "database is damaged: {what} — `handtrue pickup --list` moves it aside and starts a new one"
                    )));
                }
                let mode = handtrue_core::db::journal_mode(&db.conn).unwrap_or_default();
                let version = handtrue_core::db::user_version(&db.conn).unwrap_or(-1);
                if mode.eq_ignore_ascii_case("wal") {
                    checks.push(Check::Ok(format!("database: WAL, schema v{version}")));
                } else {
                    checks.push(Check::Warn(format!(
                        "database journal mode is {mode}, expected WAL"
                    )));
                }
                let unreduced: i64 = db
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM events WHERE id > COALESCE((SELECT last_event_id FROM reducer_cursor WHERE id = 1), 0)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                if unreduced > 5_000 {
                    checks.push(Check::Warn(format!("{unreduced} events not reduced yet")));
                }
                let last: i64 = db
                    .conn
                    .query_row("SELECT COALESCE(MAX(ts_ms), 0) FROM events", [], |r| {
                        r.get(0)
                    })
                    .unwrap_or(0);
                if last == 0 {
                    checks.push(Check::Warn(
                        "no hook events recorded yet — hooks may be disabled by `disableAllHooks` or managed policy".into(),
                    ));
                } else {
                    checks.push(Check::Ok(format!(
                        "last hook event {} ago",
                        handtrue_core::time::human_age(handtrue_core::time::now_ms() - last)
                    )));
                }
            }
            Err(e) => checks.push(Check::Fail(format!("database will not open: {e}"))),
        }
    } else {
        checks.push(Check::Warn(format!(
            "no database yet at {}",
            db_path.display()
        )));
    }

    let backlog = handtrue_core::spool::backlog(&home::spool_dir(&home));
    if backlog > 1_000 {
        checks.push(Check::Warn(format!(
            "{backlog} spool files waiting to be ingested"
        )));
    } else if backlog > 0 {
        checks.push(Check::Ok(format!("spool backlog: {backlog}")));
    }

    let corrupt: Vec<String> = std::fs::read_dir(&home)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.contains(".corrupt-"))
                .collect()
        })
        .unwrap_or_default();
    if !corrupt.is_empty() {
        checks.push(Check::Warn(format!(
            "rotated corrupt databases present: {}",
            corrupt.join(", ")
        )));
    }

    if on_network_fs(&home) {
        checks.push(Check::Warn(format!(
            "{} looks like a network filesystem; SQLite WAL is unreliable there",
            home.display()
        )));
    }

    let errors = crate::log::recent_errors(&home, 3, handtrue_core::time::now_ms());
    if errors.is_empty() {
        checks.push(Check::Ok("no recent errors".into()));
    } else {
        for e in &errors {
            checks.push(Check::Warn(format!("recent error: {e}")));
        }
    }

    let failed = checks.iter().any(|c| matches!(c, Check::Fail(_)));
    if json {
        let value = serde_json::json!({
            "checks": checks.iter().map(|c| serde_json::json!({"level": c.level(), "message": c.message()})).collect::<Vec<_>>(),
            "healthy": !failed,
        });
        println!("{}", json_text(&value).unwrap_or_default());
    } else {
        for c in &checks {
            c.print();
        }
    }
    i32::from(failed)
}
