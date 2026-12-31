#!/usr/bin/env python3
"""Prints the next pre-release version, for tag-and-release.yml.

    scripts/next-version.py default|major|minor|patch

Every version is a beta. A bump the current beta already covers gives the next
beta: from 0.1.0-beta.6, minor and patch give 0.1.0-beta.7, and major gives
1.0.0-beta.1. From 0.1.0, patch gives 0.1.1-beta.1.

`default` picks the bump from the [Unreleased] notes in CHANGELOG.md, and says
why on stderr.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUMPS = ["patch", "minor", "major"]


def current_version(cargo_toml):
    package = re.search(r"^\[workspace\.package\]$(.*?)(?=^\[|\Z)", cargo_toml, re.M | re.S)
    version = package and re.search(r'^version = "(.*)"', package[1], re.M)
    if not version:
        sys.exit("Cargo.toml has no [workspace.package] version.")
    return version[1]


def next_version(current, bump):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?", current)
    if not match:
        sys.exit(f"Can't bump {current}: it isn't like 0.1.0 or 0.1.0-beta.6. Enter the version by hand.")
    major, minor, patch = (int(part) for part in match.groups()[:3])
    if match[4]:
        covered = "patch" if patch else "minor" if minor else "major"
        if BUMPS.index(bump) <= BUMPS.index(covered):
            return f"{major}.{minor}.{patch}-beta.{int(match[4]) + 1}"
    return {
        "major": f"{major + 1}.0.0-beta.1",
        "minor": f"{major}.{minor + 1}.0-beta.1",
        "patch": f"{major}.{minor}.{patch + 1}-beta.1",
    }[bump]


def guess_bump(current, changelog):
    """The bump the unreleased notes call for, and why."""
    notes = re.search(r"^## \[Unreleased\]$(.*?)(?=^## |\Z)", changelog, re.M | re.S)
    notes = notes[1] if notes else ""
    if not re.search(r"^[-*] ", notes, re.M):
        sys.exit("CHANGELOG.md has no [Unreleased] notes to choose a version from. Choose major, minor, patch or manual.")
    headings = re.findall(r"^### (.+?)\s*$", notes, re.M)
    if "Removed" in headings or re.search(r"\bBREAKING\b", notes):
        if current.startswith("0."):
            return "minor", "something was removed or is BREAKING, which is a minor bump before 1.0"
        return "major", "something was removed or is BREAKING"
    if headings and set(headings) <= {"Fixed", "Security"}:
        return "patch", "there are only fixes"
    return "minor", "there is more than fixes: " + (", ".join(headings) or "notes without a heading")


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in ["default", *BUMPS]:
        sys.exit(__doc__)
    bump = sys.argv[1]
    current = current_version((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    reason = "chosen by hand"
    if bump == "default":
        bump, reason = guess_bump(current, (ROOT / "CHANGELOG.md").read_text(encoding="utf-8"))
    version = next_version(current, bump)
    print(f"{current} -> {version} ({bump}: {reason})", file=sys.stderr)
    print(version)


if __name__ == "__main__":
    main()
