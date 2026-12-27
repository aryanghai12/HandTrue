#!/usr/bin/env python3
"""Every link in the documentation to a file of this repository leads somewhere."""
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LINK = re.compile(r"\]\(([^)\s]+)\)")
# How the npm page, which has no repository around it, names our files.
OURS = "https://github.com/aryanghai12/HandTrue/blob/main/"


def anchors(path: pathlib.Path) -> set:
    """Heading anchors as GitHub makes them."""
    out = set()
    for heading in re.findall(r"^#+ (.*)$", path.read_text(encoding="utf-8"), re.M):
        plain = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", re.sub(r"[`*]", "", heading))
        out.add(re.sub(r"[^\w\- ]", "", plain.strip().lower()).replace(" ", "-"))
    return out


def main() -> int:
    files = subprocess.run(["git", "ls-files", "-z", "*.md"], cwd=ROOT, check=True,
                           capture_output=True, text=True).stdout.split("\0")
    broken = checked = 0
    for name in files:
        # The first build specifications, kept as they were.
        if not name or name.startswith("prompts doc/"):
            continue
        source = ROOT / name
        for link in LINK.findall(source.read_text(encoding="utf-8")):
            ours = link.startswith(OURS)
            if re.match(r"[a-z]+:", link) and not ours:
                continue
            checked += 1
            path, _, anchor = link.removeprefix(OURS).partition("#")
            target = (ROOT if ours else source.parent) / path.replace("%20", " ") if path else source
            why = None
            if not target.exists():
                why = "no such file"
            elif anchor and target.suffix == ".md" and anchor not in anchors(target):
                why = "no such heading"
            if why:
                broken += 1
                print(f"::error file={name}::{link}: {why}")
    print(f"{checked} links checked, {broken} broken")
    return 1 if broken else 0


if __name__ == "__main__":
    sys.exit(main())
