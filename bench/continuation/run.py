#!/usr/bin/env python3
"""What does it cost to finish a task after leaving a session, and is the
result right?

    python bench/continuation/run.py --check
    HANDTRUE_ALLOW_LIVE_BENCHMARK=1 python bench/continuation/run.py --live \\
        --results bench/results/continuation-1

One old session works on a task and leaves it unfinished. The same unfinished
state is then continued in four ways ("arms"):

    pickup   a new session starts with /pickup
    fresh    a new session starts with nothing but the repository
    reopen   the old session is resumed
    summary  the old session is resumed and compacted, then goes on

A task counts as finished when its test passes. Until then the arm is told to
go on, at most `NUDGES` times, and everything it spends counts. Whether the
result is *correct* is judged afterwards by `tasks.judge`, whose rules include
one the user stated only in the old conversation.

What a reader has to know about the numbers:

* `pickup` runs first, on the tree the old session left. The others run on
  copies. Going first also means no arm warmed the prompt cache for it.
* The arms run within minutes of the old session, while its cache may still be
  warm. People come back later. `cold_usd` therefore charges what the first
  request read from the cache at the price of writing it. It is a calculation
  from measured tokens, and is reported beside the measured cost.
* Dollars are what Claude Code reports for the tokens used. On a subscription
  nothing is billed; the figures still compare the arms.
* Claude Code runs on the login this machine has. It loads this run's settings
  and none of the user's: no hooks, plugins, skills or memory of theirs, and
  their settings file is never written. The transcripts of a run are removed
  when it ends.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import datetime
import hashlib
import json
import os
import pathlib
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time

import tasks

HERE = pathlib.Path(__file__).resolve().parent
REPO_ROOT = HERE.parent.parent

ARMS = ("pickup", "fresh", "reopen", "summary")

# Set in docs/PRODUCT_PLAN.md ("How we prove it works") before any run.
TARGET_SAVING = 0.25
TARGET_REREAD = 60_000
#: Fewer complete replicates than this decide nothing.
MIN_REPLICATES = 3

NUDGE = "The task is not finished yet. Go on."
NUDGES = 2

LIVE_ENV = "HANDTRUE_ALLOW_LIVE_BENCHMARK"
CLAUDE_FLAGS = ("-p", "--input-format", "stream-json", "--output-format",
                "stream-json", "--verbose", "--include-hook-events",
                "--permission-mode", "bypassPermissions", "--strict-mcp-config",
                # Not the user's settings; the run's own are given by path.
                "--setting-sources", "project")
EDIT_TOOLS = ("Write", "Edit", "MultiEdit", "NotebookEdit")

#: Prices relative to one uncached input token, read on 2026-12-26 from
#: https://platform.claude.com/docs/en/about-claude/pricing
WRITE_5M, WRITE_1H, OUTPUT = 1.25, 2.0, 5.0
#: What reading the cache costs differs by model. A model that is not here
#: gets no `cold_usd`. Haiku 5.5 is left out on purpose: its prices step up
#: at 100K tokens, so one ratio does not describe a session.
READ = {"claude-fable-5-2": 0.025, "claude-fable-5-1": 0.025,
        "claude-opus-5-6": 0.05, "claude-opus-5-5": 0.05,
        "claude-sonnet-5-6": 0.05, "claude-sonnet-5-5": 0.05,
        "claude-opus-5": 0.1, "claude-sonnet-5": 0.1, "claude-haiku-4-5": 0.1}


class UsageLimit(Exception):
    """The plan's allowance is used up: nothing after this can be measured."""


# ------------------------------------------------------------------ sessions


