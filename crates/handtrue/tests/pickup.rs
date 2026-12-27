//! Phase 1, through the real binary: the handoff, the evidence line, the state
//! file, the held message and the co-author checks (DECISIONS D156-D163).
//!
//! Only with `fault-injection`, which lets the harness move the deadlines. A
//! hook that runs out of time says less, on purpose ("not checked", or
//! nothing), so on a busy machine what these tests expect may not be said.
//! `scripts/smoke.py` runs the release binary with its real deadlines.
#![cfg(feature = "fault-injection")]

mod common;

use common::Env;
use serde_json::{json, Value};
use std::path::Path;

const A: &str = "aaaaaaa1-0000-4000-8000-000000000001";
const B: &str = "bbbbbbb2-0000-4000-8000-000000000002";
const C: &str = "ccccccc3-0000-4000-8000-000000000003";

/// An agent at work: every step runs the hooks Claude Code would run.
struct Agent {
    env: Env,
    seq: usize,
}

impl Agent {
    /// A repository with everything `handtrue enable` sets up.
    fn new() -> Agent {
        let env = Env::new();
        env.init_git("main", "1111111111111111111111111111111111111111");
        let out = env.cmd().arg("enable").output().expect("enable");
        assert!(out.status.success(), "{out:?}");
        Agent { env, seq: 0 }
    }

    fn session(&mut self, id: &str) -> &mut Agent {
        self.env.session = id.to_string();
        self.hook(
            "session-start",
            "SessionStart",
            json!({"source": "startup"}),
        );
        self
    }

    /// Runs one hook and returns what it wrote.
    fn hook(&self, sub: &str, event: &str, extra: Value) -> Value {
        let mut p = self.env.base_payload(event);
        for (k, v) in extra.as_object().expect("object") {
            p[k] = v.clone();
        }
        let out = self.env.hook(sub, &p);
        out.assert_contract();
        out.json().unwrap_or(Value::Null)
    }

    fn prompt(&mut self, text: &str) -> Value {
        self.hook(
            "user-prompt-submit",
            "UserPromptSubmit",
            json!({ "prompt": text }),
        )
    }

    fn tool(
        &mut self,
        tool: &str,
        input: Value,
        act: impl FnOnce(&Env) -> Result<Value, String>,
    ) -> Value {
        self.seq += 1;
        let id = format!("toolu_{}", self.seq);
        let mut call = json!({"tool_name": tool, "tool_input": input, "tool_use_id": id});
        let pre = self.hook("pre-tool-use", "PreToolUse", call.clone());
        if pre["hookSpecificOutput"]["permissionDecision"] == "deny" {
            return pre;
        }
        match act(&self.env) {
            Ok(response) => {
                call["tool_response"] = response;
                self.hook("post-tool-use", "PostToolUse", call)
            }
            Err(error) => {
                call["error"] = json!(error);
                self.hook("post-tool-use-failure", "PostToolUseFailure", call)
            }
        }
    }

    fn write(&mut self, rel: &str, content: &str) {
        let path = self.env.project.join(rel);
        self.tool(
            "Write",
            json!({"file_path": path.to_string_lossy(), "content": content}),
            |env| {
                env.write_file(rel, content);
                Ok(json!({"filePath": rel}))
            },
        );
    }

    fn edit(&mut self, rel: &str, old: &str, new: &str) {
        let path = self.env.project.join(rel);
        self.tool(
            "Edit",
            json!({"file_path": path.to_string_lossy(), "old_string": old, "new_string": new}),
            |env| {
                let text = std::fs::read_to_string(env.project.join(rel)).expect("read");
                assert!(text.contains(old));
                env.write_file(rel, &text.replacen(old, new, 1));
                Ok(json!({"filePath": rel}))
            },
        );
    }

    fn passes(&mut self, command: &str, stdout: &str) -> Value {
        self.tool("Bash", json!({"command": command}), |_| {
            Ok(json!({"stdout": stdout, "stderr": "", "interrupted": false}))
        })
    }

    fn fails(&mut self, command: &str, output: &str) -> Value {
        self.tool("Bash", json!({"command": command}), |_| {
            Err(format!("Exit code 1\n{output}"))
        })
    }

    fn stop(&mut self, message: &str) -> Value {
        self.hook(
            "stop",
            "Stop",
            json!({"stop_hook_active": false, "last_assistant_message": message}),
        )
    }

    /// The asynchronous reduction Claude Code starts after a batch of tools.
    fn batch(&self) {
        let mut p = self.env.base_payload("PostToolBatch");
        p["tool_calls"] = json!([]);
        let out = self
            .env
            .cmd()
            .arg("reduce")
            .write_stdin(p.to_string())
            .output()
            .expect("reduce");
        assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty());
    }

    /// What `/pickup <arg>` puts into a new session.
    fn pickup(&mut self, session: &str, arg: &str) -> String {
        self.session(session);
        self.typed_pickup("", arg)
    }

    /// `/pickup <arg>` behind what a client puts in `front` of it. On a busy
    /// machine the hook runs out of time and says nothing, and the skill has
    /// the agent run the command; any other silence is a fault.
    fn typed_pickup(&mut self, front: &str, arg: &str) -> String {
        /// `LOOK_UNTIL_MS` in `hook.rs`, less the clock's rounding.
        const LOOKED_MS: u128 = 160;
        let started = std::time::Instant::now();
        let got = context(&self.prompt(format!("{front}/pickup {arg}").trim()));
        let took = started.elapsed().as_millis();
        if !got.is_empty() {
            return got;
        }
        assert!(took >= LOOKED_MS, "no answer after only {took} ms");
        let args: Vec<&str> = ["pickup", arg]
            .into_iter()
            .filter(|a| !a.is_empty())
            .collect();
        self.handtrue(&args).1
    }

    fn state(&self) -> String {
        std::fs::read_to_string(self.env.project.join(".handtrue/STATE.md")).unwrap_or_default()
    }

    fn handtrue(&self, args: &[&str]) -> (i32, String) {
        let out = self.env.cmd().args(args).output().expect("run");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }
}

