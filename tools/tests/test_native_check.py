import os
import re
import shlex
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "qjs-native"))

import check  # noqa: E402

PROGRAMS = ROOT / "servo-quickjs" / "tests" / "native"


class ProgramsTest(unittest.TestCase):
    def test_suite_kernels_run_from_bench_with_their_globals_and_result(self):
        progs = check.programs(ROOT / "bench" / "suite.toml", "kernels/", None)
        self.assertTrue(progs)
        png = next(p for p in progs if p["name"] == "kernels/png_unfilter")
        self.assertEqual(png["cwd"], ROOT / "bench")
        self.assertEqual(png["args"], ["-D", "__only=png_unfilter", "-N", "__reps=1", "kernels/kernels.js",
                                       "kernels/harness.js", "-c", "run", "--result", "__check"])
        self.assertEqual(png["expect"], "png_unfilter=7738638/7738638")
        self.assertTrue(all(p["name"].startswith("kernels/") for p in progs))

    def test_manifest_numbers_go_to_the_profile_and_the_other_runs(self):
        with tempfile.TemporaryDirectory() as d:
            manifest = Path(d) / "programs.toml"
            manifest.write_text('[[program]]\nname = "a"\nfiles = ["p.js", "a.js"]\n'
                                'profile = { __mode = 0 }\nrun = { __mode = 1 }\n')
            suite = Path(d) / "suite.toml"
            suite.write_text("")
            (p,) = check.programs(suite, "kernels/", manifest)
        self.assertEqual(p["name"], "native/a")
        self.assertEqual(p["args"], ["p.js", "a.js"])
        self.assertEqual(p["profile_args"], ["-N", "__mode=0"])
        self.assertEqual(p["run_args"], ["-N", "__mode=1"])

    def test_manifest_numbers_and_texts_go_to_every_run_and_bounds_default(self):
        with tempfile.TemporaryDirectory() as d:
            manifest = Path(d) / "programs.toml"
            (Path(d) / "gen.js").write_text("(function (s) { return s; })")
            manifest.write_text('max_left = 0.5\n'
                                '[[program]]\nname = "a"\nfiles = ["a.js"]\nnumbers = { __seed = 3 }\n'
                                'texts = { __gen = "gen.js" }\nmax_left = 0.9\ninlining_only = true\n'
                                'breakpoints = true\n'
                                '[[program]]\nname = "b"\nfiles = ["b.js"]\n')
            suite = Path(d) / "suite.toml"
            suite.write_text("")
            a, b = check.programs(suite, "kernels/", manifest)
        self.assertEqual(a["args"], ["-N", "__seed=3", "-D", "__gen=(function (s) { return s; })", "a.js"])
        self.assertEqual((a["max_left"], a["inlining_only"], a["breakpoints"]), (0.9, True, True))
        self.assertEqual((b["max_left"], b["inlining_only"], b["breakpoints"]), (0.5, False, False))

    def test_a_bound_on_returns_that_cannot_fail_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            manifest = Path(d) / "programs.toml"
            manifest.write_text('[[program]]\nname = "a"\nfiles = ["a.js"]\nmax_left = 1.0\n')
            suite = Path(d) / "suite.toml"
            suite.write_text("")
            with self.assertRaisesRegex(ValueError, "native/a: max_left = 1.0"):
                check.programs(suite, "kernels/", manifest)

    def test_runs_take_the_counters_and_the_functions_that_found_code_out_of_the_output(self):
        prog = {"args": ["-c", "echo 'native: attached=1 entered=5 left=1 dropped=0 handed_over=2 ran=4' >&2; "
                               "echo 'native attached: 00000000000000ab f.js:1:1 f' >&2; echo out >&2; "
                               "echo 'native ran: 00000000000000ab f.js:1:1 f' >&2; "
                               "echo 'native ran: 00000000000000cd <host>:2:13 get x' >&2; "
                               "echo 'native: attached=0 entered=1 left=0 dropped=0 handed_over=0 ran=1' >&2"],
                "cwd": ROOT}
        r = check.run("/bin/sh", prog, [], {}, 10)
        self.assertEqual(r["stderr"], "out\n")
        self.assertEqual(r["stats"], [1, 6, 1, 0, 2, 5])
        self.assertEqual(r["attached"], {"00000000000000ab"})
        self.assertEqual(r["ran"], {("00000000000000ab", "f.js"), ("00000000000000cd", "<host>")})
        self.assertIsNone(r["kernel_runs"])
        prog["args"][1] = "echo 'native kernels: runs=3' >&2; echo out >&2"
        r = check.run("/bin/sh", prog, [], {}, 10)
        self.assertEqual((r["stderr"], r["kernel_runs"]), ("out\n", 3))

    def test_only_whole_lines_of_counters_and_traces_leave_the_output_that_is_compared(self):
        traces = ("native: attached=1 entered=5 left=1 dropped=0 handed_over=2 ran=4\n"
                  "native attached: 00000000000000ab f.js:1:1 f\nnative ran: 00000000000000cd <host>:2:13 get x\n"
                  "native kernels: runs=3\n")
        self.assertEqual(check.program_output("a\n" + traces + "\nb"), "a\n\nb")
        for like in ("native ran: x", "native ran: 00000000000000ab f", "native attached: ab f.js:1:1 f",
                     "native: attached=1", " native kernels: runs=3", "native kernels: runs=3 "):
            self.assertEqual(check.program_output(f"{like}\n{traces}"), f"{like}\n")
        # blank lines, line ends and a missing last one are compared
        outputs = ["", "\n", "a", "a\n", "a\n\n", "a\r\n", "\na"]
        self.assertEqual(len({check.program_output(o + traces) for o in outputs}), len(outputs))
        prog = {"args": ["-c", "printf \"$0\" >&2"], "cwd": ROOT}
        for limit in (None, 1000):
            self.assertEqual([check.run("/bin/sh", {**prog, "args": [*prog["args"], o]}, [], {}, 10, limit)["stderr"]
                              for o in outputs], outputs)

    def test_a_run_takes_the_variables_of_the_tier_only_from_its_own_environment(self):
        prog = {"args": ["-c", 'echo "$QJS_NATIVE,$QJS_NATIVE_TRACE,$QJS_CALL_INLINING,$QJS_NATIVE_KERNELS,'
                               '$ASAN_OPTIONS,$OTHER" >&2'], "cwd": ROOT}
        ambient = {"QJS_NATIVE": "1", "QJS_NATIVE_TRACE": "1", "QJS_CALL_INLINING": "1", "QJS_NATIVE_KERNELS": "1",
                   "ASAN_OPTIONS": "x", "OTHER": "o"}
        with mock.patch.dict(os.environ, ambient):
            self.assertEqual(check.run("/bin/sh", prog, [], {}, 10)["stderr"], ",,,0,detect_leaks=1,o\n")
            self.assertEqual(check.run("/bin/sh", prog, [], {"QJS_NATIVE_TRACE": "attached", "QJS_NATIVE_KERNELS": "1"},
                                       10)["stderr"], ",attached,,1,detect_leaks=1,o\n")

    def test_a_bounded_run_reads_what_a_run_reads_and_nothing_of_too_much_output(self):
        prog = {"args": ["-c", "printf '{\"result\": 1}\\r\\n' ; echo 'native: attached=1 entered=5 left=1 dropped=0 "
                               "handed_over=2 ran=4' >&2; printf 'out\\r\\n\\xff' >&2; exit 3"], "cwd": ROOT}
        r = check.run("/bin/sh", prog, [], {}, 10)
        self.assertEqual((r["status"], r["result"], r["stats"]), (3, 1, [1, 5, 1, 0, 2, 4]))
        self.assertEqual(check.run("/bin/sh", prog, [], {}, 10, 1000), r)
        prog["args"][1] = "yes 0123456789 | head -c 100001 >&2"
        r = check.run("/bin/sh", prog, [], {}, 10, 100000)
        self.assertEqual((r["status"], r["stderr"], r["stats"]), ("too much output", "", None))
        self.assertEqual(check.run("/bin/sh", prog, [], {}, 10, 100001)["status"], 0)

    def test_the_kernel_runs_where_it_applies_and_the_native_code_of_its_function_elsewhere(self):
        prog = {"kernel": "../k.js:9:5"}
        translated = [("00000000000000ab", ".._k.js:9:5 "), ("00000000000000cd", ".._k.js:9:50 "),
                      ("00000000000000ef", "a.js:2:1 main")]
        kernel = {"kernel_runs": 4, "ran": {("00000000000000ef", "a.js")}}
        native = {"kernel_runs": 0, "ran": {("00000000000000ab", ".._k.js"), ("00000000000000ef", "a.js")}}
        self.assertIsNone(check.kernel_failure(prog, kernel, translated, True, False))
        self.assertIsNone(check.kernel_failure(prog, native, translated, False, True))
        self.assertIsNone(check.kernel_failure(prog, native, translated, False, None))
        self.assertIn("did not run", check.kernel_failure(prog, {**kernel, "kernel_runs": 0}, translated, True, False))
        self.assertIn("ran 4 times", check.kernel_failure(prog, kernel, translated, False, None))
        self.assertIn("9:5 ran", check.kernel_failure(prog, {**native, "kernel_runs": 1}, translated, True, False))
        self.assertIn("9:5 did not run", check.kernel_failure(prog, {**kernel, "kernel_runs": 0}, translated,
                                                              False, True))
        other = {"kernel_runs": 0, "ran": {("00000000000000cd", ".._k.js")}}
        self.assertIn("9:5 did not run", check.kernel_failure(prog, other, translated, False, True))
        self.assertIn("no count", check.kernel_failure(prog, {**native, "kernel_runs": None}, translated, False, None))

    def test_native_code_of_the_program_itself_has_to_run(self):
        prog = {"common": {"prelude.js"}}
        own = {("00000000000000ab", "a.js")}
        common = {("00000000000000cd", "prelude.js"), ("00000000000000ef", "<host>")}
        self.assertIsNone(check.activity_failure(prog, [1, 10, 2, 0, 0, 8], own | common, True, 0.25))
        self.assertIn("not entered", check.activity_failure(prog, [1, 0, 0, 0, 0, 0], set(), False, None))
        self.assertIn("all refused", check.activity_failure(prog, [1, 10, 0, 0, 0, 0], set(), True, None))
        self.assertIsNone(check.activity_failure(prog, [1, 10, 0, 0, 0, 0], set(), False, None))
        self.assertIn("own functions", check.activity_failure(prog, [2, 10, 0, 0, 0, 10], common, True, None))
        self.assertIn("5 times in 10 entries", check.activity_failure(prog, [1, 10, 3, 0, 2, 8], own, True, 0.25))
        self.assertIsNone(check.activity_failure(prog, [1, 10, 3, 0, 2, 8], own, True, None))

    def test_files_in_directories_are_compared_as_the_generated_code_names_them(self):
        self.assertEqual(check.label('k/a b*.js"\\?\n\u00e9'), "k_a b_.js_____")
        prog = {"files": ["k/harness.js", "k/a.js"], "common": {"k/harness.js"}, "hot": ["f"]}
        harness = {("00000000000000cd", "k_harness.js"), ("00000000000000ef", "<host>")}
        self.assertIn("own functions", check.activity_failure(prog, [2, 10, 0, 0, 0, 10], harness, True, None))
        own = harness | {("00000000000000ab", "k_a.js")}
        self.assertIsNone(check.activity_failure(prog, [2, 10, 0, 0, 0, 10], own, True, None))
        self.assertEqual(check.missing_hot(prog, ["k_harness.js:1:1 f"]), ["f"])
        self.assertEqual(check.missing_hot(prog, ["k_a.js:1:1 f"]), [])

    def test_functions_the_manifest_names_hot_have_to_get_code_in_the_program_s_own_files(self):
        prog = {"files": ["prelude.js", "a.js"], "common": {"prelude.js"}, "hot": ["f", "get x", "g", "h"]}
        names = ["a.js:3:1 f", "a.js:9:5 get x", "prelude.js:1:1 g", "b.js:1:1 h", "<input>:1:1 <eval>"]
        self.assertEqual(check.missing_hot(prog, names), ["g", "h"])

    def test_files_every_program_of_a_group_runs_are_common(self):
        with tempfile.TemporaryDirectory() as d:
            manifest = Path(d) / "programs.toml"
            manifest.write_text('[[program]]\nname = "a"\nfiles = ["p.js", "a.js"]\n'
                                '[[program]]\nname = "b"\nfiles = ["p.js", "b.js"]\n')
            suite = Path(d) / "suite.toml"
            suite.write_text('[[workload]]\nname = "kernels/k"\nfiles = ["k.js", "h.js"]\n')
            k, a, b = check.programs(suite, "kernels/", manifest)
        self.assertEqual((k["common"], a["common"], b["common"]), (set(), {"p.js"}, {"p.js"}))

    def test_every_program_file_exists_and_is_listed(self):
        progs = check.programs(ROOT / "bench" / "suite.toml", "none/", PROGRAMS / "programs.toml")
        listed = {f for p in progs for f in p["args"] if f.endswith(".js")}
        for name in listed:
            self.assertTrue((PROGRAMS / name).is_file(), name)
        self.assertEqual({f.name for f in PROGRAMS.glob("*.js")}, {f for f in listed if "/" not in f})

    def test_every_profiling_run_has_to_succeed_and_some_have_to_match(self):
        ref = {"status": 0, "result": "x", "stderr": ""}
        self.assertIsNone(check.profiling_failure(ref, ref, True))
        self.assertIsNone(check.profiling_failure({**ref, "result": "y"}, ref, False))
        self.assertIn("another output", check.profiling_failure({**ref, "result": "y"}, ref, True))
        for status in (1, -11, "timeout"):
            self.assertIn(f"status {status}", check.profiling_failure({**ref, "status": status}, ref, False))

    def test_every_profile_directory_has_to_hold_one_profile(self):
        with tempfile.TemporaryDirectory() as d:
            dirs = [Path(d) / n for n in ("a", "b", "c")]
            for x in dirs:
                x.mkdir()
            (dirs[1] / "p.json").write_text("{}")
            (dirs[2] / "p.txt").write_text("")
            self.assertEqual(check.without_profile(dirs), [dirs[0], dirs[2]])
            self.assertEqual(check.with_profiles(dirs), {})
            (dirs[1] / "q.json").write_text("{}")
            (dirs[2] / "p.json.tmp").write_text("")
            self.assertEqual(check.with_profiles(dirs), {dirs[1]: 2})

    def test_runs_are_the_same_on_status_result_and_output(self):
        a = {"status": 0, "result": "x", "stderr": "1\n2", "stats": [1, 2, 0, 0]}
        self.assertTrue(check.same(a, {**a, "stats": None}))
        self.assertFalse(check.same(a, {**a, "stderr": "1"}))
        self.assertFalse(check.same(a, {**a, "status": 1}))

    def test_a_build_logs_its_command_as_a_shell_reads_it(self):
        engine = ROOT / "servo-quickjs" / "quickjs"
        with tempfile.TemporaryDirectory() as d:
            log = Path(d) / "b.log"
            check.build("true", engine, Path(d) / "a runner", ['-DCONFIG_NATIVE_INCLUDE="/a b/g.c"'], [], log)
            cmd = shlex.split(log.read_text().splitlines()[0])
            self.assertEqual(cmd[:2], ["true", "-O2"])
            self.assertIn(str(Path(d) / "a runner"), cmd)
        version = (engine / "VERSION").read_text().strip()
        self.assertIn(f'-DCONFIG_VERSION="{version}"', cmd)
        self.assertIn('-DCONFIG_NATIVE_INCLUDE="/a b/g.c"', cmd)

    def test_the_engine_identity_is_that_of_build_rs_over_the_same_files(self):
        build_rs = (ROOT / "servo-quickjs" / "build.rs").read_text()
        listed = re.search(r"const NATIVE_ENGINE_FILES: \[&str; \d+\] = \[(.*?)\];", build_rs, re.S).group(1)
        self.assertEqual(tuple(re.findall(r'"([^"]+)"', listed)), check.ENGINE_FILES)
        # FNV-1a 64 of the files one after the other, carriage returns left out
        for text, expect in ((b"", 0xcbf29ce484222325), (b"\ra\r", 0xaf63dc4c8601ec8c)):
            with tempfile.TemporaryDirectory() as d:
                for name in check.ENGINE_FILES:
                    (Path(d) / name).write_bytes(text if name == "dtoa.h" else b"")
                self.assertEqual(check.engine_id(Path(d)), expect)


if __name__ == "__main__":
    unittest.main()
