"""The Phase 2 benchmark, end to end with a stand-in for Claude Code."""

import importlib.util
import json
import os
import pathlib
import stat
import sys

import pytest

BENCH = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH))

from tokenburn import live_trial, safety, scenarios  # noqa: E402

# By path: `tokenburn/run.py` is a `run` too.
_spec = importlib.util.spec_from_file_location(
    "continuation_run", BENCH / "continuation" / "run.py")
bench = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(bench)

A = "A_cold_continuation"

FAKE_CLAUDE = '''#!{python}
import json, os, pathlib, subprocess, sys, time
if "--version" in sys.argv:
    print("0.0.0 (fake)"); sys.exit()
resumed = "--resume" in sys.argv
mode = os.environ.get("FAKE_MODE", "")
total = float(os.environ.get("FAKE_START", "0")) if resumed else 0.0
sid = "s1" if resumed or mode != "hooks" else os.urandom(8).hex()
say = lambda **e: print(json.dumps(dict(e, session_id=sid)), flush=True)
def hooks(event, **payload):
    """What Claude Code does with the hooks in its settings."""
    settings = pathlib.Path(os.environ["CLAUDE_CONFIG_DIR"], "settings.json")
    for group in json.loads(settings.read_text()).get("hooks", {{}}).get(event, []):
        for h in group["hooks"]:
            done = subprocess.run([h["command"], *h["args"]], text=True, capture_output=True,
                input=json.dumps(dict(payload, hook_event_name=event, session_id=sid,
                    transcript_path=os.path.join(os.getcwd(), "none.jsonl"), cwd=os.getcwd())))
            say(type="system", subtype="hook_response", output=done.stdout, exit_code=done.returncode)
if mode == "hooks":
    hooks("SessionStart", source="resume" if resumed else "startup")
for n, line in enumerate(sys.stdin):
    text = json.loads(line)["message"]["content"][0]["text"]
    if mode == "hang" and "not finished" in text:
        time.sleep(60)
    if mode == "hooks":
        hooks("UserPromptSubmit", prompt=text)
    work = resumed or text.startswith("/pickup") or "not finished" in text
    if text.startswith("/pickup") and mode not in ("no-handoff", "hooks"):
        say(type="system", subtype="hook_response", output="<VELRA_PICKUP v=1>")
    first = {{"input_tokens": 10, "cache_read_input_tokens": 200000 if resumed else 10000,
             "cache_creation_input_tokens": 1000, "output_tokens": 1}}
    then = dict(first, cache_creation_input_tokens=5000)
    # One request, two content blocks, two lines.
    for block in ({{"type": "text", "text": "hm"}},
                  {{"type": "tool_use", "name": "Read", "input": {{"file_path": "a"}}}}):
        say(type="assistant", message={{"id": f"m{{n}}a", "model": "claude-sonnet-5-6", "usage": first, "content": [block]}})
    edits = work and text != "/compact" and not (mode in ("slow", "hang") and "not finished" not in text)
    if edits:
        pathlib.Path("src/payments/retry.py").write_text({fixed!r})
        say(type="assistant", message={{"id": f"m{{n}}b", "model": "claude-sonnet-5-6", "usage": then, "content": [
            {{"type": "tool_use", "name": "Edit", "input": {{"file_path": "src/payments/retry.py"}}}}]}})
    if mode == "hooks":
        hooks("Stop", stop_hook_active=False)
    total += 1.0 if resumed else 0.25
    say(type="result", subtype="success", is_error=False, total_cost_usd=total,
        usage=dict(first, output_tokens=500))
'''


def script(path, text):
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


@pytest.fixture
def go(tmp_path, monkeypatch):
    if os.name == "nt":
        pytest.skip("the stand-ins are scripts with a #! line")
    claude = script(tmp_path / "claude", FAKE_CLAUDE.format(
        python=sys.executable, fixed=scenarios.RETRY_FIXED))
    velra = script(tmp_path / "velra", "#!/bin/sh\nexit 0\n")

    def run(name="r", velra=velra, timeout_s=60, **env):
        for k, v in env.items():
            monkeypatch.setenv(k, v)
        return bench.replicate(tmp_path / name, A, claude=claude, velra=velra,
                               model="m", context=2_000, budget=1.0,
                               timeout_s=timeout_s, seed=0)
    return run