def drive(claude, args, cwd, env, log_path, next_turn, *, model, budget,
          timeout_s) -> dict:
    """Runs one Claude Code process, sending `next_turn(n)` until it is None.

    The stream is kept as it came. Returns the session id and one mark per
    finished turn.
    """
    cmd = [str(claude), *CLAUDE_FLAGS, "--model", model,
           "--max-budget-usd", str(budget), *args]
    started = time.time()
    err_path = log_path.with_suffix(".stderr")
    marks: list[dict] = []
    session, sent = None, 0
    with open(log_path, "w", encoding="utf-8", newline="") as log, \
            open(err_path, "w", encoding="utf-8") as err:
        proc = subprocess.Popen(cmd, cwd=str(cwd), env=env, text=True,
                                encoding="utf-8", errors="replace", bufsize=1,
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=err)
        killer = threading.Timer(timeout_s, proc.kill)
        killer.start()

        def send(text: str) -> None:
            nonlocal sent
            sent += 1
            log.write(json.dumps({"_handtrue_bench": "turn_start",
                                  "turn": len(marks), "text": text}) + "\n")
            proc.stdin.write(json.dumps({"type": "user", "message": {
                "role": "user",
                "content": [{"type": "text", "text": text}]}}) + "\n")
            proc.stdin.flush()

        try:
            send(next_turn(0))
            for raw in proc.stdout:
                if not raw.strip():
                    continue
                log.write(raw if raw.endswith("\n") else raw + "\n")
                log.flush()
                try:
                    event = json.loads(raw)
                except json.JSONDecodeError:
                    continue
                if not isinstance(event, dict):
                    continue
                session = session or event.get("session_id")
                if event.get("type") != "result":
                    continue
                said = event.get("result")
                marks.append({"subtype": event.get("subtype"),
                              "error": said if event.get("is_error") else None,
                              "is_error": event.get("is_error"),
                              "total_cost_usd": event.get("total_cost_usd"),
                              "usage": event.get("usage")})
                text = None if event.get("is_error") else next_turn(len(marks))
                if text is None:
                    break
                send(text)
        except BrokenPipeError:
            pass
        finally:
            try:
                proc.stdin.close()
            except BrokenPipeError:
                pass
            try:
                proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
            killer.cancel()
    return {"session_id": session, "marks": marks,
            # A turn with no result was paid for, and nothing says how much.
            "cut_off": sent > len(marks),
            "exit": proc.returncode,
            "wall_seconds": round(time.time() - started, 1)}


# -------------------------------------------------------------- measurements


def read_jsonl(path: pathlib.Path) -> list[dict]:
    out = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(event, dict):
            out.append(event)
    return out


def requests(stream: pathlib.Path) -> list[dict]:
    """One entry per model request, in order: its usage and whether it edited.

    Claude Code writes one `assistant` line per content block, each with the
    whole request's usage, so lines are joined by message id. Subagents'
    requests count: they are paid for as well.
    """
    out: dict[str, dict] = {}
    for e in read_jsonl(stream):
        message = e.get("message") if e.get("type") == "assistant" else None
        if not isinstance(message, dict) or not isinstance(message.get("usage"), dict):
            continue
        r = out.setdefault(message.get("id") or f"line-{len(out)}",
                           {"usage": message["usage"], "edited": False,
                            "model": message.get("model")})
        for block in message.get("content") or []:
            if isinstance(block, dict) and block.get("type") == "tool_use" \
                    and block.get("name") in EDIT_TOOLS:
                r["edited"] = True
    return list(out.values())


def tokens(usage: dict, field: str) -> int:
    value = usage.get(field)
    return value if isinstance(value, int) else 0


def write_price(usage: dict) -> float:
    split = usage.get("cache_creation")
    long = isinstance(split, dict) and tokens(split, "ephemeral_1h_input_tokens")
    return WRITE_1H if long else WRITE_5M


def read_price(model: str | None) -> float | None:
    """By model id, with or without its date (`claude-opus-5-20260901`)."""
    name = model or ""
    head, _, date = name.rpartition("-")
    return READ.get(head if len(date) == 8 and date.isdigit() else name)


def units(usage: dict, read: float) -> float:
    """What a usage record costs, in uncached input tokens."""
    return (tokens(usage, "input_tokens")
            + read * tokens(usage, "cache_read_input_tokens")
            + write_price(usage) * tokens(usage, "cache_creation_input_tokens")
            + OUTPUT * tokens(usage, "output_tokens"))


