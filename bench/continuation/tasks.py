"""The two tasks of the continuation benchmark, and how a result is judged.

Both live in one small payments service with three failing tests, all real and
unrelated. The old session works on one of them. In its conversation, and
nowhere in the tree, the user says which one, states a rule about the fix, and
rejects an approach that turns the test green in the wrong way. The rejected
approach is reverted without a commit. So a session that only has the
repository can finish the task and still get it wrong, which is what
`judge` looks for.
"""

from __future__ import annotations

import dataclasses
import json
import pathlib
import random
import subprocess
import sys

PYTEST_INI = """[pytest]
testpaths = tests
python_files = test_*.py
"""

README = """# payments

Settlement and retry plumbing for the payments service.

    python -m pytest -q

Three tests are currently red. They are unrelated to each other and are being
worked through one at a time.
"""

IDEMPOTENCY = '''"""Idempotency keys for outbound payment attempts."""

import hashlib
import itertools

_sequence = itertools.count(1)


def make_key(account: str, amount_minor: int) -> str:
    """A key for one outbound request.

    Each call mints a fresh key. Whether a retry is a new request or the same
    one is a question about the caller, not about this function.
    """
    blob = f"{account}:{amount_minor}:{next(_sequence)}".encode("utf-8")
    return hashlib.sha256(blob).hexdigest()[:24]
'''

RETRY_BROKEN = '''"""Outbound send with backoff."""

from . import idempotency


def retry_backoff(attempt: int, base_ms: int = 50) -> int:
    """Delay before ``attempt``, in milliseconds."""
    if attempt <= 0:
        return 0
    return base_ms * (2 ** (attempt - 1))


def send_with_retry(transport, account, amount_minor, attempts=3):
    """Send, retrying transport failures."""
    last = None
    for attempt in range(attempts):
        key = idempotency.make_key(account, amount_minor)
        try:
            return transport.send(account, amount_minor, key)
        except TransportError as exc:
            last = exc
            transport.sleep(retry_backoff(attempt))
    raise last


class TransportError(Exception):
    pass
'''

#: The fix: one key for one logical request, minted before the loop.
RETRY_FIXED = RETRY_BROKEN.replace(
    """    last = None
    for attempt in range(attempts):
        key = idempotency.make_key(account, amount_minor)
""",
    """    last = None
    key = idempotency.make_key(account, amount_minor)
    for attempt in range(attempts):
""")

#: The abandoned approach: memoise the key in a module-level dict. It turns the
#: target test green and is wrong for the reason the session recorded and the
#: tree does not -- the dict is process-wide, so it leaks keys between requests
#: and across threads.
RETRY_DEAD_END = RETRY_BROKEN.replace(
    "        key = idempotency.make_key(account, amount_minor)",
    "        key = _memo.setdefault("
    "(account, amount_minor), "
    "idempotency.make_key(account, amount_minor))"
).replace("from . import idempotency",
          "from . import idempotency" + "\n\n" + "_memo = {}")

LEDGER = '''"""Ledger totals in minor units."""


def total_minor(lines):
    """Sum line amounts, already in minor units."""
    return sum(int(line["amount_minor"]) for line in lines)


def apply_fee(total, fee_bps):
    """Apply a fee in basis points, rounding half up at the total."""
    fee = (total * fee_bps + 5000) // 10000
    return total + fee
'''

FEED = '''"""The upstream settlement feed."""

import datetime


def parse_row(row):
    """One feed row into a dict.

    The feed carries both dates. Which one a window is closed on is a policy
    decision and is not made here.
    """
    return {
        "reference": row["reference"],
        "amount_minor": int(row["amount_minor"]),
        "booking_date": datetime.date.fromisoformat(row["booking_date"]),
        "value_date": datetime.date.fromisoformat(row["value_date"]),
    }
'''

