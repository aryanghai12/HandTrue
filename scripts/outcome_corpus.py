"""Records real test-runner output for `crates/handtrue-core/tests/outcome_corpus.rs`.

Each case is one command line run by bash over a small throwaway project. The
truth is not read from the output: it is how the project was built (which of
its tests pass), checked against the exit code of the runner run on its own.

    python scripts/outcome_corpus.py [--vitest DIR] [--mocha DIR]

`--vitest` / `--mocha` name an installed package directory. Runners that are
not available are left out and named at the end.
"""

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "crates/handtrue-core/tests/fixtures/outcome_corpus.json"

FILES = {
    # pytest and unittest
    "py/test_ok.py": "def test_a(): assert 1\ndef test_b(): assert 2\ndef test_c(): assert 3\n",
    "py/test_bad.py": "def test_a(): assert 1\ndef test_b(): assert 1 == 2\n",
    "py/test_err.py": "import not_a_module\ndef test_a(): assert 1\n",
    "py/test_fixture_err.py": "import pytest\n@pytest.fixture\ndef f(): raise RuntimeError('x')\ndef test_a(f): pass\ndef test_b(): pass\n",
    "py/test_skipped.py": "import pytest\n@pytest.mark.skip\ndef test_a(): pass\n",
    "py/test_noisy.py": "def test_a():\n    print('Traceback (most recent call last):\\nError: FAILED to connect, 1 failed')\n",
    "py/u_ok.py": "import unittest\nclass T(unittest.TestCase):\n    def test_a(self): pass\n    def test_b(self): pass\n",
    "py/u_bad.py": "import unittest\nclass T(unittest.TestCase):\n    def test_a(self): self.fail('x')\n    def test_b(self): pass\n",
    "py/u_skip.py": "import unittest\nclass T(unittest.TestCase):\n    @unittest.skip('x')\n    def test_a(self): pass\n",
    # node --test and mocha
    "js/ok.test.cjs": "const t=require('node:test');t('a',()=>{});t('b',()=>{});\n",
    "js/bad.test.cjs": "const t=require('node:test');t('a',()=>{});t('b',()=>{throw new Error('x')});\n",
    "js/skip.test.cjs": "const t=require('node:test');t('a',{skip:true},()=>{});\n",
    "js/m_ok.cjs": "describe('s',()=>{it('a',()=>{});it('b',()=>{})})\n",
    "js/m_bad.cjs": "describe('s',()=>{it('a',()=>{});it('b',()=>{throw new Error('x')})})\n",
    "js/v_ok.test.js": "test('a',()=>{expect(1).toBe(1)});test('b',()=>{})\n",
    "js/v_bad.test.js": "test('a',()=>{});test('b',()=>{expect(1).toBe(2)})\n",
    "js/v_syntax.test.js": "import './missing.js'\ntest('a',()=>{})\n",
    # cargo
    "rs/Cargo.toml": "[package]\nname='c'\nversion='0.1.0'\nedition='2021'\n[workspace]\n",
    "rs/src/lib.rs": "/// ```\n/// assert_eq!(1, 1);\n/// ```\npub fn f(){}\n#[cfg(test)]\nmod t{#[test]fn a(){}#[test]fn b(){}}\n",
    "rs/tests/bad.rs": "#[test]fn x(){}\n#[test]fn y(){assert_eq!(1,2)}\n",
    "rs/tests/good.rs": "#[test]fn x(){}\n#[test]fn y(){}\n",
    # go
    "go/go.mod": "module m\ngo 1.21\n",
    "go/ok/a_test.go": "package ok\nimport \"testing\"\nfunc TestA(t *testing.T){}\n",
    "go/bad/a_test.go": "package bad\nimport \"testing\"\nfunc TestA(t *testing.T){t.Fatal(\"x\")}\n",
    "go/none/a.go": "package none\n",
    "go/broken/a_test.go": "package broken\nimport \"testing\"\nfunc TestA(t *testing.T){undefined()}\n",
}

# (needs, directory, command, truth). "none": no test passed and none failed.
BASES = [
    ("py", "py", "python -m pytest -q test_ok.py", "pass"),
    ("py", "py", "python -m pytest test_ok.py test_skipped.py", "pass"),
    ("py", "py", "python -m pytest -s test_noisy.py", "pass"),
    ("py", "py", "python -m pytest -q test_bad.py", "fail"),
    ("py", "py", "python -m pytest test_ok.py test_bad.py", "fail"),
    ("py", "py", "python -m pytest -q test_err.py", "fail"),
    ("py", "py", "python -m pytest -q test_ok.py test_fixture_err.py", "fail"),
    ("py", "py", "python -m pytest -q test_skipped.py", "none"),
    ("py", "py", "python -m pytest -q test_ok.py -k zzz", "none"),
    ("py", "py", "python -m pytest --collect-only -q test_ok.py", "none"),
    ("py", "py", "python -m pytest --version", "none"),
    ("py", "py", "python -m unittest u_ok", "pass"),
    ("py", "py", "python -m unittest u_bad", "fail"),
    ("py", "py", "python -m unittest u_skip", "none"),
    ("node", "js", "node --test ok.test.cjs", "pass"),
    ("node", "js", "node --test bad.test.cjs", "fail"),
    ("node", "js", "node --test skip.test.cjs", "none"),
    ("mocha", "js", "mocha m_ok.cjs", "pass"),
    ("mocha", "js", "mocha m_bad.cjs", "fail"),
    ("vitest", "js", "vitest run --globals v_ok", "pass"),
    ("vitest", "js", "vitest run --globals v_bad", "fail"),
    ("vitest", "js", "vitest run --globals v_ok v_syntax", "fail"),
    ("cargo", "rs", "cargo test --lib", "pass"),
    ("cargo", "rs", "cargo test --test good", "pass"),
    ("cargo", "rs", "cargo test --lib zzz", "none"),
    ("cargo", "rs", "cargo test --test good --no-run", "none"),
    ("cargo", "rs", "cargo test", "fail"),
    ("cargo", "rs", "cargo test --no-fail-fast", "fail"),
    ("go", "go", "go test ./ok", "pass"),
    ("go", "go", "go test -v ./ok ./none", "pass"),
    ("go", "go", "go test ./none", "none"),
    ("go", "go", "go test ./ok -run zzz", "none"),
    ("go", "go", "go test ./ok ./bad", "fail"),
    ("go", "go", "go test ./broken ./ok", "fail"),
]