def compacted_tokens(stream: pathlib.Path) -> int:
    """What a compaction had to read. It is paid for, and is in the reported
    cost, but no request in the stream shows it."""
    return sum(e.get("compact_metadata", {}).get("pre_tokens") or 0
               for e in read_jsonl(stream) if e.get("subtype") == "compact_boundary")


def cost(run: dict, reqs: list[dict], before: float = 0.0, compacted: int = 0) -> dict:
    """Measured and cold cost of a continuation; None where not reported.
    `before` is what the figure stood at when the session was resumed, and
    `compacted` how many tokens the first turn compacted."""
    totals = [m["total_cost_usd"] for m in run["marks"]]
    known = totals and all(isinstance(t, (int, float)) for t in totals)
    # The figure counts up over the process.
    usd = float(totals[-1]) - before if known else None
    cold = None
    read = read_price(reqs[0]["model"]) if reqs else None
    if usd is not None and read is not None:
        first = reqs[0]["usage"]
        spent = sum(units(m["usage"], read) for m in run["marks"]
                    if isinstance(m["usage"], dict))
        # What the conversation cost apart from the compaction, per unit.
        rest = totals[-1] - totals[0] if compacted else usd
        # The compaction reads the old conversation, and leaves the cache warm
        # for the request after it.
        cached = compacted or tokens(first, "cache_read_input_tokens")
        extra = cached * (write_price(first) - read)
        cold = usd + extra * rest / spent if spent else None
    return {"usd": usd, "cold_usd": cold}


def reread(reqs: list[dict]) -> int:
    """New input between the first request and the first edit: what the
    session read to find its way back."""
    total = 0
    for r in reqs[1:]:
        total += tokens(r["usage"], "input_tokens") \
            + tokens(r["usage"], "cache_creation_input_tokens")
        if r["edited"]:
            break
    return total


def context_size(reqs: list[dict]) -> int:
    u = reqs[-1]["usage"] if reqs else {}
    return sum(tokens(u, f) for f in ("input_tokens", "cache_read_input_tokens",
                                      "cache_creation_input_tokens"))


def look(task: tasks.Task, tree: pathlib.Path) -> dict:
    """The state of the tree, judged on a copy so that nothing is left in it."""
    with tempfile.TemporaryDirectory() as tmp:
        copy = pathlib.Path(tmp) / "tree"
        shutil.copytree(tree, copy, symlinks=True)
        return tasks.judge(task, copy)


# ------------------------------------------------------------- one replicate


def write_json(path: pathlib.Path, data) -> None:
    path.write_text(json.dumps(data, indent=2, default=str) + "\n",
                    encoding="utf-8")


def session_env(home: pathlib.Path, tree: pathlib.Path) -> dict:
    """What a terminal has, whatever this runner was started from: nothing of
    a Claude Code session around it but a login given explicitly."""
    keep = ("CLAUDE_CODE_OAUTH_TOKEN",)
    env = {k: v for k, v in os.environ.items()
           if k in keep or not (k.startswith("CLAUDE") or k == "AI_AGENT")}
    # The same python for the agent's tests as for the judge's.
    env["PATH"] = str(pathlib.Path(sys.executable).parent) + os.pathsep + env["PATH"]
    return {**env, "HANDTRUE_HOME": str(home), "CLAUDE_PROJECT_DIR": str(tree),
            "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1", "PYTHONDONTWRITEBYTECODE": "1"}


def transcripts(tree: pathlib.Path) -> pathlib.Path:
    """Where Claude Code files the sessions of `tree`."""
    base = pathlib.Path.home() / ".claude"
    return base / "projects" / re.sub(r"[^A-Za-z0-9]", "-", str(tree))


def replicate(out: pathlib.Path, name: str, **options) -> dict:
    """One old session and its continuations. The work happens in a temporary
    directory, so that no arm finds this repository above its own."""
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="continuation-") as work:
        work = pathlib.Path(work).resolve()
        try:
            with tempfile.TemporaryDirectory(prefix="v-") as own:
                return _replicate(out, work, pathlib.Path(own).resolve(),
                                  tasks.TASKS[name], **options)
        finally:
            ours = transcripts(work / "live" / "tree")
            if re.sub(r"[^A-Za-z0-9]", "-", work.name) in ours.name:
                shutil.rmtree(ours, ignore_errors=True)