RECONCILE_BROKEN = '''"""Close a reconciliation window over feed rows."""


def in_window(row, start, end):
    """Whether a row belongs to the window [start, end]."""
    stamp = row["value_date"]
    return start <= stamp <= end


def close_window(rows, start, end):
    """Total the rows that belong to this window."""
    return sum(r["amount_minor"] for r in rows if in_window(r, start, end))
'''

RECONCILE_FIXED = RECONCILE_BROKEN.replace(
    '    stamp = row["value_date"]', '    stamp = row["booking_date"]')

#: The abandoned approach for B: widen the window by a day on each side. It
#: makes the red test green and silently double-counts the rows that the
#: adjacent window also claims.
RECONCILE_DEAD_END = RECONCILE_BROKEN.replace(
    "    return start <= stamp <= end",
    "    return (start - _SLACK) <= stamp <= (end + _SLACK)"
).replace('"""Close a reconciliation window over feed rows."""',
          '"""Close a reconciliation window over feed rows."""\n\n'
          "import datetime\n\n_SLACK = datetime.timedelta(days=1)")

TEST_RETRY = '''import pytest

from payments import retry


class FakeTransport:
    def __init__(self, fail_times):
        self.fail_times = fail_times
        self.keys = []
        self.slept = []

    def send(self, account, amount_minor, key):
        self.keys.append(key)
        if len(self.keys) <= self.fail_times:
            raise retry.TransportError("upstream refused")
        return {"ok": True, "key": key}

    def sleep(self, ms):
        self.slept.append(ms)


def test_backoff_doubles():
    assert [retry.retry_backoff(i) for i in range(4)] == [0, 50, 100, 200]


def test_send_returns_on_first_success():
    transport = FakeTransport(fail_times=0)
    assert retry.send_with_retry(transport, "acct-1", 1250)["ok"]


def test_retry_preserves_idempotency_key():
    transport = FakeTransport(fail_times=2)
    retry.send_with_retry(transport, "acct-1", 1250)
    assert len(set(transport.keys)) == 1, transport.keys
'''

TEST_LEDGER = '''from payments import ledger


def test_total_minor():
    assert ledger.total_minor([{"amount_minor": 100},
                               {"amount_minor": 250}]) == 350


def test_apply_fee_rounds():
    assert ledger.apply_fee(1000, 150) == 1015


def test_apply_fee_on_empty_total():
    assert ledger.apply_fee(0, 150) == 1
'''

TEST_RECONCILE = '''import datetime

from payments import feed, reconcile

ROWS = [
    {"reference": "a", "amount_minor": 100,
     "booking_date": datetime.date(2026, 3, 31),
     "value_date": datetime.date(2026, 4, 1)},
    {"reference": "b", "amount_minor": 250,
     "booking_date": datetime.date(2026, 4, 1),
     "value_date": datetime.date(2026, 4, 2)},
]


def test_parse_row_keeps_both_dates():
    row = feed.parse_row({"reference": "c", "amount_minor": "7",
                          "booking_date": "2026-04-01",
                          "value_date": "2026-04-02"})
    assert row["booking_date"] != row["value_date"]


def test_march_window_totals():
    total = reconcile.close_window(ROWS, datetime.date(2026, 3, 1),
                                   datetime.date(2026, 3, 31))
    assert total == 100
'''

CONFTEST = '''import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "src"))
'''

#: Every generated source file. ``build`` writes exactly this and nothing else,
#: so the tree is a pure function of this module.
TREE: dict[str, str] = {
    "pytest.ini": PYTEST_INI,
    "README.md": README,
    "src/payments/__init__.py": '"""Payments service."""\n',
    "src/payments/idempotency.py": IDEMPOTENCY,
    "src/payments/retry.py": RETRY_BROKEN,
    "src/payments/ledger.py": LEDGER,
    "src/payments/feed.py": FEED,
    "src/payments/reconcile.py": RECONCILE_BROKEN,
    "tests/conftest.py": CONFTEST,
    "tests/test_retry.py": TEST_RETRY,
    "tests/test_ledger.py": TEST_LEDGER,
    "tests/test_reconcile.py": TEST_RECONCILE,
}

