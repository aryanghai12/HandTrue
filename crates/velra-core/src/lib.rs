//! Velra core: pure task-state logic (intents, reverts, command outcomes,
//! continuation state machine, capsule rendering) plus the SQLite event log
//! and reducer. Nothing in this crate talks to Claude Code directly.

pub mod changes;
pub mod checkpoint;
pub mod coauthor;
pub mod commands;
pub mod constraint;
pub mod continuation;
pub mod db;
pub mod event;
pub mod eventlog;
pub mod evidence;
pub mod git;
pub mod handoff;
pub mod hash;
pub mod intent;
pub mod material;
pub mod model;
pub mod order;
pub mod paths;
pub mod prompt;
pub mod provenance;
pub mod redact;
pub mod reducer;
pub mod render;
pub mod restore;
pub mod revert;
pub mod runner;
pub mod shell;
pub mod snapshot;
pub mod spool;
pub mod staging;
pub mod testids;
pub mod text;
pub mod time;
pub mod todo;
pub mod transcript;
pub mod workspace;