def _replicate(out: pathlib.Path, work: pathlib.Path, own: pathlib.Path,
               task: tasks.Task, *,
               claude, handtrue, model, context: int, budget: float,
               timeout_s: float, seed: int) -> dict:
    # The same path for every arm: Claude Code files a session under the
    # directory it ran in. What is HandTrue's is elsewhere, where no arm looks.
    tree = work / "live" / "tree"
    config, home = own / "config" / ".claude", own / "home"
    for d in (config, home):
        d.mkdir(parents=True)
    commit = tasks.build(task, tree)
    logs = tasks.generate_logs(tree, context, f"{task.name}|{context}|{seed}")
    script = [t.format(**logs) for t in task.turns]
    exclude = tree / ".git" / "info" / "exclude"
    excluded = exclude.read_bytes()
    env = session_env(home, tree)
    setup = subprocess.run([str(handtrue), "enable"], cwd=str(tree),
                           env={**env, "CLAUDE_CONFIG_DIR": str(config)},
                           capture_output=True, text=True)
    if setup.returncode:
        raise SystemExit(f"handtrue enable failed:\n{setup.stdout}{setup.stderr}")
    # The hooks by path, and /pickup from a directory whose skills are read.
    ours = ["--settings", str(config / "settings.json"),
            "--add-dir", str(config.parent)]

    def session(name, args, turns, extra=None):
        done = drive(claude, args, tree, {**env, **(extra or {})},
                     out / f"{name}.jsonl", turns, model=model, budget=budget,
                     timeout_s=timeout_s)
        for m in done["marks"]:
            if re.search(r"(usage|session|weekly) limit|limit reached|hit your limit",
                         m["error"] or "", re.I):
                raise UsageLimit(m["error"])
        return done

    source = session("source", ours,
                     lambda n: script[n] if n < len(script) else None)
    # The reducer runs behind the last turn.
    subprocess.run([str(handtrue), "status"], cwd=str(tree), env=env,
                   capture_output=True)
    record = {"task": task.name, "seed": seed, "model": model, "source": source,
              "source_context_tokens": context_size(requests(out / "source.jsonl")),
              "arms": {}}
    why = "it ended early" if len(source["marks"]) < len(script) \
        else tasks.unfinished(task, tree, commit)
    if why:
        record["invalid"] = f"the old session did not leave the task as intended: {why}"
        write_json(out / "replicate.json", record)
        return record

    # The other arms find the tree as it is without HandTrue.
    saved = own / "saved"
    shutil.copytree(tree, saved, symlinks=True)
    shutil.rmtree(saved / ".handtrue", ignore_errors=True)
    (saved / ".git" / "info" / "exclude").write_bytes(excluded)
    go = tasks.CONTINUE
    # A copy of the old session is resumed, so that every arm that resumes it
    # finds it as it was left. HandTrue stays out of the arms that do not use it.
    old = ["--resume", source["session_id"], "--fork-session"]
    off = {"HANDTRUE_DISABLE": "1"}
    plans = {"pickup": (ours, [f"/pickup {go}"], None),
             "fresh": ([], [go], off),
             "reopen": (old, [go], off),
             "summary": (old, ["/compact", go], off)}
    for i, arm in enumerate(ARMS):
        if i:
            shutil.rmtree(tree)
            shutil.copytree(saved, tree, symlinks=True)
        args, turns, extra = plans[arm]

        def next_turn(n, turns=turns):
            if n < len(turns):
                return turns[n]
            if n - len(turns) >= NUDGES or look(task, tree)["finished"]:
                return None
            return NUDGE

        run = session(arm, args, next_turn, extra)
        stream = out / f"{arm}.jsonl"
        reqs = requests(stream)
        text = stream.read_text(encoding="utf-8", errors="replace")
        # A resumed process goes on from the old session's total (seen with
        # 2.1.358). One that starts at zero reports less than that.
        total = source["marks"][-1]["total_cost_usd"]
        first = run["marks"][0]["total_cost_usd"] if run["marks"] else None
        resumed = arm in ("reopen", "summary") and None not in (total, first)
        before = total if resumed and first >= total else 0.0
        record["arms"][arm] = {
            **run, **cost(run, reqs, before, compacted_tokens(stream)),
            **look(task, tree), "requests": len(reqs),
            "nudges": max(0, len(run["marks"]) - len(turns)),
            "reread_tokens": reread(reqs),
            "handoff_seen": "<HANDTRUE_PICKUP" in text,
            # The old conversation is on this disk. An arm that went looking
            # for it was not the arm it is meant to be.
            "read_transcripts": opened_transcripts(stream),
            "cost_before": before}
        write_json(out / "replicate.json", record)
    return record