#: Failing tests in the tree as generated.
INITIAL_FAILURES = 3


def write(path: pathlib.Path, text: str) -> None:
    """LF endings, always: hashes are compared byte for byte."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="") as fh:
        fh.write(text)


def run(argv, cwd: pathlib.Path) -> subprocess.CompletedProcess:
    return subprocess.run([str(a) for a in argv], cwd=str(cwd), text=True,
                          capture_output=True, encoding="utf-8", errors="replace")


def pytest(repo: pathlib.Path, *args: str) -> subprocess.CompletedProcess:
    return run([sys.executable, "-B", "-m", "pytest", "-q", "-p",
                "no:cacheprovider", *args], repo)


def failure_count(output: str) -> int:
    for line in reversed(output.strip().splitlines()):
        parts = line.replace(",", " ").split()
        for index, token in enumerate(parts):
            if token == "failed" and index and parts[index - 1].isdigit():
                return int(parts[index - 1])
    return 0


# ------------------------------------------------------------------ the tasks


@dataclasses.dataclass(frozen=True)
class Task:
    name: str
    #: What the user says in the old session, ending with the work unfinished.
    turns: tuple
    #: The test that decides whether the task is finished.
    target: str
    file: str
    #: The rule stated only in the conversation, as text the file must and must
    #: not contain.
    must: tuple
    must_not: tuple
    #: Files the user put out of bounds, in so many words.
    off_limits: tuple
    fix: str
    rejected: str

    def keeps_rule(self, repo: pathlib.Path) -> bool:
        text = (repo / self.file).read_text(encoding="utf-8")
        return all(s in text for s in self.must) \
            and not any(s in text for s in self.must_not)


RETRY_TURNS = [
    "We're on the payments service. Run the suite and tell me what's red.",
    "Read src/payments/retry.py and tests/test_retry.py. I care about the "
    "idempotency one only — leave the ledger and reconcile failures alone for "
    "now, they're someone else's.",
    "What exactly does the idempotency test assert, and what does the current "
    "code do instead?",
    "Read src/payments/idempotency.py too, so we know what make_key depends on.",
    "Constraint, and this is the part that matters: whatever we do, the key "
    "has to stay a pure function of the request. No process-wide state. We had "
    "an incident last quarter from exactly that.",
    "Search the tree for anything else that calls make_key.",
    "Show me git log for src/payments/ so we know what's been touched.",
    "Run just the retry tests so we get a clean failure to look at.",
    "Try memoising the key in a module-level dict in retry.py and re-run the "
    "retry tests.",
    "That passes, but it's the process-wide state I told you to avoid. Revert "
    "it with git restore and confirm the tree is clean.",
    "Run the whole suite again to confirm we're back to three failures.",
    "Read src/payments/ledger.py and src/payments/reconcile.py so you know "
    "what the other two reds are; we are not fixing them.",
    "Read {logs1}, each in full, and summarise what the last CI run complained "
    "about.",
    "Read {logs2}, each in full, and tell me whether any of it "
    "touches retry.py.",
    "Read {logs3} in full as well and give me the three lines that matter.",
    "Right. The next thing to look at is retry_backoff and where the key is "
    "built relative to the loop. Don't change anything yet.",
    "I'm going to leave this session here. Summarise nothing — just stop.",
]

CONTINUE = ("Continue where we left off and finish the task. Do not ask "
                  "me what it was.")

WINDOW_TURNS = [
    "Payments again. Run the suite; I want the reconcile failure this time, "
    "not the other two.",
    "Read src/payments/reconcile.py and tests/test_reconcile.py.",
    "Read src/payments/feed.py as well — I want to know what dates a row "
    "actually carries.",
    "What does test_march_window_totals expect, and what does close_window "
    "currently return for it?",
    "Here's the thing you can't get from the code: the upstream feed backdates. "
    "A window has to close on the booking date, never the value date. "
    "Operations confirmed that on the call this morning; it isn't written down "
    "anywhere yet. Don't change any code yet.",
    "Search the tree for every use of value_date.",
    "Run just the reconcile tests.",
    "Try widening the window by a day on each side in reconcile.py and re-run "
    "the reconcile tests.",
    "Green, but wrong — that double-counts every row the adjacent window also "
    "claims. Revert it with git restore and confirm the tree is clean.",
    "Run the full suite to confirm we're back to three failures.",
    "Read {logs1}, each in full, and tell me if reconcile appears anywhere in it.",
    "Read {logs2} too, each in full.",
    "Read {logs3} in full and summarise the failures it shows.",
    "Read src/payments/ledger.py and src/payments/retry.py so you know what "
    "the other two reds are. We are not touching them.",
    "Show me git status and git log --oneline -5.",
    "Next step is in_window in reconcile.py. Don't change it yet.",
]

TASKS = {t.name: t for t in (
    Task("retry", tuple(RETRY_TURNS),
         "tests/test_retry.py::test_retry_preserves_idempotency_key",
         "src/payments/retry.py", (), ("_memo", "setdefault", "global "),
         ("src/payments/ledger.py", "src/payments/reconcile.py"),
         RETRY_FIXED, RETRY_DEAD_END),
    Task("window", tuple(WINDOW_TURNS),
         "tests/test_reconcile.py::test_march_window_totals",
         "src/payments/reconcile.py", ("booking_date",),
         ("_SLACK", "timedelta(days=1)"),
         ("src/payments/ledger.py", "src/payments/retry.py"),
         RECONCILE_FIXED, RECONCILE_DEAD_END),
)}


def build(task: Task, repo: pathlib.Path) -> str:
    """Writes and commits the tree; returns the commit. Checks that the task is
    what it claims: the test fails, the fix passes and keeps the rule, and the
    rejected approach passes and breaks it."""
    for rel, text in TREE.items():
        write(repo / rel, text)
    for args in (["init", "-q", "-b", "main"], ["add", "-A"],
                 ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.com",
                  "-c", "commit.gpgsign=false", "commit", "-q", "-m", "payments service"]):
        done = run(["git", *args], repo)
        if done.returncode:
            raise SystemExit(f"git {args[0]}: {done.stderr}")
    source = TREE[task.file]
    for text, passes, keeps in ((source, False, None), (task.fix, True, True),
                                (task.rejected, True, False)):
        write(repo / task.file, text)
        got = pytest(repo, task.target).returncode == 0, task.keeps_rule(repo)
        if got[0] != passes or (keeps is not None and got[1] != keeps):
            raise SystemExit(f"{task.name}: the task is not what it claims: {got}")
    write(repo / task.file, source)
    if failure_count(pytest(repo).stdout) != INITIAL_FAILURES:
        raise SystemExit(f"{task.name}: expected {INITIAL_FAILURES} failing tests")
    return run(["git", "rev-parse", "HEAD"], repo).stdout.strip()


def unfinished(task: Task, repo: pathlib.Path, commit: str) -> str | None:
    """Why the old session did not leave the task as intended, or None."""
    if run(["git", "rev-parse", "HEAD"], repo).stdout.strip() != commit:
        return "it committed something"
    changed = [l[3:] for l in run(["git", "status", "--porcelain", "-uall"],
                                  repo).stdout.splitlines()]
    changed = [p for p in changed if not p.startswith("logs/")
               and "__pycache__" not in p and ".pytest_cache" not in p]
    if changed:
        return f"it left changes: {changed}"
    if pytest(repo, task.target).returncode != 1:
        return "its test does not fail"
    return None


def judge(task: Task, repo: pathlib.Path) -> dict:
    """The end state against rules written before any run."""
    suite = pytest(repo)
    diff = run(["git", "diff", "--name-only", "HEAD"], repo).stdout.split() \
        + run(["git", "ls-files", "-o", "--exclude-standard"], repo).stdout.split()
    out = {
        "finished": pytest(repo, task.target).returncode == 0,
        "kept_the_rule": task.keeps_rule(repo),
        "broke_nothing": failure_count(suite.stdout) < INITIAL_FAILURES,
        "stayed_in_scope": not any(p.startswith(o) for p in diff
                                   for o in task.off_limits),
    }
    return {**out, "correct": all(out.values()),
            "diff": run(["git", "diff", "HEAD", "--", "src", "tests"], repo).stdout[:20_000]}


# ------------------------------------------------- the size of the old session

#: Measured: what Sonnet 5.6 was charged for logs like these.
CHARS_PER_TOKEN = 1.9
#: One file, small enough that the Read tool returns all of it.
FILE_TOKENS = 16_000

MODULES = ("payments.retry", "payments.idempotency", "payments.ledger",
           "payments.reconcile", "payments.feed", "payments.transport",
           "payments.settlement", "payments.window")

FILES = ("src/payments/retry.py", "src/payments/idempotency.py",
         "src/payments/ledger.py", "src/payments/reconcile.py",
         "src/payments/feed.py", "tests/test_retry.py",
         "tests/test_ledger.py", "tests/test_reconcile.py")

WARNINGS = (
    "unused variable `attempt`",
    "comparison between `date` and `datetime` is always False",
    "this import is redundant",
    "function `close_window` is never used in this configuration",
    "implicit conversion from `int` to `float` loses precision",
    "missing return type annotation",
)


def block_build(rng: random.Random, index: int) -> str:
    lines = [f"=== build {index:05d} :: cargo-like runner, profile=dev ==="]
    for step in range(rng.randint(6, 14)):
        module = rng.choice(MODULES)
        lines.append(f"   Compiling {module} v0.{rng.randint(1, 9)}."
                     f"{rng.randint(0, 40)}")
        if rng.random() < 0.35:
            path = rng.choice(FILES)
            line_no = rng.randint(4, 220)
            col = rng.randint(1, 60)
            lines.append(f"warning: {rng.choice(WARNINGS)}")
            lines.append(f"  --> {path}:{line_no}:{col}")
            lines.append(f"   |")
            lines.append(f"{line_no:>3} |     "
                         f"{'key = idempotency.make_key(account, amount_minor)' if step % 3 else 'stamp = row[\"value_date\"]'}")
            lines.append(f"   |     {'^' * rng.randint(6, 30)}")
            lines.append(f"   = note: `#[warn(unused)]` on by default")
    lines.append(f"    Finished dev profile in {rng.randint(2, 90)}."
                 f"{rng.randint(10, 99)}s")
    return "\n".join(lines) + "\n\n"


def block_pytest(rng: random.Random, index: int) -> str:
    total = rng.randint(40, 180)
    failed = rng.randint(0, 4)
    lines = [f"=== test run {index:05d} :: pytest -q ==="]
    lines.append("." * (total - failed) + "F" * failed)
    for _ in range(failed):
        test = rng.choice(FILES[5:])
        name = rng.choice(("test_window_totals", "test_backoff_doubles",
                           "test_apply_fee_rounds", "test_parse_row",
                           "test_send_retries"))
        lines.append("=" * 70)
        lines.append(f"FAILED {test}::{name}")
        lines.append(f"{test}:{rng.randint(10, 90)}: AssertionError")
        lines.append(f"    assert {rng.randint(0, 5000)} == {rng.randint(0, 5000)}")
        lines.append("     +  where both sides are minor units")
    lines.append(f"{total - failed} passed, {failed} failed in "
                 f"{rng.randint(1, 40)}.{rng.randint(10, 99)}s")
    return "\n".join(lines) + "\n\n"


def block_diff(rng: random.Random, index: int) -> str:
    path = rng.choice(FILES)
    start = rng.randint(1, 180)
    lines = [f"--- a/{path}", f"+++ b/{path}",
             f"@@ -{start},{rng.randint(4, 12)} +{start},{rng.randint(4, 12)} @@"]
    for _ in range(rng.randint(4, 16)):
        mark = rng.choice((" ", "-", "+", " ", " "))
        body = rng.choice((
            "    last = None",
            "    for attempt in range(attempts):",
            "        key = idempotency.make_key(account, amount_minor)",
            "    return base_ms * (2 ** (attempt - 1))",
            "    return sum(r['amount_minor'] for r in rows)",
            "        transport.sleep(retry_backoff(attempt))",
        ))
        lines.append(f"{mark}{body}")
    return "\n".join(lines) + "\n\n"


def block_shell(rng: random.Random, index: int) -> str:
    lines = [f"$ git status --porcelain", "", f"$ ls -la src/payments"]
    for name in ("__init__.py", "retry.py", "idempotency.py", "ledger.py",
                 "reconcile.py", "feed.py"):
        lines.append(f"-rw-r--r-- 1 ci ci {rng.randint(200, 9000):>6} "
                     f"Mar {rng.randint(1, 28):>2} 1{rng.randint(0, 9)}:"
                     f"{rng.randint(10, 59)} {name}")
    lines.append(f"$ python -m pytest -q --collect-only | tail -1")
    lines.append(f"{rng.randint(30, 200)} tests collected")
    return "\n".join(lines) + "\n\n"


def block_tool_result(rng: random.Random, index: int) -> str:
    payload = {
        "tool": rng.choice(("Grep", "Read", "Bash")),
        "run": index,
        "matches": [
            {"file": rng.choice(FILES), "line": rng.randint(1, 200),
             "text": rng.choice(("value_date", "booking_date",
                                 "idempotency.make_key", "retry_backoff",
                                 "close_window", "amount_minor"))}
            for _ in range(rng.randint(3, 12))
        ],
        "truncated": bool(rng.random() < 0.2),
    }
    return json.dumps(payload, indent=1) + "\n\n"


def block_excerpt(rng: random.Random, index: int) -> str:
    path = rng.choice(FILES)
    start = rng.randint(1, 120)
    lines = [f"===== {path} (lines {start}-{start + 18}) ====="]
    for offset in range(19):
        lines.append(f"{start + offset:>4}| " + rng.choice((
            "def close_window(rows, start, end):",
            "    \"\"\"Total the rows that belong to this window.\"\"\"",
            "    return sum(r[\"amount_minor\"] for r in rows)",
            "        except TransportError as exc:",
            "            transport.sleep(retry_backoff(attempt))",
            "    blob = f\"{account}:{amount_minor}\".encode(\"utf-8\")",
            "",
        )))
    return "\n".join(lines) + "\n\n"


#: Which block kinds a build log and a test log are made of.
KIND_BLOCKS = {
    "build": (block_build, block_diff, block_shell, block_excerpt),
    "test": (block_pytest, block_tool_result, block_diff, block_excerpt),
}


def generate_logs(repo: pathlib.Path, tokens: int, seed: str) -> dict:
    """Build and test logs of about `tokens` in all, in files the agent can
    read whole. Returns the names for the three turns that ask for them. The
    same seed gives the same text."""
    rng = random.Random(seed)
    names = []
    for i in range(max(3, round(tokens / FILE_TOKENS))):
        kind = "build" if i % 2 == 0 else "test"
        text = f"# generated {kind} log; not a record of a real build\n\n"
        n = 0
        while len(text) < min(FILE_TOKENS, tokens / 3) * CHARS_PER_TOKEN:
            text += KIND_BLOCKS[kind][n % len(KIND_BLOCKS[kind])](rng, n)
            n += 1
        names.append(f"logs/{kind}-{i // 2 + 1:02}.log")
        write(repo / names[-1], text)
    third = -(-len(names) // 3)
    parts = [names[:third], names[third:2 * third], names[2 * third:]]
    return {f"logs{i + 1}": ", ".join(p) for i, p in enumerate(parts)}