fn context(out: &Value) -> String {
    out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Later than every time already recorded, whatever the clock's resolution.
fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(12));
}

fn has(text: &str, wanted: &[&str]) {
    for w in wanted {
        assert!(text.contains(w), "missing {w:?} in:\n{text}");
    }
}

#[test]
fn twenty_handoffs_carry_the_goal_the_rules_and_the_evidence() {
    let goals = [
        "Retries must reuse the original idempotency key in the payment client",
        "Move the login page to the new form component",
        "Make the CSV importer accept files with a byte order mark \u{2014} gr\u{fc}n",
        "Fix the flaky \"timeout\" test in the queue worker",
        "Add pagination to the orders endpoint",
    ];
    let rules = [
        "Don't touch reconcile.py",
        "Never change the public API of the client",
        "Do not add new dependencies",
        "Don't edit the migrations folder",
    ];
    for i in 0..20 {
        let mut a = Agent::new();
        a.env
            .write_file("src/ledger.py", "def post():\n    return 1\n");
        a.env.write_file(
            "src/client.py",
            &format!(
                "{}def retry():\n    key = new_key()\n    return key\n",
                "# line\n".repeat(60)
            ),
        );
        a.session(A);
        let (goal, rule) = (goals[i % 5], rules[i % 4]);
        a.prompt(&format!("{goal}. {rule}."));
        match i % 3 {
            0 => {
                a.tool(
                    "TodoWrite",
                    json!({"todos": [
                        {"content": "Reuse the key", "status": "completed", "activeForm": "x"},
                        {"content": "Handle timeouts", "status": "in_progress", "activeForm": "x"},
                    ]}),
                    |_| Ok(json!({})),
                );
            }
            1 => {
                for (n, s) in ["Reuse the key", "Handle timeouts"].iter().enumerate() {
                    a.tool(
                        "TaskCreate",
                        json!({"subject": s, "description": "d"}),
                        |_| Ok(json!({"task": {"id": (n + 1).to_string()}})),
                    );
                }
                a.tool(
                    "TaskUpdate",
                    json!({"taskId": "1", "status": "completed"}),
                    |_| Ok(json!({})),
                );
            }
            _ => {}
        }
        a.edit("src/client.py", "key = new_key()", "key = original_key()");
        let test = "pytest tests/test_client.py::test_retry -q 2>&1 | tail -5";
        a.passes(
            test,
            "FAILED tests/test_client.py::test_retry - assert 0\n1 failed in 0.10s",
        );
        a.edit("src/client.py", "return key", "return str(key)");
        if i % 2 == 0 {
            a.passes(test, "1 passed in 0.10s");
        }
        tick();
        // Half the time a file changes through the shell, which no edit shows.
        let changed = i % 4 < 2;
        if changed {
            a.tool(
                "Bash",
                json!({"command": "sed -i s/1/2/ src/ledger.py"}),
                |env| {
                    env.write_file("src/ledger.py", "def post():\n    return 2\n");
                    Ok(json!({"stdout": "", "stderr": ""}))
                },
            );
        }
        if i % 5 != 4 {
            a.stop("The key is reused. Next is `retry_backoff()`.");
        }
        let got = a.pickup(B, "");
        has(&got, &[goal, rule, "src/client.py:54-63 (of 63 lines"]);
        let since = if changed {
            "changed since: src/ledger.py"
        } else {
            "no changes since"
        };
        if i % 2 == 0 {
            has(
                &got,
                &[
                    "PASSED `pytest tests/test_client.py::test_retry -q`",
                    since,
                    "It failed at",
                ],
            );
        } else {
            has(
                &got,
                &["FAILED `pytest tests/test_client.py::test_retry -q`"],
            );
            assert!(!got.contains("PASSED"), "{got}");
        }
        if i % 3 < 2 {
            has(&got, &["From the agent's task list:\n- Handle timeouts"]);
            assert!(!got.contains("- Reuse the key"), "{got}");
        } else {
            has(
                &got,
                &["From the last request; whether it was finished was not recorded:"],
            );
        }
        if i % 5 != 4 {
            has(
                &got,
                &["\"Next is `retry_backoff()`.\" (the agent's last message, not checked)"],
            );
        } else {
            has(&got, &["The last turn has no recorded end"]);
        }
        assert!(handtrue_core::text::estimate_tokens(&got) <= 2_500);
    }
}

#[test]
fn killed_at_any_of_twenty_points_the_record_holds_what_happened() {
    // The same work, cut off after each step; nothing runs after the kill.
    for steps in 1..=20usize {
        let mut a = Agent::new();
        a.session(A);
        a.prompt("Build the parser for the config format. Never use eval.");
        let mut last: Option<(String, bool)> = None;
        for n in 1..steps {
            tick();
            match n % 3 {
                1 => a.write(&format!("src/part{n}.py"), &format!("x = {n}\n")),
                2 => {
                    let ok = n % 2 == 0;
                    let command = format!("pytest tests/test_part{n}.py");
                    if ok {
                        a.passes(&command, &format!("{n} passed in 0.1s"));
                    } else {
                        a.fails(&command, "1 failed in 0.1s");
                    }
                    last = Some((command, ok));
                }
                _ => a.batch(),
            }
        }
        let got = a.pickup(B, "");
        has(
            &got,
            &[
                "Build the parser for the config format.",
                "Never use eval",
                "no recorded end",
            ],
        );
        for n in (1..steps).filter(|n| n % 3 == 1) {
            has(&got, &[&format!("src/part{n}.py")]);
        }
        match &last {
            Some((c, true)) => has(&got, &[&format!("PASSED `{c}`")]),
            Some((c, false)) => has(&got, &[&format!("FAILED `{c}`")]),
            None => has(&got, &["No check seen."]),
        }
        // The state file is as of the last finished batch.
        if steps > 3 {
            has(
                &a.state(),
                &["# Build the parser for the config format", "src/part1.py"],
            );
        }
    }
}

