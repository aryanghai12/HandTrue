#!/usr/bin/env python3
"""The installers and the npm launcher against a release made here.

    cargo build --release -p handtrue && python ci/test_install.py

Packs the release binary the way release.yml does, and installs it from that
directory in a home of its own. Nothing is downloaded, and nothing outside a
temporary directory is written.
"""
import hashlib
import os
import pathlib
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
EXE = "handtrue.exe" if WINDOWS else "handtrue"


def triple() -> str:
    arch = {"amd64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64",
            "aarch64": "aarch64"}[platform.machine().lower()]
    system = {"Linux": "unknown-linux-musl", "Darwin": "apple-darwin",
              "Windows": "pc-windows-msvc"}[platform.system()]
    return f"{arch}-{system}"


def pack(into: pathlib.Path) -> pathlib.Path:
    binary = ROOT / "target" / "release" / EXE
    if not binary.is_file():
        sys.exit(f"no {binary}: cargo build --release -p handtrue")
    into.mkdir()
    members = [binary] + [ROOT / n for n in ("README.md", "LICENSE", "SECURITY.md")]
    if WINDOWS:
        archive = into / f"handtrue-{triple()}.zip"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
            for m in members:
                z.write(m, m.name)
    else:
        archive = into / f"handtrue-{triple()}.tar.gz"
        with tarfile.open(archive, "w:gz") as t:
            for m in members:
                t.add(m, f"./{m.name}")
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    archive.with_name(archive.name + ".sha256").write_text(f"{digest}  {archive.name}\n")
    return archive


def run(argv, env, ok=True) -> str:
    done = subprocess.run([str(a) for a in argv], env=env, capture_output=True,
                          text=True, encoding="utf-8", errors="replace")
    said = done.stdout + done.stderr
    if (done.returncode == 0) != ok:
        sys.exit(f"{argv} exited {done.returncode}:\n{said}")
    return said


def main() -> int:
    if WINDOWS:
        installer = [shutil.which("pwsh") or "powershell", "-NoProfile",
                     "-ExecutionPolicy", "Bypass", "-File", ROOT / "install" / "install.ps1"]
    else:
        installer = ["sh", ROOT / "install" / "install.sh"]
    launcher = [shutil.which("node") or sys.exit("node is needed"),
                ROOT / "npm" / "handtrue" / "bin" / "handtrue.js"]
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp).resolve()
        archive = pack(tmp / "release")
        built = run([ROOT / "target" / "release" / EXE, "--version"], dict(os.environ)).strip()

        def env(name, **extra):
            home = tmp / name
            home.mkdir(exist_ok=True)
            base = {k: v for k, v in os.environ.items()
                    if not k.startswith(("HANDTRUE_", "CLAUDE"))}
            return {**base, "HOME": str(home), "USERPROFILE": str(home),
                    "HANDTRUE_HOME": str(home / ".handtrue"),
                    "CLAUDE_CONFIG_DIR": str(home / ".claude"),
                    "HANDTRUE_DOWNLOAD_BASE": str(archive.parent), **extra}

        # A fresh install, and one over it.
        e = env("a", HANDTRUE_NO_MODIFY_PATH="1")
        installed = tmp / "a" / ".handtrue" / "bin" / EXE
        for _ in range(2):
            assert built.split()[1] in run(installer, e)
        assert run([installed, "--version"], e).strip() == built
        print("ok: the installer installs, and again over itself")

        settings = tmp / "a" / ".claude" / "settings.json"
        settings.parent.mkdir()
        settings.write_bytes(b'{\n  // mine\n  "model": "opus"\n}\n')
        before = settings.read_bytes()
        run([installed, "enable"], e)
        assert str(installed).replace("\\", "/") in settings.read_text().replace("\\\\", "/")
        run([installed, "disable"], e)
        assert settings.read_bytes() == before
        print("ok: what it installed sets itself up and leaves no trace")

        if not WINDOWS:
            e = env("p", SHELL="/bin/zsh")
            rc = tmp / "p" / ".zshrc"
            rc.write_text("# mine\n")
            for _ in range(2):
                run(installer, e)
            assert rc.read_text().count("# added by handtrue") == 1, rc.read_text()
            print("ok: PATH is added once")

        # The launcher: downloads on first use, then from its cache alone.
        e = env("n")
        assert built in run([*launcher, "--version"], e)
        assert built in run([*launcher, "--version"], {**e, "HANDTRUE_NO_DOWNLOAD": "1",
                                                       "HANDTRUE_DOWNLOAD_BASE": str(tmp / "gone")})
        run([*launcher, "no-such-command"], e, ok=False)
        print("ok: the npm launcher fetches once and passes the exit status on")

        # A download that is not what its checksum says.
        with open(archive, "ab") as f:
            f.write(b"tampered")
        e = env("b", HANDTRUE_NO_MODIFY_PATH="1")
        for argv in (installer, [*launcher, "--version"]):
            assert "checksum mismatch" in run(argv, e, ok=False)
        assert not list((tmp / "b").rglob(EXE))
        print("ok: a tampered archive is refused, and nothing is installed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
