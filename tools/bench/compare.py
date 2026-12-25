#!/usr/bin/env python3
"""Compare two result files of tools/bench/run.py and apply the limits of bench/limits.toml.

Writes a Markdown report. Exit status: 0 within the limits, 1 a limit is exceeded, 2 the
comparison itself is not valid (a workload failed, results differ, no instruction counts).
"""

import argparse
import json
import math
import sys
import tomllib
from pathlib import Path

PHASES = ("compile", "read", "run", "total")


def percent(base, head):
    return (head / base - 1) * 100 if base else 0.0


def geomean(ratios):
    return math.exp(sum(math.log(r) for r in ratios) / len(ratios)) if ratios else 1.0


def compare(base, head, limits):
    """Returns (rows, group rows, exceeded, errors) for two result dicts."""
    errors, exceeded, rows = [], [], []
    for side, data in (("base", base), ("head", head)):
        if data["counter"] not in ("perf", "perf-instructions"):
            errors.append(f"{side} has no instruction counts (counter: {data['counter']})")
    min_instructions = limits.get("min_instructions", 0)
    group_ratios = {}
    for name in sorted(set(base["workloads"]) | set(head["workloads"])):
        b, h = base["workloads"].get(name), head["workloads"].get(name)
        if b is None or h is None:
            errors.append(f"{name}: only in {'head' if b is None else 'base'}")
            continue
        failed = [f"{side}: {entry['error']}" for side, entry in (("base", b), ("head", h)) if "error" in entry]
        if failed:
            errors.append(f"{name}: " + "; ".join(failed))
            continue
        if b["result"] != h["result"]:
            errors.append(f"{name}: result {h['result']!r}, base has {b['result']!r}")
        group = name.split("/", 1)[0]
        group_limits = limits.get("groups", {}).get(group, {})
        row = {"name": name, "phases": {}}
        for phase in PHASES:
            if phase not in b["phases"] or phase not in h["phases"]:
                continue
            bi, hi = b["phases"][phase]["instructions"], h["phases"][phase]["instructions"]
            change = percent(bi, hi)
            row["phases"][phase] = (bi, hi, change)
            limit = group_limits.get("workload")
            if limit is not None and bi >= min_instructions and change > limit:
                exceeded.append(f"{name}, {phase}: instructions {change:+.2f}% (limit +{limit}%)")
        bt, ht = b["phases"]["total"]["instructions"], h["phases"]["total"]["instructions"]
        if bt:
            group_ratios.setdefault(group, []).append(ht / bt)
        bp, hp = b["memory"]["heap_peak"], h["memory"]["heap_peak"]
        row["heap_peak"] = (bp, hp, percent(bp, hp))
        limit = limits.get("memory", {}).get("heap_peak")
        if limit is not None and row["heap_peak"][2] > limit:
            exceeded.append(f"{name}: peak heap {row['heap_peak'][2]:+.2f}% (limit +{limit}%)")
        rows.append(row)
    groups = []
    for group, ratios in sorted(group_ratios.items()):
        change = (geomean(ratios) - 1) * 100
        limit = limits.get("groups", {}).get(group, {}).get("geomean")
        groups.append((group, len(ratios), change, limit))
        if limit is not None and change > limit:
            exceeded.append(f"{group}: geometric mean of instructions {change:+.2f}% (limit +{limit}%)")
    text = None
    if base.get("text_size") and head.get("text_size"):
        text = (base["text_size"], head["text_size"])
        limit = limits.get("runner", {}).get("text_size_bytes")
        if limit is not None and text[1] - text[0] > limit:
            exceeded.append(f"engine text {text[1] - text[0]:+d} bytes (limit +{limit})")
    return rows, groups, text, exceeded, errors


def check_repeat(head, repeat, tolerance):
    """(errors, differences) for a second run of the same build: what makes it no check at all, and
    the workloads whose total differs."""
    errors, differing = [], []
    if repeat["counter"] != head["counter"]:
        errors.append(f"the repeat run has counter {repeat['counter']}, head has {head['counter']}")
    for name, entry in head["workloads"].items():
        if "error" in entry:
            continue
        again = repeat["workloads"].get(name)
        if again is None or "error" in again:
            errors.append(f"{name}: repeat run: {again['error'] if again else 'missing'}")
            continue
        a, b = entry["phases"]["total"]["instructions"], again["phases"]["total"]["instructions"]
        if abs(percent(a, b)) > tolerance:
            differing.append(f"{name}: two runs of head differ by {percent(a, b):+.4f}% (tolerance {tolerance}%)")
    return errors, differing