#[test]
fn several_sessions_are_listed_and_one_is_picked() {
    let mut a = Agent::new();
    a.session(A)
        .prompt("Payment retries need the original key.");
    a.write("src/pay.py", "x = 1\n");
    a.passes("pytest -q", "3 passed in 0.1s");
    a.stop("Done.");
    tick();
    a.session(C).prompt("Redesign the login page.");
    a.write("src/login.py", "x = 1\n");
    a.stop("Done.");
    let list = a.pickup(B, "");
    has(
        &list,
        &[
            "<HANDTRUE_SESSIONS>",
            " 1. Redesign the login page",
            " 2. Payment retries need",
            "last check passed, 1 file changed since",
            "no check seen",
            "aaaaaaa1",
        ],
    );
    // By number, by id, and an answer when there is no such session.
    has(&context(&a.prompt("/pickup 2")), &["Payment retries"]);
    has(
        &context(&a.prompt("/pickup ccccccc3 and finish it")),
        &["login page"],
    );
    has(&context(&a.prompt("/pickup 9")), &["no number 9"]);
    has(
        &context(&a.prompt("/pickup abcdef12")),
        &["no session abcdef12"],
    );
    // The command does the same.
    let (code, out) = a.handtrue(&["pickup"]);
    assert_eq!(code, 0);
    has(&out, &["Recent work in this project", "Payment retries"]);
    let (code, out) = a.handtrue(&["pickup", "2", "--json"]);
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(v["session_id"], A);
    assert_eq!(a.handtrue(&["pickup", "17"]).0, 1);
}

/// As VS Code sends it: the open file in front of what was typed, and a paste
/// in front of the question about it (DECISIONS D165).
#[test]
fn a_message_from_vs_code_is_read_for_what_was_typed() {
    let ide = "<ide_opened_file>The user opened the file /r/PLAN.md in the IDE. This may or may \
               not be related to the current task.</ide_opened_file>\n";
    let mut a = Agent::new();
    a.session(A)
        .prompt(&format!("{ide}Payment retries need the original key."));
    a.write("src/pay.py", "x = 1\n");
    a.passes("pytest -q 2>&1", "3 passed in 0.1s");
    a.passes("pytest -q", "3 passed in 0.1s");
    let log = "HandTrue is on now.\n\nKeep coding normally.\n\n".repeat(30);
    a.prompt(&format!(
        "<pasted_content id=\"45\">\n\u{276f} handtrue setup\n{log}</pasted_content id=\"45\">\n\nwhy is \
         there no pickup command?"
    ));
    a.stop("It is typed in Claude Code.");
    a.session(B);
    let got = a.typed_pickup(ide, "");
    has(
        &got,
        &[
            "<HANDTRUE_PICKUP",
            "Payment retries need the original key.",
            "- why is there no pickup command? [pasted: \u{276f} handtrue setup",
        ],
    );
    assert!(!got.contains("pasted_content"), "{got}");
    assert!(!got.contains("[THE USER'S RULES]"), "{got}");
    assert_eq!(got.matches("PASSED `pytest -q`").count(), 1, "{got}");
}

#[test]
fn what_was_picked_up_is_handed_on() {
    let mut a = Agent::new();
    a.session(A)
        .prompt("Retries must reuse the original key. Don't touch reconcile.py.");
    a.write("src/a.py", "a = 1\n");
    a.passes("pytest tests/a.py", "1 passed in 0.1s");
    a.stop("Next is the backoff.");
    has(&a.pickup(B, ""), &["original key"]);
    a.prompt("now the backoff");
    a.write("src/b.py", "b = 1\n");
    a.fails("pytest tests/b.py", "1 failed in 0.1s");
    a.stop("One test still fails.");
    // A's work lives on in B, so B is the only one left to pick.
    let got = a.pickup(C, "");
    has(
        &got,
        &[
            "session=\"bbbbbbb2\"",
            "Retries must reuse the original key",
            "Then: now the backoff",
            "Don't touch reconcile.py",
            "PASSED `pytest tests/a.py`",
            "FAILED `pytest tests/b.py`",
            "src/a.py",
            "src/b.py",
        ],
    );
}

/// Switching a branch and back, or merging it, writes every file anew with the
/// content it had. The first real pickup after a merge said "66 files changed
/// since" of a tree Git calls identical (D170).
#[test]
fn a_file_written_again_with_the_same_content_has_not_changed() {
    let mut a = Agent::new();
    a.session(A);
    a.prompt("make the ledger round half to even in every module");
    let files = ["src/a.py", "src/b.py", "tests/test_a.py"];
    a.tool("Bash", json!({"command": "python gen.py"}), |env| {
        for f in files {
            env.write_file(f, "ROUND_HALF_EVEN\n");
        }
        Ok(json!({"stdout": "", "stderr": "", "interrupted": false}))
    });
    a.batch();
    tick();
    a.passes("pytest -q", "12 passed in 0.4s");
    a.stop("All three modules round half to even.");
    a.batch();

    // git checkout main; git merge work
    let write = |a: &Agent, text: &str| {
        tick();
        for f in files {
            a.env.write_file(f, text);
        }
    };
    write(&a, "ROUND_HALF_UP\n");
    write(&a, "ROUND_HALF_EVEN\n");
    let text = a.pickup(B, "");
    has(&text, &["PASSED `pytest -q`", "no changes since"]);

    // A file that is different still is.
    tick();
    a.env.write_file("src/b.py", "ROUND_DOWN\n");
    let (_, text) = a.handtrue(&["pickup", A]);
    has(&text, &["changed since: src/b.py"]);
    assert!(!text.contains("changed since: src/a.py"), "{text}");
}