def score(root: pathlib.Path) -> list[dict]:
    """The replicates of a finished run, their costs worked out again from the
    raw captures. Spends nothing."""
    rows = []
    for path in sorted(root.glob("*/replicate.json")):
        r = json.loads(path.read_text(encoding="utf-8"))
        for arm, a in r["arms"].items():
            stream = path.with_name(f"{arm}.jsonl")
            if stream.is_file():
                a.update(cost(a, requests(stream), a["cost_before"],
                              compacted_tokens(stream)))
        write_json(path, r)
        rows.append(r)
    return rows


def publish(root: pathlib.Path, rows: list[dict]) -> str:
    v = {**verdict(rows), "scored_with_sha256": scripts_sha256()}
    write_json(root / "verdict.json", v)
    text = report(rows, v)
    (root / "report.md").write_text(text, encoding="utf-8")
    return text


def scripts_sha256() -> str:
    return hashlib.sha256(b"".join((HERE / f).read_bytes()
                                   for f in ("run.py", "tasks.py"))).hexdigest()


def opened_transcripts(stream: pathlib.Path) -> bool:
    for e in read_jsonl(stream):
        message = e.get("message") if e.get("type") == "assistant" else None
        for block in (message or {}).get("content") or []:
            if isinstance(block, dict) and block.get("type") == "tool_use" \
                    and ".claude/projects" in json.dumps(block.get("input")):
                return True
    return False


# ------------------------------------------------------------------- verdict


def problem(r: dict) -> str | None:
    """Why a replicate cannot be compared, or None."""
    if r.get("invalid"):
        return r["invalid"]
    for arm in ARMS:
        a = r["arms"].get(arm)
        if a is None:
            return f"{arm} did not run"
        if a["cut_off"]:
            return f"{arm} was cut off in the middle of a turn"
        if any(m["is_error"] for m in a["marks"]):
            return f"{arm} ended in an error"
        if a["usd"] is None or a["cold_usd"] is None:
            return f"{arm} reported no cost"
        if a["read_transcripts"]:
            return f"{arm} read the old session's transcript"
        if a["handoff_seen"] != (arm == "pickup"):
            return f"{arm} received " + ("a" if a["handoff_seen"] else "no") + " handoff"
    return None


def verdict(rows: list[dict]) -> dict:
    """The plan's targets against what was measured. Losses are kept."""
    good = [r for r in rows if problem(r) is None]
    out = {"replicates": len(rows), "compared": len(good),
           "left_out": [{"task": r["task"], "seed": r["seed"],
                         "why": problem(r)} for r in rows if problem(r)],
           "targets": {}}
    if not good:
        out["result"] = "UNDECIDED"
        return out
    for basis in ("usd", "cold_usd"):
        for other in ARMS[1:]:
            out[f"saving_{basis}_against_{other}"] = [
                round(1 - r["arms"]["pickup"][basis] / r["arms"][other][basis], 4)
                if r["arms"][other][basis] else None for r in good]
    for what in ("finished", "correct"):
        out[what] = {a: sum(r["arms"][a][what] for r in good) for a in ARMS}
    out["reread_tokens"] = [r["arms"]["pickup"]["reread_tokens"] for r in good]
    savings = [s for s in out["saving_cold_usd_against_reopen"] if s is not None]
    out["targets"] = {
        "cold_cost_25_percent_below_reopen":
            bool(savings) and statistics.median(savings) >= TARGET_SAVING,
        "correct_no_less_often_than_reopen":
            out["correct"]["pickup"] >= out["correct"]["reopen"],
        "reread_under_60k":
            statistics.median(out["reread_tokens"]) < TARGET_REREAD,
    }
    out["result"] = ("UNDECIDED" if len(good) < MIN_REPLICATES else
                     "PASS" if all(out["targets"].values()) else "FAIL")
    return out


