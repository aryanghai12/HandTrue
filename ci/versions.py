#!/usr/bin/env python3
"""One version everywhere: crates.io, npm, GitHub and Homebrew.

    python ci/versions.py                 # check that every file agrees
    python ci/versions.py --tag v0.2.0    # and that the tag and changelog do
    python ci/versions.py --set 0.2.0     # write a new version into every file
"""
import argparse
import datetime
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
V = r"(\d+\.\d+\.\d+)"
#: file, pattern around the version, how often it occurs.
PLACES = (
    ("Cargo.toml", rf'(?m)^version = "{V}"$', 1),
    ("crates/handtrue/Cargo.toml", rf'handtrue-core = \{{ version = "{V}"', 1),
    ("Cargo.lock", rf'name = "handtrue(?:-core)?"\nversion = "{V}"', 2),
    ("npm/handtrue/package.json", rf'"version": "{V}"', 1),
    ("install/homebrew/handtrue.rb", rf'(?m)^  version "{V}"$', 1),
)


def text(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


def found() -> dict:
    out = {}
    for rel, pattern, count in PLACES:
        versions = re.findall(pattern, text(rel))
        if len(versions) != count:
            sys.exit(f"{rel}: expected {count} version(s), found {versions}")
        out[rel] = versions
    json.loads(text("npm/handtrue/package.json"))
    return out


def write(version: str) -> None:
    for rel, pattern, _ in PLACES:
        new = re.sub(pattern, lambda m: m[0].replace(m[1], version), text(rel))
        (ROOT / rel).write_text(new, encoding="utf-8", newline="\n")
    log = text("CHANGELOG.md")
    if f"## [{version}]" not in log:
        today = datetime.date.today().isoformat()
        log = log.replace("## [Unreleased]\n",
                          f"## [Unreleased]\n\n## [{version}] — {today}\n", 1)
        (ROOT / "CHANGELOG.md").write_text(log, encoding="utf-8", newline="\n")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tag")
    ap.add_argument("--set", metavar="VERSION")
    args = ap.parse_args()
    if args.set:
        if not re.fullmatch(V, args.set):
            sys.exit(f"{args.set} is not a version like 0.2.0")
        write(args.set)
    places = found()
    versions = {v for vs in places.values() for v in vs}
    if len(versions) != 1:
        for rel, vs in places.items():
            print(f"  {rel}: {', '.join(vs)}")
        sys.exit("the versions differ")
    version = versions.pop()
    if args.tag:
        if args.tag != f"v{version}":
            sys.exit(f"the tag is {args.tag}, the files say {version}")
        if f"## [{version}]" not in text("CHANGELOG.md"):
            sys.exit(f"CHANGELOG.md has no section for {version}")
    print(f"{version} everywhere")
    return 0


if __name__ == "__main__":
    sys.exit(main())