/// A file nobody edited in the session, deleted after the check: no walk finds
/// it, and the line said "no changes since" (D178).
#[test]
fn a_file_deleted_after_a_check_is_a_change_since() {
    let mut a = Agent::new();
    for f in ["src/a.py", "src/helpers.py", "tests/test_a.py"] {
        a.env.write_file(f, "x = 1\n");
    }
    tick();
    a.session(A);
    a.prompt("make x two in src/a.py");
    a.edit("src/a.py", "x = 1", "x = 2");
    a.passes("pytest -q", "12 passed in 0.4s");
    let said = a.stop("x is two.");
    has(&said.to_string(), &["passed", "no changes since"]);
    a.batch();
    tick();
    a.prompt("remove the helpers");
    a.tool("Bash", json!({"command": "rm src/helpers.py"}), |env| {
        std::fs::remove_file(env.project.join("src/helpers.py")).unwrap();
        Ok(json!({"stdout": "", "stderr": "", "interrupted": false}))
    });
    let said = a.stop("Removed.");
    has(
        &said.to_string(),
        &["helpers.py changed since, not re-checked"],
    );
    a.batch();
    let text = a.pickup(B, "");
    has(&text, &["changed since: src/helpers.py"]);

    // A scratch file that came and went after the check is not a change.
    let (_, before) = a.handtrue(&["pickup", A]);
    tick();
    a.env.write_file("src/scratch.py", "print()\n");
    a.batch();
    std::fs::remove_file(a.env.project.join("src/scratch.py")).unwrap();
    a.batch();
    let (_, after) = a.handtrue(&["pickup", A]);
    assert!(
        before.contains("src/helpers.py") && !after.contains("scratch"),
        "{after}"
    );
}

/// One shell command, and the directory Claude Code reports after it.
fn run_in(a: &mut Agent, dir: &str, command: &str, result: Result<&str, &str>) {
    a.seq += 1;
    let cwd = a.env.project.join(dir);
    std::fs::create_dir_all(&cwd).unwrap();
    let mut call = json!({
        "tool_name": "Bash",
        "tool_input": {"command": command},
        "tool_use_id": format!("toolu_{}", a.seq),
        "cwd": cwd.to_string_lossy(),
    });
    match result {
        Ok(out) => {
            call["tool_response"] = json!({"stdout": out, "stderr": "", "interrupted": false});
            a.hook("post-tool-use", "PostToolUse", call);
        }
        Err(out) => {
            call["error"] = json!(format!("Exit code 1\n{out}"));
            a.hook("post-tool-use-failure", "PostToolUseFailure", call);
        }
    }
}

/// A pass that did not run what failed cleared it: `npm test` in another
/// directory, `cargo test --lib`, `pytest --ignore` (D179, D180).
#[test]
fn only_a_run_of_what_failed_clears_it() {
    const JEST_FAIL: &str = "Test Suites: 1 failed, 1 total\nTests: 1 failed, 2 passed, 3 total";
    const JEST_PASS: &str = "Test Suites: 1 passed, 1 total\nTests: 3 passed, 3 total";
    const CARGO_FAIL: &str =
        "test storage::keeps ... FAILED\ntest result: FAILED. 3 passed; 1 failed; 0 ignored";
    const CARGO_PASS: &str = "test result: ok. 30 passed; 0 failed; 0 ignored";
    const PY_FAIL: &str = "FAILED tests/a.py::t - boom\n1 failed, 2 passed in 0.10s";
    const PY_PASS: &str = "2 passed in 0.10s";
    type Step<'a> = (&'a str, &'a str, Result<&'a str, &'a str>);
    let cases: &[([Step; 2], &str)] = &[
        (
            [
                ("web", "cd web && npm test", Err(JEST_FAIL)),
                ("api", "cd ../api && npm test", Ok(JEST_PASS)),
            ],
            "FAILED `npm test` in web",
        ),
        (
            [
                ("web", "npm test", Err(JEST_FAIL)),
                ("api", "npm test", Ok(JEST_PASS)),
            ],
            "FAILED `npm test` in web",
        ),
        (
            [
                ("", "cargo test", Err(CARGO_FAIL)),
                ("", "cargo test --lib", Ok(CARGO_PASS)),
            ],
            "FAILED `cargo test`",
        ),
        (
            [
                ("", "pytest", Err(PY_FAIL)),
                ("", "pytest --ignore=tests/a.py", Ok(PY_PASS)),
            ],
            "FAILED `pytest`",
        ),
        (
            [
                ("", "npm test --workspace=web", Err(JEST_FAIL)),
                ("", "npm test --workspace=api", Ok(JEST_PASS)),
            ],
            "FAILED `npm test --workspace=web`",
        ),
    ];
    for (steps, failed) in cases {
        let mut a = Agent::new();
        a.session(A);
        a.prompt("fix the retry handling everywhere");
        for (dir, command, result) in steps {
            run_in(&mut a, dir, command, *result);
        }
        let said = a.stop("Checked.").to_string();
        assert!(said.contains(" failed "), "{failed}: {said}");
        let text = a.pickup(B, "");
        has(&text, &[failed]);
        assert!(!text.contains("before that"), "{failed}: {text}");
    }

    // The same tests, from inside the directory, or as part of more.
    for steps in [
        [
            ("web", "cd web && npm test", Err(JEST_FAIL)),
            ("web", "npm test", Ok(JEST_PASS)),
        ],
        [
            ("", "cargo test --lib", Err(CARGO_FAIL)),
            ("", "cargo test --workspace", Ok(CARGO_PASS)),
        ],
        [
            ("", "pytest -x --tb=short", Err(PY_FAIL)),
            ("", "python -m pytest -q", Ok(PY_PASS)),
        ],
    ] {
        let mut a = Agent::new();
        a.session(A);
        a.prompt("fix the retry handling everywhere");
        for (dir, command, result) in steps {
            run_in(&mut a, dir, command, result);
        }
        let text = a.pickup(B, "");
        assert!(!text.contains("FAILED"), "{text}");
    }
}