def test_three_ways_to_finish_one_task(go, tmp_path):
    r = go()
    assert bench.problem(r) is None, r
    assert r["source_context_tokens"] == 11_010
    arms = r["arms"]
    assert all(a["finished"] and a["correct"] for a in arms.values()), arms
    assert [arms[a]["nudges"] for a in bench.ARMS] == [0, 0, 0]
    # Every turn of an arm is paid for, the compaction too.
    assert (arms["pickup"]["usd"], arms["reopen"]["usd"], arms["summary"]["usd"]) \
        == (0.25, 1.0, 2.0)
    assert arms["pickup"]["requests"] == 2
    assert arms["pickup"]["reread_tokens"] == 5_010
    # A large old session costs most when its cache is gone.
    assert arms["reopen"]["cold_usd"] > 5 * arms["pickup"]["cold_usd"]
    v = bench.verdict([r])
    assert v["result"] == "UNDECIDED" and all(v["targets"].values())
    v = bench.verdict([r] * 3)
    assert v["result"] == "PASS"
    text = bench.report([r] * 3, v)
    assert "| pickup | $0.25 |" in text and "not measured here" in text
    assert sorted(p.suffix for p in (tmp_path / "r").iterdir()) \
        == [".json"] + [".jsonl"] * 4 + [".stderr"] * 4
    json.loads((tmp_path / "r/replicate.json").read_text())


def test_an_unfinished_arm_goes_on_and_pays_for_it(go):
    arms = go(FAKE_MODE="slow")["arms"]
    assert arms["pickup"]["nudges"] == 1 and arms["pickup"]["finished"]
    assert arms["pickup"]["usd"] == 0.5


def test_an_arm_cut_off_in_a_turn_is_not_compared(go):
    # Its last known cost leaves out the turn it was stopped in.
    r = go(FAKE_MODE="hang", timeout_s=5)
    assert r["arms"]["pickup"]["usd"] == 0.25
    assert "cut off" in bench.problem(r)


def test_the_real_binary_hands_over_and_stays_out_of_the_other_arms(go, tmp_path):
    velra = live_trial.velra_binary(None)
    if not velra.is_file():
        pytest.skip("cargo build --release")
    r = go(velra=velra, FAKE_MODE="hooks")
    assert bench.problem(r) is None, r
    said = {arm: [e["output"] for e in map(json.loads, (tmp_path / "r" / f"{arm}.jsonl")
                                         .read_text().splitlines())
                  if e.get("subtype") == "hook_response"] for arm in bench.ARMS}
    goal = scenarios.get(A).turns[0].strip().splitlines()[0][:40]
    assert goal in "".join(said["pickup"]), said["pickup"]
    for arm in ("reopen", "summary"):
        assert said[arm] and not "".join(said[arm]).strip(), said[arm]


def test_what_cannot_be_compared_is_left_out_and_said(go):
    r = go(FAKE_MODE="no-handoff")
    assert "no handoff" in bench.problem(r)
    r = go("s", FAKE_MODE="", FAKE_START="50")
    assert "includes the old session" in bench.problem(r)
    v = bench.verdict([r])
    assert (v["result"], v["compared"], len(v["left_out"])) == ("UNDECIDED", 0, 1)
    assert "nothing to compare" in bench.report([r], v)


def test_the_cold_cost_follows_the_models_own_prices():
    usage = {"input_tokens": 0, "cache_read_input_tokens": 100_000,
             "cache_creation_input_tokens": 0, "output_tokens": 0}
    mark = {"marks": [{"total_cost_usd": 1.0, "usage": usage}]}
    cold = lambda model, u=usage: bench.cost(  # noqa: E731
        mark, [{"usage": u, "model": model}])["cold_usd"]
    assert cold("claude-sonnet-5-6") == pytest.approx(1.25 / 0.05)
    assert cold("claude-opus-5-20260901") == pytest.approx(1.25 / 0.1)
    hour = dict(usage, cache_creation={"ephemeral_1h_input_tokens": 9})
    assert cold("claude-sonnet-5-6", hour) == pytest.approx(2.0 / 0.05)
    # Not guessed.
    assert cold("claude-haiku-5-5") is None and cold(None) is None


def rows(pickup, reopen, *, correct=True, read=1_000):
    arm = lambda usd, ok: {"usd": usd, "cold_usd": usd, "finished": True,  # noqa: E731
                           "correct": ok, "reread_tokens": read, "requests": 1,
                           "cost_carried_over": False, "cut_off": False, "handoff_seen": True}
    return [{"scenario": A, "seed": i, "source_context_tokens": 1, "arms": {
        "pickup": arm(pickup, correct), "reopen": arm(reopen, True),
        "summary": arm(reopen, True)}} for i in range(3)]


def test_a_missed_target_is_a_failure():
    assert bench.verdict(rows(0.7, 1.0))["result"] == "PASS"
    for bad in (rows(0.8, 1.0), rows(1.5, 1.0), rows(0.1, 1.0, correct=False),
                rows(0.1, 1.0, read=60_000)):
        v = bench.verdict(bad)
        assert v["result"] == "FAIL"
        assert "MISSED" in bench.report(bad, v)


def test_nothing_starts_without_both_consents(monkeypatch, tmp_path):
    monkeypatch.delenv(safety.LIVE_ENV, raising=False)
    monkeypatch.setattr(sys, "argv", ["run.py", "--live", "--results-root",
                                      str(tmp_path / "x")])
    with pytest.raises(safety.LiveExecutionRefused):
        bench.main()
    assert not (tmp_path / "x").exists()
