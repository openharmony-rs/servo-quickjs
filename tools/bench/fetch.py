#!/usr/bin/env python3
"""Fill the corpus directory of the benchmark suite.

Copies the kernels, fetches the third-party sources of bench/corpus.lock at their commits and
builds the application workloads from their lock file. Steps whose inputs are unchanged are skipped.
"""

import argparse
import hashlib
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BENCH = ROOT / "bench"


def read_lock(path):
    """The (name, repository, commit) entries of a corpus lock file."""
    entries = []
    for line in path.read_text().splitlines():
        line = line.split("#", 1)[0].split()
        if not line:
            continue
        if len(line) != 3 or len(line[2]) != 40:
            raise ValueError(f"{path}: expected 'name repository commit', got {' '.join(line)!r}")
        entries.append(tuple(line))
    return entries


def tree_hash(directory, skip=()):
    """A hash over the names and contents of the files below a directory."""
    digest = hashlib.sha256()
    for path in sorted(p for p in directory.rglob("*") if p.is_file()):
        relative = path.relative_to(directory)
        if relative.parts[0] in skip:
            continue
        digest.update(str(relative).encode() + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()


def fetch(name, repository, commit, sources):
    """Check out one repository at a commit; returns its directory."""
    checkout = sources / f"{name}-{commit[:12]}"
    if not (checkout / ".git").exists():
        subprocess.run(["git", "init", "-q", str(checkout)], check=True)
    head = subprocess.run(["git", "-C", str(checkout), "rev-parse", "-q", "--verify", "HEAD"], capture_output=True,
                          text=True, check=False).stdout.strip()
    if head != commit:
        subprocess.run(["git", "-C", str(checkout), "fetch", "-q", "--depth", "1", repository, commit], check=True)
        subprocess.run(["git", "-C", str(checkout), "checkout", "-q", "FETCH_HEAD"], check=True)
    return checkout


def copy_scripts(source, destination):
    destination.mkdir(parents=True, exist_ok=True)
    for path in sorted(source.glob("*.js")):
        shutil.copyfile(path, destination / path.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    out = args.out

    copy_scripts(BENCH / "kernels", out / "kernels")
    for name, repository, commit in read_lock(BENCH / "corpus.lock"):
        copy_scripts(fetch(name, repository, commit, out / "sources"), out / name)
        if (BENCH / name).is_dir():
            copy_scripts(BENCH / name, out / name)

    stamp = out / "apps" / ".built-from"
    wanted = tree_hash(BENCH / "apps", skip=("node_modules", "build"))
    if not stamp.exists() or stamp.read_text() != wanted:
        subprocess.run(["sh", str(BENCH / "apps" / "build.sh"), str(out / "apps")], check=True)
        stamp.write_text(wanted)
    return 0


if __name__ == "__main__":
    sys.exit(main())