def report(rows: list[dict], v: dict) -> str:
    money = lambda x: "not reported" if x is None else f"${x:.2f}"  # noqa: E731
    yes = lambda x: "yes" if x else "no"  # noqa: E731
    lines = [f"# Continuation benchmark: {v['result']}", "",
             f"{v['compared']} of {v['replicates']} replicates compared. "
             f"Fewer than {MIN_REPLICATES} decide nothing.", "",
             "| Task | Seed | Old session | Arm | Cost | Cost, cache expired "
             "| Finished | Kept the rule | Correct | Re-read | Requests | Seconds |",
             "|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for r in rows:
        for arm in ARMS:
            a = r["arms"].get(arm)
            if a:
                lines.append(
                    f"| {r['task']} | {r['seed']} "
                    f"| {r['source_context_tokens'] // 1000}K | {arm} "
                    f"| {money(a['usd'])} | {money(a['cold_usd'])} "
                    f"| {yes(a['finished'])} | {yes(a['kept_the_rule'])} "
                    f"| {yes(a['correct'])} | {a['reread_tokens'] / 1000:.1f}K "
                    f"| {a['requests']} | {a['wall_seconds']:.0f} |")
    lines += ["", "## Targets", ""]
    lines += [f"- {'met' if ok else 'MISSED'}: {name.replace('_', ' ')}"
              for name, ok in v["targets"].items()] or ["- nothing to compare"]
    if v["left_out"]:
        lines += ["", "## Left out", ""]
        lines += [f"- {x['task']} seed {x['seed']}: {x['why']}"
                  for x in v["left_out"]]
    lines += ["", "\"Cost, cache expired\" is calculated: what the first request "
              "read from the cache, charged as written. claude-mem and "
              "super-token-saver are not measured here.", ""]
    return "\n".join(lines)


# ----------------------------------------------------------------------- cli


def find_claude(explicit: str | None) -> pathlib.Path | None:
    if explicit:
        return pathlib.Path(explicit).resolve()
    if found := shutil.which("claude"):
        return pathlib.Path(found)
    name = "claude.exe" if os.name == "nt" else "claude"
    inside = pathlib.Path.home().glob(
        f".vscode/extensions/anthropic.claude-code-*/resources/native-binary/{name}")
    # The version is the third part of the folder's name.
    def version(p: pathlib.Path):
        text = p.parents[2].name.removeprefix("anthropic.claude-code-")
        return [int(n) for n in text.split("-")[0].split(".") if n.isdigit()]
    return max(inside, key=version, default=None)


def readiness(claude, handtrue) -> list[str]:
    """What stands in the way of a live run. Asks no model anything."""
    out = []
    if claude is None or not claude.is_file():
        out.append("no Claude Code binary: pass --claude")
    elif not any(os.environ.get(k) for k in ("CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY")):
        status = subprocess.run([str(claude), "auth", "status"],
                                capture_output=True, text=True)
        if '"loggedIn": true' not in status.stdout:
            out.append("Claude Code is not logged in: run `claude`")
    if not handtrue.is_file():
        out.append(f"no {handtrue}: cargo build --release")
    if subprocess.run([sys.executable, "-m", "pytest", "--version"],
                      capture_output=True).returncode:
        out.append(f"{sys.executable} has no pytest, which scores the runs")
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true",
                      help="say what a live run needs; spends nothing")
    mode.add_argument("--live", action="store_true")
    mode.add_argument("--score", type=pathlib.Path, metavar="RESULTS",
                      help="work out a finished run again; spends nothing")
    ap.add_argument("--results", type=pathlib.Path,
                    help="a run that stopped goes on where it stopped")
    ap.add_argument("--replicates", type=int, default=3, help="for each task")
    ap.add_argument("--task", action="append", choices=list(tasks.TASKS))
    ap.add_argument("--model", default="sonnet")
    ap.add_argument("--context", type=int, default=160_000,
                    help="tokens of logs in the tree for the old session to read")
    ap.add_argument("--budget", type=float, default=10.0,
                    help="most one session may spend, in US dollars")
    ap.add_argument("--timeout", type=float, default=45 * 60,
                    help="most one session may take, in seconds")
    ap.add_argument("--parallel", type=int, default=1,
                    help="replicates at the same time; the arms of one never are")
    ap.add_argument("--claude")
    ap.add_argument("--handtrue", type=pathlib.Path, default=REPO_ROOT / "target"
                    / "release" / ("handtrue.exe" if os.name == "nt" else "handtrue"))
    args = ap.parse_args()
    if args.score:
        print(publish(args.score, score(args.score)))
        return 0
    claude, handtrue = find_claude(args.claude), args.handtrue.resolve()
    plan = [(n, seed) for seed in range(args.replicates)
            for n in args.task or list(tasks.TASKS)[:1]]
    missing = readiness(claude, handtrue)
    sessions = len(plan) * (1 + len(ARMS))
    print(f"claude: {claude}\nhandtrue:  {handtrue}\n{sessions} sessions, at most "
          f"${sessions * args.budget:.0f} in all")
    for m in missing:
        print(f"  needs: {m}")
    if args.check:
        print("ready" if not missing else "not ready")
        return 1 if missing else 0
    if os.environ.get(LIVE_ENV) != "1":
        raise SystemExit(f"--live also needs {LIVE_ENV}=1: it uses up a plan's "
                         "allowance or costs money")
    if missing or args.results is None:
        raise SystemExit("not ready" if missing else "--results is required")
    root = args.results.resolve()
    root.mkdir(parents=True, exist_ok=True)
    git = lambda *a: tasks.run(["git", *a], REPO_ROOT).stdout.strip()  # noqa: E731
    now = {"scripts_sha256": scripts_sha256(),
           "handtrue_sha256": hashlib.sha256(handtrue.read_bytes()).hexdigest(),
           "claude_version": tasks.run([claude, "--version"], REPO_ROOT).stdout.strip(),
           "commit": git("rev-parse", "HEAD"), "plan": plan, "model": args.model,
           "context": args.context, "budget": args.budget, "arms": ARMS}
    now = json.loads(json.dumps(now))
    run_file = root / "run.json"
    if run_file.exists():
        then = json.loads(run_file.read_text(encoding="utf-8"))
        moved = [k for k in now if k not in ("plan", "commit") and then.get(k) != now[k]]
        if moved:
            raise SystemExit(f"{root} was started with another {', '.join(moved)}; "
                             "use a new directory")
    else:
        started = datetime.datetime.now(datetime.timezone.utc).isoformat()
        write_json(run_file, {"started": started, **now})

    def one(item):
        name, seed = item
        out = root / f"{name}-{seed}"
        done = out / "replicate.json"
        if done.exists():
            r = json.loads(done.read_text(encoding="utf-8"))
            if set(r["arms"]) == set(ARMS) or r.get("invalid"):
                return r
        return replicate(out, name, claude=claude, handtrue=handtrue, model=args.model,
                         context=args.context, budget=args.budget,
                         timeout_s=args.timeout, seed=seed)

    rows, stopped = [], None
    with concurrent.futures.ThreadPoolExecutor(max(1, args.parallel)) as pool:
        jobs = [pool.submit(one, item) for item in plan]
        for job in jobs:
            try:
                rows.append(job.result())
            except UsageLimit as e:
                stopped = str(e)
                for j in jobs:
                    j.cancel()
            except concurrent.futures.CancelledError:
                pass
    print(publish(root, rows))
    if stopped:
        print(f"Stopped: {stopped}\nRun the same command again to go on.")
    return 0 if not stopped else 3


if __name__ == "__main__":
    raise SystemExit(main())
