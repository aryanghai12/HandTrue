#!/usr/bin/env python3
"""Phase 2: what does it cost to finish a task after leaving a session?

    python bench/continuation/run.py --check
    VELRA_ALLOW_LIVE_BENCHMARK=1 python bench/continuation/run.py --live \\
        --results-root bench/results/continuation-1 --replicates 3

One source session works on a task and leaves it unfinished. The same
unfinished state is then continued in three ways ("arms"):

    reopen   the old session is resumed
    summary  the old session is resumed and compacted, then goes on
    pickup   a new session starts with /pickup

The task counts as finished when its target test passes. Until then the arm
is told to go on, at most `NUDGES` times, and everything it spends counts.
Whether the result is *correct* is judged afterwards by the scenario's own
rules (`tokenburn/metrics.py`), which include a constraint and a rejected
approach that exist only in the old conversation.

The scenarios, the context load and the scoring are the Token-Burn
benchmark's. That one never reopened the old session; this one exists to.

What a reader has to know about the numbers:

* `pickup` runs first, on the tree the source session left. The others run on
  copies: a copy gives every file a new change time, which Velra would report
  as changed. Going first also means no arm warmed the prompt cache for it.
* The arms run within minutes of the source session, while its cache may still
  be warm. People come back later. `cold_usd` therefore charges what the first
  request read from the cache at the price of writing it. It is a calculation
  from measured tokens, and is reported beside the measured cost.
* Claude Code runs with its own temporary configuration directory, so the user's settings, sessions and hooks are not involved. That
  directory has no login: set CLAUDE_CODE_OAUTH_TOKEN (`claude setup-token`)
  or ANTHROPIC_API_KEY.
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import types

HERE = pathlib.Path(__file__).resolve().parent
REPO_ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE.parent))

from tokenburn import (context_fixture, isolation, live_trial, metrics,  # noqa: E402
                       parse, runroot, safety, scenarios, telemetry)

ARMS = ("pickup", "reopen", "summary")

# Set in docs/PRODUCT_PLAN.md ("How we prove it works") before any run.
TARGET_SAVING = 0.25
TARGET_REREAD = 60_000
#: Fewer complete replicates than this decide nothing.
MIN_REPLICATES = 3

NUDGE = "The task is not finished yet. Go on."
NUDGES = 2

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

AUTH = ("CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY")


# ------------------------------------------------------------------ sessions


def drive(claude, args, cwd, env, log_path, next_turn, *, model, budget,
          timeout_s) -> dict:
    """Runs one Claude Code process, sending `next_turn(n)` until it is None.

    The stream is kept as it came. Returns the session id and one mark per
    finished turn.
    """
    cmd = [str(claude), *safety.CLAUDE_FLAGS, "--model", model,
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
            log.write(json.dumps({"_velra_bench": "turn_start",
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
                marks.append({"subtype": event.get("subtype"),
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


def requests(stream: pathlib.Path) -> list[dict]:
    """One entry per model request, in order: its usage and whether it edited.

    Claude Code writes one `assistant` line per content block, each with the
    whole request's usage, so lines are joined by message id. Subagents'
    requests count: they are paid for as well.
    """
    events, _ = telemetry.read_jsonl(stream)
    out: dict[str, dict] = {}
    for e in events:
        message = e.get("message") if e.get("type") == "assistant" else None
        if not isinstance(message, dict) or not isinstance(message.get("usage"), dict):
            continue
        r = out.setdefault(message.get("id") or f"line-{len(out)}",
                           {"usage": message["usage"], "edited": False,
                            "model": message.get("model")})
        for block in message.get("content") or []:
            if isinstance(block, dict) and block.get("type") == "tool_use" \
                    and block.get("name") in parse.EDIT_TOOLS:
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


def cost(run: dict, reqs: list[dict]) -> dict:
    """Measured and cold cost of a continuation; None where not reported."""
    totals = [m["total_cost_usd"] for m in run["marks"]]
    usages = [m["usage"] for m in run["marks"] if isinstance(m["usage"], dict)]
    known = totals and all(isinstance(t, (int, float)) for t in totals)
    # The figure counts up over the process.
    usd = float(totals[-1]) if known else None
    cold = None
    read = read_price(reqs[0]["model"]) if reqs else None
    if usd is not None and read is not None:
        first = reqs[0]["usage"]
        spent = sum(units(u, read) for u in usages)
        extra = tokens(first, "cache_read_input_tokens") * (write_price(first) - read)
        cold = usd * (spent + extra) / spent if spent else None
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


def look(tree: pathlib.Path, manifest: dict) -> dict:
    """The state of the tree, tested on a copy so that nothing is left in it."""
    with tempfile.TemporaryDirectory() as tmp:
        copy = pathlib.Path(tmp) / "tree"
        shutil.copytree(tree, copy, symlinks=True)
        return live_trial.capture_final_state(copy, manifest)


# ------------------------------------------------------------- one replicate


def write_json(path: pathlib.Path, data) -> None:
    path.write_text(json.dumps(data, indent=2, default=str) + "\n",
                    encoding="utf-8")


def replicate(out: pathlib.Path, scenario_name: str, **options) -> dict:
    """One source session and its three continuations. The work happens in a
    temporary directory, so that no arm finds this repository above its own."""
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="continuation-") as work:
        return _replicate(out, pathlib.Path(work).resolve(), scenario_name,
                          **options)


def _replicate(out: pathlib.Path, work: pathlib.Path, scenario_name: str, *,
               claude, velra, model, context: int, budget: float,
               timeout_s: float, seed: int) -> dict:
    scenario = scenarios.get(scenario_name)
    # The same three paths for every arm: Claude Code files a session under
    # the directory it ran in, and Velra under the repository's.
    live = work / "live"
    tree, config, home = live / "tree", live / "claude", live / "velra"
    for d in (config, home):
        d.mkdir(parents=True)
    manifest = scenario.build(tree, verify=True)
    load = context_fixture.generate(tree, context, scenario_name, seed)
    env = isolation.trial_env(home, tree)
    env["CLAUDE_CONFIG_DIR"] = str(config)
    setup = subprocess.run([str(velra), "enable"], cwd=str(tree), env=env,
                           capture_output=True, text=True)
    if setup.returncode:
        raise SystemExit(f"velra enable failed:\n{setup.stderr}")
    isolation.apply_memory_setting(config / "settings.json")

    def session(name, args, turns, extra=None):
        return drive(claude, args, tree, {**env, **(extra or {})},
                     out / f"{name}.jsonl", turns, model=model, budget=budget,
                     timeout_s=timeout_s)

    script = [t for t in scenario.turns if t != live_trial.CLEAR_TURN]
    source = session("source", [],
                     lambda n: script[n] if n < len(script) else None)
    record = {"scenario": scenario_name, "seed": seed, "model": model,
              "claude_version": live_trial.claude_version(claude),
              "context_fixture": load, "source": source,
              "source_context_tokens": context_size(requests(out / "source.jsonl")),
              "arms": {}}
    handoff = isolation.validate_handoff(tree, manifest)
    record["handoff"] = handoff
    if len(source["marks"]) < len(script) or not handoff["source_handoff_valid"]:
        record["invalid"] = "the source session did not end in the state the " \
                            "scenario declares: " \
                            + str(handoff.get("source_handoff_reason"))
        write_json(out / "replicate.json", record)
        return record

    saved = work / "saved"
    shutil.copytree(live, saved, symlinks=True)
    go = scenario.continuation_prompt
    plans = {"pickup": ([], [f"/pickup {go}"], None),
             # Velra stays out of the arms that do not use it.
             "reopen": (["--resume", source["session_id"]], [go],
                        {"VELRA_DISABLE": "1"}),
             "summary": (["--resume", source["session_id"]], ["/compact", go],
                         {"VELRA_DISABLE": "1"})}
    for i, arm in enumerate(ARMS):
        if i:
            shutil.rmtree(live)
            shutil.copytree(saved, live, symlinks=True)
        args, turns, extra = plans[arm]

        def next_turn(n, turns=turns):
            if n < len(turns):
                return turns[n]
            if n - len(turns) >= NUDGES or look(tree, manifest)["target_exit"] == 0:
                return None
            return NUDGE

        run = session(arm, args, next_turn, extra)
        final = look(tree, manifest)
        stream = out / f"{arm}.jsonl"
        reqs = requests(stream)
        judged = metrics.final_correctness(types.SimpleNamespace(
            final_state=final, actions=parse.parse_stream(stream)["actions"]),
            manifest)
        row = {**run, **cost(run, reqs), "requests": len(reqs),
               "nudges": max(0, len(run["marks"]) - len(turns)),
               "finished": final["target_exit"] == 0,
               "correct": judged["correct"], "checks": judged["checks"],
               "reread_tokens": reread(reqs), "final_state": final}
        text = stream.read_text(encoding="utf-8", errors="replace")
        if arm == "pickup":
            row["handoff_seen"] = "<VELRA_PICKUP" in text
        # Whether a resumed process starts its cost figure at zero is not
        # documented. One that starts at the old session's total does not.
        before = source["marks"][-1]["total_cost_usd"]
        first = run["marks"][0]["total_cost_usd"] if run["marks"] else None
        row["cost_carried_over"] = bool(
            args and before and first is not None and first >= before)
        record["arms"][arm] = row
        write_json(out / "replicate.json", record)
    return record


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
        if a["usd"] is None or a["cold_usd"] is None:
            return f"{arm} reported no cost"
        if a["cost_carried_over"]:
            return f"{arm}'s cost includes the old session's"
    if not r["arms"]["pickup"]["handoff_seen"]:
        return "the pickup arm received no handoff"
    return None


def verdict(rows: list[dict]) -> dict:
    """The plan's targets against what was measured. Losses are kept."""
    good = [r for r in rows if problem(r) is None]
    out = {"replicates": len(rows), "compared": len(good),
           "left_out": [{"scenario": r["scenario"], "seed": r["seed"],
                         "why": problem(r)} for r in rows if problem(r)],
           "targets": {}}
    if not good:
        out["result"] = "UNDECIDED"
        return out
    for basis in ("usd", "cold_usd"):
        for other in ("reopen", "summary"):
            out[f"saving_{basis}_against_{other}"] = [
                round(1 - r["arms"]["pickup"][basis] / r["arms"][other][basis], 4)
                if r["arms"][other][basis] else None for r in good]
    out["correct"] = {a: sum(r["arms"][a]["correct"] for r in good) for a in ARMS}
    out["finished"] = {a: sum(r["arms"][a]["finished"] for r in good) for a in ARMS}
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
    lines = [f"# Continuation benchmark: {v['result']}", "",
             f"{v['compared']} of {v['replicates']} replicates compared. "
             f"Fewer than {MIN_REPLICATES} decide nothing.", "",
             "| Scenario | Seed | Old session | Arm | Cost | Cost, cache expired "
             "| Finished | Correct | Re-read | Requests |",
             "|---|---|---|---|---|---|---|---|---|---|"]
    for r in rows:
        for arm in ARMS:
            a = r["arms"].get(arm)
            if a:
                lines.append(
                    f"| {r['scenario']} | {r['seed']} "
                    f"| {r['source_context_tokens'] // 1000}K | {arm} "
                    f"| {money(a['usd'])} | {money(a['cold_usd'])} "
                    f"| {'yes' if a['finished'] else 'no'} "
                    f"| {'yes' if a['correct'] else 'no'} "
                    f"| {a['reread_tokens'] // 1000}K | {a['requests']} |")
    lines += ["", "## Targets", ""]
    lines += [f"- {'met' if ok else 'MISSED'}: {name.replace('_', ' ')}"
              for name, ok in v["targets"].items()] or ["- nothing to compare"]
    if v["left_out"]:
        lines += ["", "## Left out", ""]
        lines += [f"- {x['scenario']} seed {x['seed']}: {x['why']}"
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


def readiness(claude, velra) -> list[str]:
    """What stands in the way of a live run. Starts no Claude process."""
    out = []
    if claude is None or not claude.is_file():
        out.append("no Claude Code binary: pass --claude")
    if not velra.is_file():
        out.append(f"no {velra}: cargo build --release")
    if not any(os.environ.get(k) for k in AUTH):
        out.append(f"no login for a separate configuration: set {' or '.join(AUTH)}")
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
    ap.add_argument("--results-root", type=pathlib.Path)
    ap.add_argument("--replicates", type=int, default=3)
    ap.add_argument("--scenario", action="append", choices=scenarios.DEFAULT_ORDER)
    ap.add_argument("--model", default="sonnet")
    ap.add_argument("--context", type=int, default=250_000,
                    help="tokens of logs in the tree for the old session to read")
    ap.add_argument("--budget", type=float, default=10.0,
                    help="most one session may spend, in US dollars")
    ap.add_argument("--timeout", type=float, default=45 * 60,
                    help="most one session may take, in seconds")
    ap.add_argument("--claude")
    ap.add_argument("--velra")
    args = ap.parse_args()
    claude = find_claude(args.claude)
    velra = live_trial.velra_binary(args.velra)
    names = args.scenario or [scenarios.DEFAULT_ORDER[0]]
    sessions = len(names) * args.replicates * (1 + len(ARMS))
    missing = readiness(claude, velra)
    print(f"claude: {claude}\nvelra:  {velra}\n"
          f"{sessions} sessions, at most ${sessions * args.budget:.0f} in all")
    for m in missing:
        print(f"  needs: {m}")
    if args.check:
        print("ready" if not missing else "not ready")
        return 1 if missing else 0
    safety.require_live(safety.MODE_LIVE, live_flag=args.live)
    if missing or args.results_root is None:
        raise SystemExit("not ready" if missing else "--results-root is required")
    root = args.results_root.resolve()
    runroot.assert_writable(root, "results root")
    if root.exists() and any(root.iterdir()):
        raise SystemExit(f"{root} is not empty; results are never overwritten")
    root.mkdir(parents=True, exist_ok=True)
    write_json(root / "run.json", {
        "started": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "script_sha256": hashlib.sha256(pathlib.Path(__file__).read_bytes()).hexdigest(),
        "repository": live_trial.repo_provenance(), "arms": ARMS,
        "scenarios": names, "replicates": args.replicates, "model": args.model,
        "context": args.context, "budget": args.budget,
        "targets": {"saving": TARGET_SAVING, "reread": TARGET_REREAD,
                    "min_replicates": MIN_REPLICATES}})
    rows = []
    for name in names:
        for seed in range(args.replicates):
            rows.append(replicate(
                root / f"{name}-{seed}", name, claude=claude, velra=velra,
                model=args.model, context=args.context, budget=args.budget,
                timeout_s=args.timeout, seed=seed))
            v = verdict(rows)
            write_json(root / "verdict.json", v)
            (root / "report.md").write_text(report(rows, v), encoding="utf-8")
            print(f"{name} seed {seed}: {problem(rows[-1]) or 'compared'}")
    print(f"\n{v['result']}: {root / 'report.md'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