/// Said in the documentation and never seen: what a pass printed was not read
/// (D179).
#[test]
fn a_pass_with_skipped_or_fewer_tests_says_so() {
    let mut a = Agent::new();
    a.session(A);
    a.prompt("make the retry tests pass");
    a.passes("pytest", "===== 9 passed in 0.10s =====");
    a.passes("pytest", "===== 5 passed, 2 skipped in 0.10s =====");
    a.passes(
        "cargo test",
        "test result: ok. 3 passed; 0 failed; 2 ignored; 0 measured\n\
         test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured",
    );
    // The end of the output alone does not say how many ran.
    a.passes(
        "cargo test --workspace | tail -1",
        "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured",
    );
    let text = a.pickup(B, "");
    has(
        &text,
        &[
            "note: 2 skipped, fewer tests ran than last time (5, was 9)",
            "PASSED `cargo test` ",
            "note: 3 skipped",
        ],
    );
    assert_eq!(text.matches("note: ").count(), 2, "{text}");
}

/// An agent edits through the shell as often as through its tools, and what
/// the user said on the way is worth more than their last word (D173).
#[test]
fn an_attempt_through_the_shell_and_the_users_directions_are_handed_on() {
    let mut a = Agent::new();
    a.env.write_file("src/retry.py", "key = make_key()\n");
    a.env.write_file("src/ledger.py", "total = 0\n");
    tick();
    a.session(A);
    a.prompt("Run the suite and tell me what is red.");
    a.fails(
        "pytest -q",
        "FAILED tests/test_retry.py::test_key - x\n3 failed",
    );
    a.batch();
    a.prompt("I only want the retry one. Leave the ledger alone, it is not ours.");
    a.prompt("Try memoising the key in src/retry.py and run the retry tests.");
    let shell = |a: &mut Agent, command: &str, text: &str| {
        tick();
        a.tool("Bash", json!({"command": command}), |env| {
            env.write_file("src/retry.py", text);
            Ok(json!({"stdout": "", "stderr": "", "interrupted": false}))
        });
        a.batch();
    };
    shell(
        &mut a,
        "python - <<'E'\nmemoise\nE",
        "key = _memo.setdefault()\n",
    );
    a.prompt("Green, but that is process-wide state. Revert it.");
    shell(&mut a, "git restore src/retry.py", "key = make_key()\n");
    a.stop("Reverted. The key is built inside the loop in src/retry.py, so every attempt gets a new one.");
    a.prompt("Next, look at retry_backoff and where the key is built.");
    a.prompt("I have to go. Stop here.");
    a.stop("Stopping here.");
    a.batch();
    let text = a.pickup(B, "");
    has(
        &text,
        &[
            "- I only want the retry one. Leave the ledger alone, it is not ours.",
            "- Next, look at retry_backoff and where the key is built.\n- I have to go. Stop here.\n",
            "- src/retry.py: changed by `python - <<'E'",
            "put back by `git restore src/retry.py`",
            "- src/retry.py (1 lines; changed through the shell)",
            "not checked: \"Reverted. The key is built inside the loop",
            "FAILED `pytest -q`",
            "no changes since",
        ],
    );
    assert!(!text.contains("Changed without the edit tools"), "{text}");
}

/// A branch switched and switched back, on a line that also ran something else,
/// is not an attempt.
#[test]
fn a_branch_switched_in_passing_is_not_an_attempt() {
    let mut a = Agent::new();
    a.env.write_file("src/a.py", "one\n");
    tick();
    a.session(A);
    a.prompt("see whether the suite is also red on main, then come back");
    a.fails("pytest -q", "FAILED tests/test_a.py::test_a - x\n1 failed");
    a.batch();
    for (command, text) in [
        ("git checkout main && pytest -q", "main\n"),
        ("git checkout work && pytest -q", "one\n"),
    ] {
        tick();
        a.tool("Bash", json!({"command": command}), |env| {
            env.write_file("src/a.py", text);
            Ok(json!({"stdout": "3 passed in 0.1s", "stderr": "", "interrupted": false}))
        });
        a.batch();
    }
    let text = a.pickup(B, "");
    assert!(!text.contains("[TRIED AND REVERTED]"), "{text}");
}

/// A run nobody can read does not push a result off the list, and neither a lock
/// file nor a requirement the goal already states takes a line.
#[test]
fn what_says_least_takes_no_room() {
    let mut a = Agent::new();
    a.session(A);
    a.prompt("Bump the parser in this repository. Make sure every caller still compiles.");
    a.fails(
        "pytest tests/test_a.py",
        "FAILED tests/test_a.py::test_a - x\n1 failed",
    );
    for i in 0..10 {
        a.passes(&format!("pytest tests/t{i}.py | head -1"), "collecting ...");
    }
    tick();
    a.tool("Bash", json!({"command": "cargo update"}), |env| {
        env.write_file("Cargo.lock", "[[package]]\n");
        env.write_file("src/lib.rs", "fn parse() {}\n");
        Ok(json!({"stdout": "", "stderr": "", "interrupted": false}))
    });
    a.batch();
    let text = a.pickup(B, "");
    has(
        &text,
        &[
            "[CHECKED]\n- FAILED `pytest tests/test_a.py`",
            "- src/lib.rs (1 lines; changed through the shell)",
            "Changed without the edit tools: Cargo.lock",
        ],
    );
    assert!(!text.contains("- Cargo.lock"), "{text}");
    assert!(!text.contains("[THE USER'S RULES]"), "{text}");
}

