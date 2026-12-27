"""The Phase 2 benchmark, end to end with a stand-in for Claude Code."""

import json
import os
import pathlib
import stat
import sys

import pytest

BENCH = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(BENCH / "continuation"))

import run as bench  # noqa: E402
import tasks  # noqa: E402

A = "retry"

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
    settings = pathlib.Path(sys.argv[sys.argv.index("--settings") + 1])
    for group in json.loads(settings.read_text()).get("hooks", {{}}).get(event, []):
        for h in group["hooks"]:
            done = subprocess.run([h["command"], *h["args"]], text=True, capture_output=True,
                input=json.dumps(dict(payload, hook_event_name=event, session_id=sid,
                    transcript_path=os.path.join(os.getcwd(), "none.jsonl"), cwd=os.getcwd())))
            say(type="system", subtype="hook_response", output=done.stdout, exit_code=done.returncode)
if os.environ.get("FAKE_LOOK"):
    pathlib.Path(os.environ["FAKE_LOOK"], str(time.time_ns())).write_text(" ".join(os.listdir()))
    if "--settings" in sys.argv:
        os.makedirs(".handtrue", exist_ok=True)
if mode == "hooks" and "--settings" in sys.argv:
    hooks("SessionStart", source="resume" if resumed else "startup")
for n, line in enumerate(sys.stdin):
    text = json.loads(line)["message"]["content"][0]["text"]
    if mode == "hang" and "not finished" in text:
        time.sleep(60)
    if mode == "hooks" and "--settings" in sys.argv:
        hooks("UserPromptSubmit", prompt=text)
    work = resumed or text.startswith("/pickup") or "not finished" in text or text == {go!r}
    if text.startswith("/pickup") and mode not in ("no-handoff", "hooks"):
        say(type="system", subtype="hook_response", output="<HANDTRUE_PICKUP v=1>")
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
    if mode == "hooks" and "--settings" in sys.argv:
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
        python=sys.executable, go=tasks.CONTINUE, fixed=tasks.RETRY_FIXED))
    handtrue = script(tmp_path / "handtrue", "#!/bin/sh\nexit 0\n")

    def run(name="r", handtrue=handtrue, timeout_s=60, **env):
        for k, v in env.items():
            monkeypatch.setenv(k, v)
        monkeypatch.setenv("HOME", str(tmp_path / "home"))
        return bench.replicate(tmp_path / name, A, claude=claude, handtrue=handtrue,
                               model="m", context=2_000, budget=1.0,
                               timeout_s=timeout_s, seed=0)
    return run


def test_three_ways_to_finish_one_task(go, tmp_path):
    r = go()
    assert bench.problem(r) is None, r
    assert r["source_context_tokens"] == 11_010
    arms = r["arms"]
    assert all(a["finished"] and a["correct"] for a in arms.values()), arms
    assert [arms[a]["nudges"] for a in bench.ARMS] == [0, 0, 0, 0]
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
        == [".json"] + [".jsonl"] * 5 + [".stderr"] * 5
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
    handtrue = BENCH.parent / "target" / "release" / "handtrue"
    if not handtrue.is_file():
        pytest.skip("cargo build --release")
    r = go(handtrue=handtrue, FAKE_MODE="hooks")
    assert bench.problem(r) is None, r
    said = {arm: [e["output"] for e in map(json.loads, (tmp_path / "r" / f"{arm}.jsonl")
                                         .read_text().splitlines())
                  if e.get("subtype") == "hook_response"] for arm in bench.ARMS}
    goal = tasks.TASKS[A].turns[0].strip().splitlines()[0][:40]
    assert goal in "".join(said["pickup"]), said["pickup"]
    for arm in ("fresh", "reopen", "summary"):
        assert not "".join(said[arm]).strip(), said[arm]


def test_what_cannot_be_compared_is_left_out_and_said(go):
    r = go(FAKE_MODE="no-handoff")
    assert "no handoff" in bench.problem(r)
    v = bench.verdict([r])
    assert (v["result"], v["compared"], len(v["left_out"])) == ("UNDECIDED", 0, 1)
    assert "nothing to compare" in bench.report([r], v)


def test_a_resumed_session_pays_only_for_what_it_adds(go):
    # The old session cost 17 turns of 0.25.
    r = go(FAKE_START="4.25")
    assert bench.problem(r) is None, r
    assert r["arms"]["reopen"]["usd"] == 1.0
    assert r["arms"]["summary"]["usd"] == 2.0


