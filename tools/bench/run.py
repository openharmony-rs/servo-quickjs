#!/usr/bin/env python3
"""Run the benchmark suite with one runner binary and write the results as JSON.

Every workload of the suite file runs once in a fresh process, in the corpus directory, with
address randomisation off where the system allows it. See HACKING.md, "Benchmarks".
"""

import argparse
import concurrent.futures
import json
import os
import platform
import subprocess
import sys
import tomllib
from pathlib import Path

RESULT_FUNCTION = "__check"
COSTS = ("instructions", "cycles", "cpu_ns")


def load_suite(path):
    """The workloads of a suite file, checked for the keys the runner needs."""
    with open(path, "rb") as f:
        suite = tomllib.load(f)
    workloads = suite.get("workload", [])
    names = set()
    for w in workloads:
        if "name" not in w or "/" not in w["name"]:
            raise ValueError(f"{path}: a workload needs a name of the form group/name")
        if w["name"] in names:
            raise ValueError(f"{path}: {w['name']} is listed twice")
        names.add(w["name"])
        if not w.get("files"):
            raise ValueError(f"{path}: {w['name']} lists no files")
    return workloads


def command(runner, workload, from_bytecode=False):
    """The runner's command line for one workload."""
    cmd = [str(runner)]
    if from_bytecode:
        cmd.append("--from-bytecode")
    for name, value in workload.get("strings", {}).items():
        cmd += ["-D", f"{name}={value}"]
    for name, value in workload.get("numbers", {}).items():
        cmd += ["-N", f"{name}={value}"]
    cmd += workload["files"]
    for call in workload.get("calls", []):
        cmd += ["-c", call]
    cmd += ["--result", RESULT_FUNCTION]
    return cmd


def summarize(phases):
    """Sum the runner's phases into compile, read, run and total."""
    out = {}
    for phase in phases:
        kind = phase["name"].split(":", 1)[0]
        key = {"compile": "compile", "read": "read", "eval": "run", "call": "run"}[kind]
        for name in (key, "total"):
            if name == "total" and key == "read":
                continue
            entry = out.setdefault(name, dict.fromkeys(COSTS, 0))
            for cost in COSTS:
                entry[cost] += phase[cost]
    return out


def run_one(runner, corpus, workload, prefix):
    """Run one workload; returns its entry of the results, or an entry with "error"."""

    def invoke(from_bytecode):
        proc = subprocess.run(prefix + command(runner, workload, from_bytecode), cwd=corpus, capture_output=True,
                              text=True, check=False)
        if proc.returncode != 0:
            raise RuntimeError(f"exit status {proc.returncode}: {proc.stderr.strip()[-2000:]}")
        return json.loads(proc.stdout.strip().splitlines()[-1])

    try:
        data = invoke(False)
        entry = {"counter": data["counter"], "phases": summarize(data["phases"]), "memory": data["memory"],
                 "result": data["result"]}
        if workload.get("bytecode"):
            warm = invoke(True)
            if warm["result"] != data["result"]:
                raise RuntimeError("the result from bytecode differs")
            if warm["counter"] != data["counter"]:
                raise RuntimeError(f"the run from bytecode has counter {warm['counter']!r}, the first {data['counter']!r}")
            entry["phases"]["read"] = summarize(warm["phases"])["read"]
        expect = workload.get("expect")
        if expect is not None and data["result"] != expect:
            raise RuntimeError(f"result {data['result']!r}, expected {expect!r}")
        return entry
    except (RuntimeError, ValueError, KeyError, IndexError, OSError) as e:
        return {"error": str(e)}


def aslr_prefix():
    """The command prefix that switches address randomisation off, or [] where that is refused.

    -L selects the legacy layout, which maps memory below 2**47 on arm64 Linux with 48-bit addresses."""
    prefix = ["setarch", platform.machine(), "-R", "-L"]
    try:
        ok = subprocess.run(prefix + ["true"], capture_output=True, check=False).returncode == 0
    except OSError:
        ok = False
    return prefix if ok else []


def run_suite(runner, corpus, workloads, jobs, prefix):
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        entries = pool.map(lambda w: run_one(runner, corpus, w, prefix), workloads)
        return {w["name"]: entry for w, entry in zip(workloads, entries)}


def table(results):
    """The results as lines of text: instructions in millions, or CPU time in ms without counters."""
    lines = [f"{'workload':28} {'total':>10} {'compile':>10} {'run':>10} {'read':>10} {'peak heap':>10}"]
    for name, entry in results.items():
        if "error" in entry:
            lines.append(f"{name:28} failed")
            continue
        cost, scale = ("cpu_ns", 1e6) if entry["counter"] == "none" else ("instructions", 1e6)
        cells = [f"{entry['phases'][p][cost] / scale:10.1f}" if p in entry["phases"] else " " * 10
                 for p in ("total", "compile", "run", "read")]
        lines.append(f"{name:28} {' '.join(cells)} {entry['memory']['heap_peak'] / 1e6:8.1f} M")
    return lines


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--runner", required=True, type=Path)
    parser.add_argument("--corpus", required=True, type=Path)
    parser.add_argument("--suite", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--filter", default="", help="only workloads whose name contains this")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 1)
    parser.add_argument("--wrapper", default="", help="command to run the runner under, e.g. an emulator")
    parser.add_argument("--table", action="store_true", help="print the results as a table")
    args = parser.parse_args()

    workloads = [w for w in load_suite(args.suite) if args.filter in w["name"]]
    prefix = aslr_prefix() + args.wrapper.split()
    results = run_suite(args.runner.resolve(), args.corpus, workloads, args.jobs, prefix)
    counters = {entry["counter"] for entry in results.values() if "counter" in entry}
    text_size = Path(str(args.runner) + ".text-size")
    out = {
        "counter": counters.pop() if len(counters) == 1 else "mixed" if counters else "none",
        "machine": platform.machine(),
        "address_randomisation": "off" if "setarch" in prefix else "on",
        "text_size": int(text_size.read_text()) if text_size.exists() else None,
        "workloads": results,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(out, indent=1) + "\n")
    if args.table:
        print("\n".join(table(results)))
        print("instructions in millions" if out["counter"] != "none" else "CPU time in ms: no hardware counters")
    failed = {name: entry["error"] for name, entry in results.items() if "error" in entry}
    for name, error in failed.items():
        print(f"{name}: {error}", file=sys.stderr)
    print(f"{len(results) - len(failed)} of {len(results)} workloads ran, counter: {out['counter']}, "
          f"address randomisation {out['address_randomisation']}", file=sys.stderr)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