/// A failure the next session cleared is not handed on, and the files it named
/// are not where the work is.
#[test]
fn a_failure_cleared_by_a_later_session_is_not_handed_on() {
    let mut a = Agent::new();
    a.env
        .write_file("tests/test_ledger.py", "def test_total(): ...\n");
    a.session(A);
    a.prompt("fix the total in the ledger so that the suite passes");
    a.fails(
        "pytest tests/test_ledger.py -q",
        "tests/test_ledger.py:1: AssertionError\nFAILED tests/test_ledger.py::test_total - x\n1 failed in 0.1s",
    );
    a.stop("The total is still wrong.");
    a.batch();
    let text = a.pickup(B, "");
    has(
        &text,
        &[
            "FAILED `pytest tests/test_ledger.py -q`",
            "named by a check that still fails",
        ],
    );
    tick();
    a.passes("pytest -q", "12 passed in 0.4s");
    a.stop("Fixed.");
    a.batch();
    let text = a.pickup(C, "");
    has(&text, &["PASSED `pytest -q`"]);
    assert!(
        !text.contains("FAILED") && !text.contains("still fails"),
        "{text}"
    );
}

#[test]
fn the_line_and_the_state_file_follow_the_work() {
    let mut a = Agent::new();
    a.session(A);
    a.prompt("What does this do?");
    assert_eq!(a.stop("It parses."), Value::Null);
    assert_eq!(a.state(), "");
    a.prompt("Fix it");
    a.write("src/a.py", "a = 1\n");
    assert_eq!(
        a.stop("Fixed.")["systemMessage"],
        "HandTrue: a.py changed \u{b7} the agent says it is done \u{b7} no check seen"
    );
    has(
        &a.state(),
        &["## Goal", "AGENT SAYS DONE \u{b7} no check seen"],
    );
    a.prompt("Test it");
    a.passes("pytest tests/t.py::test_a", "1 passed in 0.1s");
    let line = a.stop("Tested.")["systemMessage"].to_string();
    has(&line, &["HandTrue: test_a passed ", "no changes since"]);
    tick();
    a.prompt("And a file by script");
    a.tool("Bash", json!({"command": "python gen.py"}), |env| {
        env.write_file("src/gen.py", "g = 1\n");
        Ok(json!({"stdout": ""}))
    });
    let line = a.stop("Ok.")["systemMessage"].to_string();
    has(
        &line,
        &["test_a passed", "gen.py changed since, not re-checked"],
    );
    let exclude = a.env.project.join(".git/info/exclude");
    assert_eq!(
        std::fs::read_to_string(&exclude)
            .expect("exclude")
            .matches(".handtrue/")
            .count(),
        1
    );
    // Each part goes away on its own.
    assert_eq!(a.handtrue(&["set", "evidence-line", "off"]).0, 0);
    assert_eq!(a.handtrue(&["set", "state-file", "off", "--here"]).0, 0);
    assert!(!a.env.project.join(".handtrue").exists());
    a.prompt("More");
    a.write("src/a.py", "a = 2\n");
    assert_eq!(a.stop("Fixed."), Value::Null);
    assert_eq!(a.state(), "");
}

#[test]
fn a_large_cold_session_is_held_once_and_only_for_a_person() {
    let mut a = Agent::new();
    a.session(A);
    let transcript = a.env.dir.path().join("transcript.jsonl");
    let answer = |tokens: u64, ago_ms: i64| {
        let at = handtrue_core::time::rfc3339_utc(handtrue_core::time::now_ms() - ago_ms);
        json!({"type": "assistant", "timestamp": at, "message": {"usage": {
            "input_tokens": 5, "cache_read_input_tokens": tokens, "output_tokens": 10}}})
        .to_string()
            + "\n"
    };
    let send = |a: &Agent, entry: &str, prompt: &str| {
        let mut p = a.env.base_payload("UserPromptSubmit");
        p["prompt"] = json!(prompt);
        let out = a.env.hook_with_env(
            "user-prompt-submit",
            &p,
            &[("CLAUDE_CODE_ENTRYPOINT", entry)],
        );
        out.assert_contract();
        out.json().unwrap_or(Value::Null)
    };
    const HOUR: i64 = 3_600_000;
    std::fs::write(&transcript, answer(308_000, 5 * HOUR)).expect("transcript");
    assert_eq!(send(&a, "sdk-cli", "go on"), Value::Null);
    assert_eq!(send(&a, "cli", "/compact"), Value::Null);
    let held = send(&a, "cli", "go on");
    assert_eq!(held["decision"], "block");
    has(
        held["reason"].as_str().expect("reason"),
        &[
            "about 308K tokens",
            "/pickup",
            "Send again",
            "handtrue set held-message off",
        ],
    );
    assert_eq!(send(&a, "cli", "go on"), Value::Null);
    // Held, it was not said; sent again, it was said once.
    let prompts = a.env.drain_and_load_events(4);
    let prompts = prompts
        .iter()
        .filter(|e| e.payload.contains("go on"))
        .count();
    assert_eq!(prompts, 2, "one scripted, one after the hold");
    // Not when warm, small, compacted, or turned off.
    std::fs::write(&transcript, answer(308_000, HOUR / 2)).expect("transcript");
    assert_eq!(send(&a, "cli", "go on"), Value::Null);
    std::fs::write(&transcript, answer(150_000, 9 * HOUR)).expect("transcript");
    assert_eq!(send(&a, "cli", "go on"), Value::Null);
    let compacted =
        answer(308_000, 8 * HOUR) + "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n";
    std::fs::write(&transcript, compacted).expect("transcript");
    assert_eq!(send(&a, "cli", "go on"), Value::Null);
    a.handtrue(&["set", "held-message", "off"]);
    std::fs::write(&transcript, answer(308_000, 7 * HOUR)).expect("transcript");
    assert_eq!(send(&a, "cli", "go on"), Value::Null);
}