def test_only_the_pickup_arm_can_see_handtrue(go, tmp_path):
    seen = tmp_path / "seen"
    seen.mkdir()
    go(FAKE_LOOK=str(seen))
    looks = [".handtrue" in p.read_text().split() for p in sorted(seen.iterdir())]
    # The old session, then the arms in order.
    assert looks == [False, True, False, False, False]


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


def test_a_compaction_is_charged_for_what_it_read():
    usage = {"input_tokens": 0, "cache_read_input_tokens": 10_000,
             "cache_creation_input_tokens": 0, "output_tokens": 0}
    none = dict(usage, cache_read_input_tokens=0)
    # The first turn is the compaction: a cost, and no tokens.
    run = {"marks": [{"total_cost_usd": 1.2, "usage": none},
                     {"total_cost_usd": 1.3, "usage": usage}]}
    got = bench.cost(run, [{"usage": usage, "model": "claude-sonnet-5-6"}],
                     before=1.0, compacted=100_000)
    assert got["usd"] == pytest.approx(0.3)
    per_unit = 0.1 / (10_000 * 0.05)
    assert got["cold_usd"] == pytest.approx(0.3 + 100_000 * (1.25 - 0.05) * per_unit)


def test_a_finished_run_can_be_scored_again(go, tmp_path):
    go()
    path = tmp_path / "r" / "replicate.json"
    r = json.loads(path.read_text())
    want = r["arms"]["pickup"]["cold_usd"]
    r["arms"]["pickup"]["cold_usd"] = 99
    path.write_text(json.dumps(r))
    again = bench.score(tmp_path)
    assert again[0]["arms"]["pickup"]["cold_usd"] == pytest.approx(want)
    assert "UNDECIDED" in bench.publish(tmp_path, again)


def rows(pickup, reopen, *, correct=True, read=1_000):
    def arm(name, usd, ok):
        return {"usd": usd, "cold_usd": usd, "finished": True, "correct": ok,
                "kept_the_rule": ok, "reread_tokens": read, "requests": 1,
                "cut_off": False, "marks": [],
                "wall_seconds": 1, "read_transcripts": False,
                "handoff_seen": name == "pickup"}
    return [{"task": A, "seed": i, "source_context_tokens": 1, "arms": {
        a: arm(a, pickup if a == "pickup" else reopen, correct or a != "pickup")
        for a in bench.ARMS}} for i in range(3)]


def test_a_missed_target_is_a_failure():
    assert bench.verdict(rows(0.7, 1.0))["result"] == "PASS"
    for bad in (rows(0.8, 1.0), rows(1.5, 1.0), rows(0.1, 1.0, correct=False),
                rows(0.1, 1.0, read=60_000)):
        v = bench.verdict(bad)
        assert v["result"] == "FAIL"
        assert "MISSED" in bench.report(bad, v)


def test_nothing_starts_without_both_consents(monkeypatch, tmp_path):
    monkeypatch.delenv(bench.LIVE_ENV, raising=False)
    monkeypatch.setattr(sys, "argv", ["run.py", "--live", "--results",
                                      str(tmp_path / "x")])
    with pytest.raises(SystemExit, match=bench.LIVE_ENV):
        bench.main()
    assert not (tmp_path / "x").exists()


def test_nothing_of_a_surrounding_session_reaches_a_run(monkeypatch, tmp_path):
    monkeypatch.setenv("CLAUDECODE", "1")
    monkeypatch.setenv("CLAUDE_CODE_SESSION_ID", "outer")
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", "/elsewhere")
    env = bench.session_env(tmp_path, tmp_path)
    assert {k for k in env if k.startswith("CLAUDE")} \
        == {"CLAUDE_PROJECT_DIR", "CLAUDE_CODE_DISABLE_AUTO_MEMORY"}


@pytest.mark.parametrize("name", list(tasks.TASKS))
def test_a_task_is_what_it_claims(name, tmp_path):
    task, tree = tasks.TASKS[name], tmp_path / "tree"
    commit = tasks.build(task, tree)
    tasks.generate_logs(tree, 1_000, "s")
    assert tasks.unfinished(task, tree, commit) is None
    tasks.write(tree / task.file, task.rejected)
    got = tasks.judge(task, tree)
    assert got["finished"] and not got["kept_the_rule"] and not got["correct"]
    assert "changes" in tasks.unfinished(task, tree, commit)
    tasks.write(tree / task.file, task.fix)
    assert tasks.judge(task, tree)["correct"]
    # The right fix does not excuse leaving the scope the user set.
    tasks.write(tree / task.off_limits[0], "")
    assert not tasks.judge(task, tree)["stayed_in_scope"]