def report(rows, groups, text, exceeded, errors, base, head):
    """The Markdown report."""
    out = ["# Benchmark comparison", ""]
    out.append(f"Counter: {head['counter']} on {head['machine']}, address randomisation "
               f"{head['address_randomisation']}. Changes are head against base, in instructions.")
    out.append("")
    if errors:
        out += ["**The comparison is not valid:**", ""] + [f"- {e}" for e in errors] + [""]
    if exceeded:
        out += ["**Over the limits:**", ""] + [f"- {e}" for e in exceeded] + [""]
    elif not errors:
        out += ["Everything is within the limits.", ""]
    out += ["| group | workloads | geometric mean | limit |", "|---|---|---|---|"]
    for group, count, change, limit in groups:
        out.append(f"| {group} | {count} | {change:+.2f}% | {'+%s%%' % limit if limit is not None else ''} |")
    if text:
        out += ["", f"Engine text: {text[0]} to {text[1]} bytes ({text[1] - text[0]:+d})."]
    out += ["", "| workload | total, M instructions | total | compile | run | read | peak heap |", "|---|---|---|---|---|---|---|"]
    for row in rows:
        cells = [row["name"], f"{row['phases']['total'][1] / 1e6:.1f}" if "total" in row["phases"] else ""]
        for phase in ("total", "compile", "run", "read"):
            cells.append(f"{row['phases'][phase][2]:+.2f}%" if phase in row["phases"] else "")
        cells.append(f"{row['heap_peak'][2]:+.2f}%")
        out.append("| " + " | ".join(cells) + " |")
    return "\n".join(out) + "\n"


def extremes(changes):
    """The cells for the largest increase and decrease of (change, name) pairs; empty below 0.005%."""
    cells = []
    for change, name in (max(changes, default=(0, "")), min(changes, default=(0, ""))):
        cells.append(f"{name} {change:+.2f}%" if abs(change) >= 0.005 else "")
    return cells


def folded(title, items, most=40):
    out = [f"<details><summary>{title} ({len(items)})</summary>", ""] + [f"- {item}" for item in items[:most]]
    if len(items) > most:
        out.append(f"- and {len(items) - most} more")
    return out + ["", "</details>", ""]


def summary(rows, groups, text, exceeded, errors, limits, head, notes):
    """The short Markdown summary, for a pull request comment."""
    state = "the comparison is not valid" if errors else f"{len(exceeded)} over the limits" if exceeded else "within the limits"
    out = [f"### Benchmarks: {state}", ""]
    out += ["| | change | limit | largest increase | largest decrease |", "|---|---|---|---|---|"]
    for group, count, change, limit in groups:
        totals = [(row["phases"]["total"][2], row["name"].split("/", 1)[-1]) for row in rows
                  if row["name"].split("/", 1)[0] == group and "total" in row["phases"]]
        cells = [f"{group}, instructions ({count})", f"{change:+.2f}%", f"+{limit}%" if limit is not None else ""]
        out.append("| " + " | ".join(cells + extremes(totals)) + " |")
    if rows:
        change = (geomean([row["heap_peak"][1] / row["heap_peak"][0] for row in rows if row["heap_peak"][0]]) - 1) * 100
        limit = limits.get("memory", {}).get("heap_peak")
        cells = [f"peak heap ({len(rows)})", f"{change:+.2f}%", f"+{limit}% each" if limit is not None else ""]
        out.append("| " + " | ".join(cells + extremes([(row["heap_peak"][2], row["name"]) for row in rows])) + " |")
    if text:
        limit = limits.get("runner", {}).get("text_size_bytes")
        out.append(f"| engine text | {text[1] - text[0]:+d} bytes | {'+%d bytes' % limit if limit is not None else ''} | | |")
    out += ["", f"Instructions on {head['machine']}, head against base. A group's change is the geometric mean over its workloads.", ""]
    if errors:
        out += folded("Not valid", errors)
    if exceeded:
        out += folded("Over the limits", exceeded)
    return "\n".join(out + notes + [""] if notes else out)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("base", type=Path)
    parser.add_argument("head", type=Path)
    parser.add_argument("--limits", required=True, type=Path)
    parser.add_argument("--out", type=Path, help="write the report here as well as to stdout")
    parser.add_argument("--summary", type=Path, help="write the short summary for a pull request comment here")
    parser.add_argument("--repeat", type=Path, help="a second run of head, to check that counts repeat")
    parser.add_argument("--repeat-tolerance", type=float, default=0.01, help="in percent")
    args = parser.parse_args()

    base, head = json.loads(args.base.read_text()), json.loads(args.head.read_text())
    with open(args.limits, "rb") as f:
        limits = tomllib.load(f)
    rows, groups, text, exceeded, errors = compare(base, head, limits)
    notes = []
    if args.repeat:
        failed, differing = check_repeat(head, json.loads(args.repeat.read_text()), args.repeat_tolerance)
        errors += failed
        # With address randomisation on, counts vary by up to about 0.2% between runs.
        if head["address_randomisation"] == "off":
            errors += differing
        elif differing:
            notes.append(f"{len(differing)} workloads differ by more than {args.repeat_tolerance}% between two runs "
                         "of head: address randomisation is on, so small changes below are not reliable.")
    text_report = report(rows, groups, text, exceeded, errors, base, head)
    if notes:
        text_report += "\n" + "\n".join(notes) + "\n"
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text_report)
    if args.summary:
        args.summary.parent.mkdir(parents=True, exist_ok=True)
        args.summary.write_text(summary(rows, groups, text, exceeded, errors, limits, head, notes))
    sys.stdout.write(text_report)
    return 2 if errors else 1 if exceeded else 0


if __name__ == "__main__":
    sys.exit(main())