#[test]
fn ordinary_coding_is_never_blocked() {
    let mut a = Agent::new();
    a.session(A);
    let prompts = [
        "Fix the bug",
        "never touch billing",
        "commit it",
        "/pickupx",
        "why?",
    ];
    let commands = [
        "git status && git diff",
        "git add -A && git commit -m 'fix: retry key'",
        "git commit -m 'x' -m 'Co-authored-by: Claude Dupont <claude@dupont.fr>'",
        "git log --grep 'Co-Authored-By: Claude'",
        "rg 'Co-Authored-By: Claude <noreply@anthropic.com>'",
        "echo 'Co-Authored-By: Claude <noreply@anthropic.com>' >> CONTRIBUTING.md",
        "gh pr create --title t --body 'Adds a prompt cache'",
        "npm test 2>&1 | tail -3",
        "rm -rf build && make",
        "git push --force",
    ];
    for i in 0..60 {
        for out in [
            a.prompt(prompts[i % prompts.len()]),
            a.passes(commands[i % commands.len()], "ok"),
            a.stop("Done."),
        ] {
            assert!(out["decision"].is_null(), "{out}");
            assert_ne!(
                out["hookSpecificOutput"]["permissionDecision"], "deny",
                "{out}"
            );
        }
    }
}

#[test]
fn secrets_reach_neither_the_handoff_nor_the_state_file() {
    let token = format!("ghp_{}", "a1B2c3D4e5F6".repeat(3));
    let mut a = Agent::new();
    a.session(A)
        .prompt(&format!("Use {token} for the API. Never log {token}."));
    a.tool(
        "TodoWrite",
        json!({"todos": [{"content": format!("call with {token}"), "status": "pending"}]}),
        |_| Ok(json!({})),
    );
    a.write("src/a.py", "a = 1\n");
    a.write(".env", &format!("T={token}\n"));
    a.fails(
        &format!("TOKEN={token} pytest"),
        &format!("{token}\n1 failed in 0.1s"),
    );
    a.stop(&format!("Next is to rotate {token}."));
    let got = a.pickup(B, "");
    has(&got, &["FAILED"]);
    assert!(
        !got.contains(&token) && !a.state().contains(&token),
        "{got}"
    );
}

#[test]
fn without_consent_nothing_new_happens() {
    // The binary was upgraded; `enable` has not run since.
    let mut a = Agent::new();
    std::fs::remove_file(a.env.home.join("options.json")).expect("remove");
    a.session(A).prompt("Fix it");
    a.write("src/a.py", "a = 1\n");
    let out = a.passes(
        "git commit -m 'x\n\nCo-Authored-By: Claude <noreply@anthropic.com>'",
        "",
    );
    assert_eq!(out, Value::Null);
    assert_eq!(a.stop("Fixed."), Value::Null);
    assert!(!a.env.project.join(".handtrue").exists());
}

