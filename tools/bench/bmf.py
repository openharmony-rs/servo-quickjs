#!/usr/bin/env python3
"""Convert a result file of tools/bench/run.py to Bencher Metric Format, on stdout.

With --thresholds, print instead the `bencher run` options, one a line, that give Bencher the limits
of bench/limits.toml, so that its plots and alerts use the boundaries of tools/bench/compare.py.
"""

import argparse
import json
import sys
import tomllib
from pathlib import Path

MEMORY_MEASURES = {"heap_peak": "heap-peak", "objects": "heap-objects", "bytecode_size": "bytecode-size"}


def convert(results, config="default"):
    """One benchmark per workload, one entry per phase; the total also carries the heap counters."""
    out = {}
    for name, entry in sorted(results["workloads"].items()):
        if "error" in entry:
            continue
        rows = []
        for phase, costs in sorted(entry["phases"].items()):
            measures = {"instructions": {"value": costs["instructions"]}}
            if phase == "total":
                for key, measure in MEMORY_MEASURES.items():
                    measures[measure] = {"value": entry["memory"][key]}
            rows.append({"parameters": {"group": name.split("/", 1)[0], "phase": phase, "config": config},
                         "measures": measures})
        out[name] = rows
    if results.get("text_size"):
        out["engine/text"] = [{"parameters": {"config": config}, "measures": {"text-size": {"value": results["text_size"]}}}]
    return out


def thresholds(limits, results, max_sample_size):
    """The options for one percentage threshold per limit: instructions by group, peak heap, engine text.

    Bencher has no equivalent of the group means and of `min_instructions`, and its boundary for the
    engine text is the byte limit as a share of this run's size."""
    found = [("instructions", json.dumps({"group": group}), entry["workload"] / 100)
             for group, entry in sorted(limits.get("groups", {}).items()) if "workload" in entry]
    if "heap_peak" in limits.get("memory", {}):
        found.append(("heap-peak", "_", limits["memory"]["heap_peak"] / 100))
    if "text_size_bytes" in limits.get("runner", {}) and results.get("text_size"):
        found.append(("text-size", "_", limits["runner"]["text_size_bytes"] / results["text_size"]))
    options = []
    for measure, parameters, boundary in found:
        options += ["--threshold-measure", measure, "--threshold-metric", "value", "--threshold-parameters", parameters,
                    "--threshold-test", "percentage", "--threshold-max-sample-size", str(max_sample_size),
                    "--threshold-upper-boundary", f"{boundary:.6f}"]
    return options


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("results", type=Path)
    parser.add_argument("--config", default="default")
    parser.add_argument("--thresholds", type=Path, metavar="LIMITS", help="print the threshold options for this limits file")
    parser.add_argument("--max-sample-size", type=int, default=1, help="how many earlier runs a threshold compares with")
    args = parser.parse_args()
    results = json.loads(args.results.read_text())
    if args.thresholds:
        with open(args.thresholds, "rb") as f:
            print("\n".join(thresholds(tomllib.load(f), results, args.max_sample_size)))
        return 0
    json.dump(convert(results, args.config), sys.stdout, indent=1)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