# `{c}` is the base command.
WRAPS = [
    "{c}",
    "{c} 2>&1 | tail -5",
    "{c} 2>&1 | tail -30",
    "{c} 2>&1 | head -4",
    "{c} 2>&1 | grep -E 'passed|ok|OK|pass'",
    "{c} 2>&1 | grep -iE 'pass|fail|error|ok' | tail -6",
    "{c}; echo done",
    "{c} && echo ok",
    "{c} || true",
    "{c} > out.txt 2>&1; tail -8 out.txt",
    "{c} >/dev/null 2>&1; echo finished",
    "set -o pipefail; {c} 2>&1 | tail -3",
    "echo '9 passed in 1s'; {c} 2>&1 | head -1",
]


def shim(bin_dir: Path, name: str, script: Path) -> None:
    path = bin_dir / name
    path.write_text(f'#!/bin/sh\nexec node "{script.as_posix()}" "$@"\n', encoding="utf-8", newline="\n")
    path.chmod(0o755)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--vitest", type=Path)
    ap.add_argument("--mocha", type=Path)
    args = ap.parse_args()
    bash = shutil.which("bash")
    git_bash = Path(os.environ.get("ProgramFiles", "")) / "Git/bin/bash.exe"
    if git_bash.is_file():
        bash = str(git_bash)
    if not bash:
        raise SystemExit("bash not found")

    with tempfile.TemporaryDirectory(prefix="handtrue-corpus-", ignore_cleanup_errors=True) as tmp:
        root = Path(tmp).resolve()
        for rel, text in FILES.items():
            p = root / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text, encoding="utf-8", newline="\n")
        bin_dir = root / "bin"
        bin_dir.mkdir()
        have = {"py"} | {t for t in ("node", "cargo", "go") if shutil.which(t)}
        for name, pkg, entry in (("vitest", args.vitest, "vitest.mjs"), ("mocha", args.mocha, "bin/mocha.js")):
            if pkg and (pkg / entry).is_file():
                shim(bin_dir, name, (pkg / entry).resolve())
                have.add(name)
        env = dict(os.environ, PATH=f"{bin_dir}{os.pathsep}{os.environ['PATH']}", NO_COLOR="1", CARGO_TERM_COLOR="never")
        env.pop("FORCE_COLOR", None)
        for var in ("RUSTFLAGS", "PYTEST_ADDOPTS", "GOFLAGS"):
            env.pop(var, None)

        def scrub(s: str) -> str:
            for form in {str(root), root.as_posix(), str(root).replace("\\", "\\\\"), f"/{root.drive[:1].lower()}{root.as_posix()[2:]}"}:
                s = re.sub(re.escape(form), "/work", s, flags=re.I)
            home = Path.home()
            for form in {str(home), home.as_posix(), str(home).replace("\\", "\\\\")}:
                s = re.sub(re.escape(form), "/home", s, flags=re.I)
            for pkg in (args.vitest, args.mocha):
                if pkg:
                    for form in {str(pkg.resolve()), pkg.resolve().as_posix()}:
                        s = re.sub(re.escape(form), "/pkg", s, flags=re.I)
            return s.replace("\r\n", "\n")

        def run(cwd: Path, command: str):
            r = subprocess.run([bash, "-c", command], cwd=cwd, env=env, capture_output=True, timeout=120)
            return r.returncode, scrub(r.stdout.decode("utf-8", "replace")), scrub(r.stderr.decode("utf-8", "replace"))

        # Builds and caches first, one at a time, and the truth against the exit code.
        bases = [b for b in BASES if b[0] in have]
        def check(base):
            _, d, c, truth = base
            code, out, err = run(root / d, c)
            if truth != "none" and (code == 0) != (truth == "pass"):
                raise SystemExit(f"{c}: expected {truth}, exit {code}\n{out}\n{err}")

        for base in (b for b in bases if b[0] == "cargo"):
            check(base)
        with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
            list(pool.map(check, (b for b in bases if b[0] != "cargo")))

        def case(job):
            n, (_, d, c, truth), wrap = job
            cwd = root / f"run{n}"
            if d == "rs":
                cwd = root / d  # shares the built target directory
            else:
                shutil.copytree(root / d, cwd)
            command = wrap.format(c=c).replace("out.txt", f"out{n}.txt")
            code, out, err = run(cwd, command)
            fix = lambda s: s.replace(f"run{n}", d)
            return {"command": command, "truth": truth, "exit": code, "stdout": fix(out), "stderr": fix(err)}

        jobs = [(i, b, w) for i, (b, w) in enumerate((b, w) for b in bases for w in WRAPS)]
        with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
            cases = list(pool.map(case, jobs))

    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text("[\n" + ",\n".join(json.dumps(c, ensure_ascii=True) for c in cases) + "\n]\n", encoding="utf-8", newline="\n")
    missing = sorted({b[0] for b in BASES} - have)
    print(f"{len(cases)} cases, {OUT.stat().st_size // 1024} KiB; left out: {', '.join(missing) or 'none'}")


if __name__ == "__main__":
    main()
