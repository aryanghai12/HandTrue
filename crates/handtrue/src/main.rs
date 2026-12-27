//! handtrue — local-first session continuity for Claude Code.
//!
//! The hook path (`handtrue hook <event>`, `handtrue reduce`) dispatches straight
//! from `argv` and never initializes clap, a logger, an async runtime or a
//! global regex (§3.2).

mod atomic;
mod cli;
mod compat;
mod gitcmd;
mod held;
mod home;
mod hook;
mod legacy;
mod log;
mod normalize;
mod options;
mod pickup;
mod settings;
mod setup;
mod statefile;

fn main() {
    let ts_ms = handtrue_core::time::now_ms();
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let first = first.as_ref().map(|a| a.to_string_lossy().into_owned());
    match first.as_deref() {
        Some("hook") => {
            hook::run(
                "hook",
                args.next().map(|a| a.to_string_lossy().into_owned()),
                ts_ms,
            );
            std::process::exit(0);
        }
        Some("reduce") => {
            hook::run("reduce", None, ts_ms);
            std::process::exit(0);
        }
        _ => std::process::exit(cli::run()),
    }
}