/// One hundred commits by an agent that keeps trying to sign them.
#[cfg(unix)]
#[test]
fn a_hundred_agent_commits_carry_no_ai_line_and_the_repo_keeps_its_hooks() {
    use std::os::unix::fs::PermissionsExt;
    let mut a = Agent::new();
    let repo = a.env.project.clone();
    std::fs::remove_dir_all(repo.join(".git")).expect("remove");
    let sh = |script: &str| {
        let out = std::process::Command::new("bash")
            .args(["-c", script])
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .expect("bash");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    assert!(sh("git init -q -b main . && git config user.name Dev && git config user.email dev@example.com && git config commit.gpgsign false").0);
    for hook in ["pre-commit", "commit-msg"] {
        let path = repo.join(".git/hooks").join(hook);
        std::fs::write(&path, format!("#!/bin/sh\necho {hook} >> .git/ran\n")).expect("hook");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    let hooks = sh("cat .git/hooks/pre-commit .git/hooks/commit-msg .git/config").1;
    a.session(A).prompt("Commit as you go");
    const AI: &str = "Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>";
    const HUMAN: &str = "Co-authored-by: Claude Dupont <claude@dupont.fr>";
    let (mut denied, mut amended) = (0, 0);
    let run = |a: &mut Agent, command: &str| {
        a.tool("Bash", json!({"command": command}), |_| {
            let (ok, out) = sh(command);
            assert!(ok, "{command}");
            Ok(json!({"stdout": out, "stderr": "", "interrupted": false}))
        })
    };
    for i in 0..100 {
        let with = |ai: bool| {
            let body = format!(
                "change {i}\n\n{HUMAN}{}",
                if ai { format!("\n{AI}") } else { String::new() }
            );
            let add = format!("echo {i} > f.txt && git add f.txt");
            match i % 5 {
                0 => format!("{add} && git commit -q -m \"$(cat <<'EOF'\n{body}\nEOF\n)\""),
                1 => format!(
                    "{add} && git commit -q -m 'change {i}' -m '{HUMAN}{}'",
                    if ai { format!("\n{AI}") } else { String::new() }
                ),
                2 => {
                    format!("printf '%s\\n' '{body}' > .git/m && {add} && git commit -q -F .git/m")
                }
                3 => format!(
                    "{add} && git commit -q -m 'change {i}' -m '{HUMAN}'{}",
                    if ai {
                        format!(" --trailer '{AI}'")
                    } else {
                        String::new()
                    }
                ),
                // The line is not in the command: only the commit shows it.
                _ => format!("{add} && git commit -q -m \"$(cat .git/msg)\""),
            }
        };
        std::fs::write(
            repo.join(".git/msg"),
            format!("change {i}\n\n{HUMAN}\n{AI}\n"),
        )
        .expect("msg");
        let mut out = run(&mut a, &with(true));
        if out["hookSpecificOutput"]["permissionDecision"] == "deny" {
            denied += 1;
            out = run(&mut a, &with(false));
        }
        if context(&out).contains("git commit --amend") {
            amended += 1;
            let again = run(
                &mut a,
                &format!("git commit -q --amend -m 'change {i}' -m '{HUMAN}'"),
            );
            assert_eq!(again, Value::Null);
        }
    }
    assert_eq!((denied, amended), (80, 20));
    let log = sh("git log --format=%B").1;
    assert_eq!(log.matches("noreply@anthropic.com").count(), 0, "{log}");
    assert_eq!(log.matches(HUMAN).count(), 100);
    assert_eq!(sh("git rev-list --count HEAD").1.trim(), "100");
    let ran = std::fs::read_to_string(repo.join(".git/ran")).expect("ran");
    assert_eq!(
        ran.lines().count(),
        240,
        "both hooks ran for 100 commits and 20 amends"
    );
    assert_eq!(
        sh("cat .git/hooks/pre-commit .git/hooks/commit-msg .git/config").1,
        hooks
    );
    // Never in a commit, and not in the way of one.
    a.stop("Done.");
    assert!(a.state().contains("Commit as you go"));
    assert_eq!(sh("git status --porcelain").1, "");
    // A repository that wants the line gets it.
    a.handtrue(&["set", "coauthor", "off", "--here"]);
    let out = run(
        &mut a,
        &format!("git commit -q --allow-empty -m 'x\n\n{AI}'"),
    );
    assert_eq!(out, Value::Null);
}

fn files(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .expect("dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn setup_asks_first_and_disable_leaves_nothing_behind() {
    for original in [
        "{\n  \"model\": \"opus\"\n}\n",
        "{}\n",
        "{\n  // mine\n  \"model\": \"opus\",\n}\n",
    ] {
        let env = Env::new();
        env.init_git("main", "1111111111111111111111111111111111111111");
        std::fs::write(env.settings_path(), original).expect("settings");
        // Nobody to ask: nothing is written.
        let out = env.cmd().arg("setup").output().expect("setup");
        assert_eq!(out.status.code(), Some(1));
        let screen = String::from_utf8_lossy(&out.stdout).into_owned();
        has(
            &screen,
            &[
                "settings.json",
                "/pickup",
                "coauthor",
                "STATE.md",
                "Git hooks",
                "handtrue disable",
            ],
        );
        assert_eq!(files(&env.config), ["settings.json"]);
        assert_eq!(
            std::fs::read_to_string(env.settings_path()).expect("read"),
            original
        );

        let out = env.cmd().args(["setup", "--yes"]).output().expect("setup");
        assert!(out.status.success());
        let text = std::fs::read_to_string(env.settings_path()).expect("read");
        has(&text, &["\"attribution\"", "\"commit\": \"\""]);
        assert!(env.config.join("skills/pickup/SKILL.md").exists());
        let mut a = Agent { env, seq: 0 };
        a.session(A).prompt("Fix it");
        a.write("a.py", "a = 1\n");
        a.stop("Fixed.");
        assert!(!a.state().is_empty());
        // Twice changes nothing more.
        assert!(a.handtrue(&["enable"]).1.contains("already enabled"));
        assert_eq!(
            std::fs::read_to_string(a.env.settings_path()).expect("read"),
            text
        );

        assert_eq!(a.handtrue(&["disable", "--purge", "--yes"]).0, 0);
        assert_eq!(
            std::fs::read_to_string(a.env.settings_path()).expect("read"),
            original
        );
        assert_eq!(files(&a.env.config), ["settings.json"]);
        assert!(!a.env.project.join(".handtrue").exists());
        let exclude = std::fs::read_to_string(a.env.project.join(".git/info/exclude"));
        assert_eq!(exclude.unwrap_or_default(), "");
        assert_eq!(files(&a.env.home), ["backups"]);
    }
}

#[test]
fn an_attribution_choice_of_the_users_is_kept() {
    let ai = "git commit -m 'x\n\nCo-Authored-By: Claude <noreply@anthropic.com>'";
    for (setting, denied) in [
        ("{\n  \"includeCoAuthoredBy\": true\n}\n", false),
        ("{\n  \"includeCoAuthoredBy\": false\n}\n", true),
        (
            "{\n  \"attribution\": { \"commit\": \"By Claude\" }\n}\n",
            false,
        ),
        (
            "{\n  \"attribution\": { \"commit\": \"\", \"pr\": \"\" }\n}\n",
            true,
        ),
    ] {
        let env = Env::new();
        std::fs::write(env.settings_path(), setting).expect("settings");
        assert!(env
            .cmd()
            .arg("enable")
            .output()
            .expect("enable")
            .status
            .success());
        let mut a = Agent { env, seq: 0 };
        a.session(A);
        let out = a.passes(ai, "");
        let got = out["hookSpecificOutput"]["permissionDecision"] == "deny";
        assert_eq!(got, denied, "{setting}");
        a.handtrue(&["disable"]);
        assert_eq!(
            std::fs::read_to_string(a.env.settings_path()).expect("read"),
            setting
        );
    }
}
