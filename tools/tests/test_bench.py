import contextlib
import io
import json
import re
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "bench"))

import bmf  # noqa: E402
import compare  # noqa: E402
import fetch  # noqa: E402
import run  # noqa: E402


def phase(instructions):
    return {"instructions": instructions, "cycles": 0, "cpu_ns": 0}


def entry(compile_, run_, heap_peak=1000, result="ok"):
    return {
        "counter": "perf",
        "phases": {"compile": phase(compile_), "run": phase(run_), "total": phase(compile_ + run_)},
        "memory": {"heap_peak": heap_peak, "objects": 5, "bytecode_size": 7},
        "result": result,
    }


def results(workloads, text_size=100000, randomisation="off"):
    return {"counter": "perf", "machine": "aarch64", "address_randomisation": randomisation, "text_size": text_size,
            "workloads": workloads}


LIMITS = {
    "min_instructions": 1000,
    "groups": {"apps": {"workload": 0.5, "geomean": 0.2}, "octane": {"workload": 1.5, "geomean": 0.5}},
    "memory": {"heap_peak": 1.0},
    "runner": {"text_size_bytes": 2048},
}


class CompareTests(unittest.TestCase):
    def compare(self, base, head):
        return compare.compare(results(base), results(head), LIMITS)

    def test_equal_runs_are_within_the_limits(self):
        w = {"apps/a": entry(10000, 90000), "octane/b": entry(10000, 90000)}
        rows, groups, text, exceeded, errors = self.compare(w, w)
        self.assertEqual((exceeded, errors), ([], []))
        self.assertEqual([g[0] for g in groups], ["apps", "octane"])
        self.assertEqual(len(rows), 2)

    def test_a_phase_over_the_workload_limit_is_reported(self):
        exceeded = self.compare({"apps/a": entry(10000, 100000)}, {"apps/a": entry(10000, 100600)})[3]
        self.assertTrue(any("apps/a, run" in e for e in exceeded), exceeded)

    def test_a_tripwire_group_has_a_wider_limit(self):
        base, head = {"octane/b": entry(10000, 100000)}, {"octane/b": entry(10000, 100600)}
        self.assertEqual(self.compare(base, head)[3], ["octane: geometric mean of instructions +0.55% (limit +0.5%)"])

    def test_a_small_phase_is_not_limited(self):
        base, head = {"apps/a": entry(500, 1000000)}, {"apps/a": entry(600, 1000000)}
        self.assertEqual(self.compare(base, head)[3], [])

    def test_the_group_mean_has_its_own_limit(self):
        base = {f"apps/{i}": entry(10000, 100000) for i in range(4)}
        head = {f"apps/{i}": entry(10000, 100400) for i in range(4)}
        exceeded = self.compare(base, head)[3]
        self.assertEqual(len(exceeded), 1)
        self.assertIn("apps: geometric mean", exceeded[0])

    def test_an_improvement_is_never_over_a_limit(self):
        self.assertEqual(self.compare({"apps/a": entry(10000, 100000)}, {"apps/a": entry(10000, 50000)})[3], [])

    def test_peak_heap_and_text_size_are_limited(self):
        base, head = results({"apps/a": entry(10000, 100000)}), results({"apps/a": entry(10000, 100000, 1020)}, 103000)
        exceeded = compare.compare(base, head, LIMITS)[3]
        self.assertEqual(len(exceeded), 2)
        self.assertIn("peak heap +2.00%", exceeded[0])
        self.assertIn("engine text +3000 bytes", exceeded[1])

    def test_a_different_result_makes_the_comparison_invalid(self):
        errors = self.compare({"apps/a": entry(1, 2)}, {"apps/a": entry(1, 2, result="other")})[4]
        self.assertEqual(len(errors), 1)
        self.assertIn("result 'other'", errors[0])

    def test_a_failed_or_missing_workload_makes_the_comparison_invalid(self):
        errors = self.compare({"apps/a": entry(1, 2), "apps/b": entry(1, 2)}, {"apps/a": {"error": "exit status 1"}})[4]
        self.assertEqual(len(errors), 2)

    def test_results_without_instruction_counts_are_invalid(self):
        base = results({"apps/a": entry(1, 2)})
        head = dict(base, counter="none")
        self.assertIn("head has no instruction counts", compare.compare(base, head, LIMITS)[4][0])

    def test_repeat_check(self):
        head, again = results({"apps/a": entry(10000, 100000)}), results({"apps/a": entry(10000, 100100)})
        self.assertEqual(compare.check_repeat(head, head, 0.01), ([], []))
        self.assertEqual([len(part) for part in compare.check_repeat(head, again, 0.01)], [0, 1])

    def test_a_repeat_run_that_failed_is_an_error(self):
        head = results({"apps/a": entry(10000, 100000), "apps/b": entry(10000, 100000)})
        again = results({"apps/a": {"error": "exit status 1"}})
        errors, differing = compare.check_repeat(head, again, 0.01)
        self.assertEqual(errors, ["apps/a: repeat run: exit status 1", "apps/b: repeat run: missing"])
        self.assertEqual(differing, [])
        again = results({"apps/a": entry(10000, 100000), "apps/b": entry(10000, 100000)})
        again["counter"] = "none"
        self.assertEqual(len(compare.check_repeat(head, again, 0.01)[0]), 1)

    def test_the_report_names_what_is_over_the_limits(self):
        base, head = results({"apps/a": entry(10000, 100000)}), results({"apps/a": entry(10000, 100600)})
        text = compare.report(*compare.compare(base, head, LIMITS), base, head)
        self.assertIn("**Over the limits:**", text)
        self.assertIn("| apps/a | 0.1 | +0.55% | +0.00% | +0.60% |  | +0.00% |", text)

    def test_the_summary_has_the_key_changes(self):
        base = results({"apps/a": entry(10000, 100000), "apps/b": entry(10000, 100000, heap_peak=2000)})
        head = results({"apps/a": entry(10000, 100600), "apps/b": entry(10000, 99000, heap_peak=1000)}, text_size=100100)
        text = compare.summary(*compare.compare(base, head, LIMITS), LIMITS, head, [])
        self.assertIn("### Benchmarks: 2 over the limits", text)
        self.assertIn("| apps, instructions (2) | -0.18% | +0.2% | a +0.55% | b -0.91% |", text)
        self.assertIn("| peak heap (2) | -29.29% | +1.0% each |  | apps/b -50.00% |", text)
        self.assertIn("| engine text | +100 bytes | +2048 bytes | | |", text)
        self.assertIn("<details><summary>Over the limits (2)</summary>", text)
        same = compare.summary(*compare.compare(base, base, LIMITS), LIMITS, base, [])
        self.assertIn("### Benchmarks: within the limits", same)
        self.assertNotIn("<details>", same)

    def test_main_exit_status(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            (d / "base.json").write_text(json.dumps(results({"apps/a": entry(10000, 100000)})))
            (d / "head.json").write_text(json.dumps(results({"apps/a": entry(10000, 100600)})))
            argv = sys.argv
            try:
                sys.argv = ["compare.py", str(d / "base.json"), str(d / "head.json"), "--limits",
                            str(ROOT / "bench" / "limits.toml"), "--out", str(d / "report.md")]
                with contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(compare.main(), 1)
                    sys.argv[2] = str(d / "base.json")
                    self.assertEqual(compare.main(), 0)
            finally:
                sys.argv = argv
            self.assertIn("Everything is within the limits.", (d / "report.md").read_text())


class RunTests(unittest.TestCase):
    def test_summarize_sums_phases_by_kind(self):
        phases = [
            {"name": "compile:a.js", "instructions": 10, "cycles": 1, "cpu_ns": 1},
            {"name": "read:a.js", "instructions": 3, "cycles": 1, "cpu_ns": 1},
            {"name": "eval:a.js", "instructions": 20, "cycles": 1, "cpu_ns": 1},
            {"name": "compile:b.js", "instructions": 5, "cycles": 1, "cpu_ns": 1},
            {"name": "eval:b.js", "instructions": 7, "cycles": 1, "cpu_ns": 1},
            {"name": "call:mount", "instructions": 100, "cycles": 1, "cpu_ns": 1},
        ]
        summary = run.summarize(phases)
        self.assertEqual({k: v["instructions"] for k, v in summary.items()},
                         {"compile": 15, "read": 3, "run": 127, "total": 142})

    def test_a_bytecode_run_without_the_counter_is_an_error(self):
        script = ("#!/bin/sh\ncase \"$*\" in *--from-bytecode*) c=none r=0;; *) c=perf r=7;; esac\n"
                  "echo \"{\\\"counter\\\": \\\"$c\\\", \\\"phases\\\": [{\\\"name\\\": \\\"read:a.js\\\", "
                  "\\\"instructions\\\": $r, \\\"cycles\\\": 0, \\\"cpu_ns\\\": 1}], \\\"memory\\\": {}, \\\"result\\\": \\\"ok\\\"}\"\n")
        with tempfile.TemporaryDirectory() as d:
            runner = Path(d) / "runner"
            runner.write_text(script)
            runner.chmod(0o755)
            workload = {"name": "apps/a", "files": ["a.js"], "bytecode": True}
            self.assertIn("counter 'none'", run.run_one(runner, d, workload, [])["error"])
            self.assertNotIn("error", run.run_one(runner, d, dict(workload, bytecode=False), []))

    def test_command(self):
        workload = {"name": "kernels/k", "files": ["k.js", "h.js"], "strings": {"__only": "k"}, "numbers": {"__reps": 2},
                    "calls": ["run"]}
        self.assertEqual(run.command("runner", workload, from_bytecode=True),
                         ["runner", "--from-bytecode", "-D", "__only=k", "-N", "__reps=2", "k.js", "h.js", "-c", "run",
                          "--result", "__check"])

    def test_the_suite_file_is_well_formed(self):
        workloads = run.load_suite(ROOT / "bench" / "suite.toml")
        self.assertGreater(len(workloads), 20)
        groups = {w["name"].split("/")[0] for w in workloads}
        with open(ROOT / "bench" / "limits.toml", "rb") as f:
            limits = tomllib.load(f)
        self.assertEqual(groups, set(limits["groups"]))
        for w in workloads:
            self.assertIn("expect", w, w["name"])

    def test_a_suite_with_a_duplicate_name_is_refused(self):
        with tempfile.NamedTemporaryFile("w", suffix=".toml") as f:
            f.write('[[workload]]\nname = "a/b"\nfiles = ["x.js"]\n[[workload]]\nname = "a/b"\nfiles = ["x.js"]\n')
            f.flush()
            with self.assertRaises(ValueError):
                run.load_suite(f.name)


class BmfTests(unittest.TestCase):
    def test_convert(self):
        data = results({"apps/a": entry(10, 90), "apps/broken": {"error": "x"}}, text_size=1234)
        out = bmf.convert(data)
        self.assertEqual(sorted(out), ["apps/a", "engine/text"])
        total = [r for r in out["apps/a"] if r["parameters"]["phase"] == "total"][0]
        self.assertEqual(total["measures"], {"instructions": {"value": 100}, "heap-peak": {"value": 1000},
                                             "heap-objects": {"value": 5}, "bytecode-size": {"value": 7}})
        compile_ = [r for r in out["apps/a"] if r["parameters"]["phase"] == "compile"][0]
        self.assertEqual(compile_["measures"], {"instructions": {"value": 10}})
        self.assertEqual(compile_["parameters"], {"group": "apps", "phase": "compile", "config": "default"})
        self.assertEqual(out["engine/text"][0]["measures"], {"text-size": {"value": 1234}})

    def test_thresholds_follow_the_limits(self):
        options = bmf.thresholds(LIMITS, results({}, text_size=1024000), 8)
        groups = [options[i:i + 12] for i in range(0, len(options), 12)]
        self.assertEqual([(g[1], g[5], g[11]) for g in groups],
                         [("instructions", '{"group": "apps"}', "0.005000"), ("instructions", '{"group": "octane"}', "0.015000"),
                          ("heap-peak", "_", "0.010000"), ("text-size", "_", "0.002000")])
        for g in groups:
            self.assertEqual(g[0::2], ["--threshold-measure", "--threshold-metric", "--threshold-parameters",
                                       "--threshold-test", "--threshold-max-sample-size", "--threshold-upper-boundary"])
            self.assertEqual((g[3], g[7], g[9]), ("value", "percentage", "8"))


class FetchTests(unittest.TestCase):
    def test_the_lock_file_is_well_formed(self):
        entries = fetch.read_lock(ROOT / "bench" / "corpus.lock")
        self.assertEqual([e[0] for e in entries], ["octane"])

    def test_a_short_commit_is_refused(self):
        with tempfile.NamedTemporaryFile("w") as f:
            f.write("octane https://example.org/x.git 570ad1c\n")
            f.flush()
            with self.assertRaises(ValueError):
                fetch.read_lock(Path(f.name))


class BuildFlagTests(unittest.TestCase):
    def test_build_sh_has_the_flags_and_files_of_build_rs(self):
        build_rs = (ROOT / "servo-quickjs" / "build.rs").read_text()
        build_sh = (ROOT / "bench" / "build.sh").read_text()
        for define in ("_GNU_SOURCE", "CONFIG_VERSION", "JS_NAN_BOX_CHECK_POINTERS"):
            self.assertIn(f'.define("{define}"', build_rs)
            self.assertIn(f"-D{define}", build_sh)
        self.assertIn('.flag_if_supported("-fwrapv")', build_rs)
        self.assertIn("-fwrapv", build_sh)
        files = re.findall(r'"(\w+\.c)",', build_rs.split(".files(", 1)[1].split(")", 1)[0])
        self.assertEqual(len(files), 5)
        for name in files:
            self.assertIn(f"$engine/{name}", build_sh)


if __name__ == "__main__":
    unittest.main()
