import argparse
import concurrent.futures
import contextlib
import copy
import io
import itertools
import json
import re
import shlex
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "qjs-native"))

import check  # noqa: E402
import fuzz  # noqa: E402
import fuzz_program  # noqa: E402

UNIT = re.compile(r"^(?:async function|function\*?) u(\d+)\(([^)]*)\) \{$")


def units(text):
    """(number, parameters, lines) of the units of a generated program."""
    out, lines = [], None
    for line in text.splitlines():
        m = UNIT.match(line)
        if m:
            lines = []
            out.append((m.group(1), m.group(2).split(", "), lines))
        elif line == "}":
            lines = None
        elif lines is not None:
            lines.append(line)
    return out


def profile():
    """A profile of two functions of the same bytecode length, as the engine writes it."""
    ops = [["invalid", 1, 0, 0, "none"], ["push_i32", 5, 0, 1, "i32"], ["add", 1, 2, 1, "none"],
           ["return", 1, 1, 0, "none"]]
    f = {"id": 0, "fp": "00000000000000ab", "sha": "00" * 16, "name": "f", "func_kind": 0,
         "bytecode": "010100000001020000000203",
         "atoms": {}, "cpool": [], "vardefs": [], "closure_vars": [],
         "prof": [[0, 5, 0, 0, 0, 0, 0, 0, 0, 0], [5, 5, 1, 0, 0, 0, 0, 0, 0, 0], [10, 5, 1, 1, 0, 0, 0, 0, 0, 0],
                  [11, 5, 1, 0, 0, 0, 0, 0, 0, 0]]}
    g = {**copy.deepcopy(f), "id": 1, "fp": "00000000000000ef", "name": "g"}
    return {"version": 1, "engine": "00000000000000cd", "opcodes": ops, "classes": {"object": 1, "array": 2},
            "functions": [f, g]}


class ProgramTest(unittest.TestCase):
    def test_a_seed_gives_one_program(self):
        self.assertEqual(fuzz_program.program(5), fuzz_program.program(5))
        self.assertNotEqual(fuzz_program.program(5), fuzz_program.program(6))

    def test_every_fourth_program_is_the_inlined_calls_test_with_its_generator(self):
        text = fuzz_program.program(8)
        generator = (ROOT / "servo-quickjs" / "tests" / "inline_random.js").read_text()
        self.assertTrue(text.startswith(f"var __seed = 8;\nvar __generator = {json.dumps(generator)};\n"))
        self.assertTrue(text.endswith((fuzz_program.NATIVE_TESTS / "random_inlined_calls.js").read_text()))
        self.assertNotIn("__generator", fuzz_program.program(9))

    def test_breakpoints_write_only_variables_of_their_own_function_with_their_values(self):
        writes = 0
        for seed in range(1, 60):
            for u, params, lines in units(fuzz_program.program(seed)):
                own = set(params) | {f"{v}{u}" for v in ("x", "y", "z", "sb")}
                for line in lines:
                    if "__breakpoint(" not in line:
                        continue
                    m = re.search(r"__breakpoint\(hit, 0, (?:undefined|\{ (.*) \})\)", line)
                    self.assertTrue(m, line)
                    for pair in m.group(1).split(", ") if m.group(1) else []:
                        name, value = pair.split(": ")
                        self.assertEqual(value, f"copy({name})")
                        self.assertIn(name, own)
                        self.assertTrue(name.endswith(u), name)
                        writes += 1
        self.assertGreater(writes, 20)

    def test_units_call_others_within_a_budget_and_not_those_with_long_loops(self):
        calls = 0
        for seed in range(1, 60):
            us = units(fuzz_program.program(seed))
            long = {u for u, _, lines in us if any(re.search(r"< (3000|12000);", line) for line in lines)}
            for u, _, lines in us:
                for line in lines:
                    for callee in re.findall(r"\bu(\d+)\(", line):
                        self.assertNotIn(callee, long, line)
                        self.assertRegex(line, rf"\(\+\+calls < 40 \? \(?u{callee}\(")
                        calls += 1
        self.assertGreater(calls, 50)

    def test_what_programs_print_is_bounded(self):
        # a long string shows as its start and length, and one that calls keep is cut back after each
        self.assertIn('function cut(s) { return s.length > 200 ? s.slice(0, 50) + "..." + s.length : s; }',
                      fuzz_program.PRELUDE)
        self.assertIn('return typeof v + ":" + cut(String(v));', fuzz_program.PRELUDE)
        reset = fuzz_program.PRELUDE[fuzz_program.PRELUDE.index("function reset() {"):]
        reset = reset[:reset.index("\n}\n")]
        for kept in ('trim(globalThis, "G" + g)', "for (var k of Object.getOwnPropertyNames(Darr)) trim(Darr, k)",
                     "trim(Do, k)"):
            self.assertIn(kept, reset)
        # every value that reaches the output goes through show() or cut(), or is short
        short = re.compile(r"^(?:show\(|cut\(|'=' \+ show\(|acc\.join\(\)$|"
                           r"Array\.prototype\.map\.call\(t[ab], show\)\.join\(\)$|"
                           r"'[EJ]' \+ e\.name|\"[FM]\" \+ e\.name\)?$|String\(e && e\.message\)\.slice\(0, 12\)$)")
        pushes = generators = 0
        for seed in range(1, 60):
            text = fuzz_program.program(seed)
            if seed % 4 == 0:
                continue
            for value in re.findall(r"\b(?:res|log|acc)\.push\((.*?)\);", text):
                self.assertRegex(value, short)
                pushes += 1
            # of the log, at most LOG_SHOWN entries of some 70 characters at most, and its length
            self.assertEqual(re.findall(r"console\.log\((.*)\);", text),
                             ['res.join("\\n") + "\\n" + log.slice(0, 20000).join(",") + "\\n" + log.length + "\\n" '
                              '+ show(G0) + show(G2)'])
            # a generator's values, then what it returns, also with no value before
            self.assertNotIn(" of it)", text)
            generators += text.count("while (!(step = it.next()).done) { acc.push(show(step.value)); "
                                     "if (acc.length > 50) { it.return(); break; } } "
                                     "if (step.done) acc.push('=' + show(step.value));")
        self.assertGreater(pushes, 500)
        self.assertGreater(generators, 5)
        self.assertEqual(fuzz_program.LOG_SHOWN, 20000)
        self.assertLess(fuzz_program.LOG_SHOWN * 80, fuzz.OUTPUT_LIMIT // 4)

    def test_programs_have_the_code_that_native_code_treats_apart(self):
        text = "".join(fuzz_program.program(seed) for seed in range(1, 60))
        for code in ("function*", "async function", "yield ", "await ", "__breakpoint(hit", "for (const v",
                     "for (const k", "do {", "while (", "switch (", "try {", "finally {", "arguments[", "fx(",
                     "mutate(", "function h0(", "Float64Array", "Uint8ClampedArray", "charCodeAt(", "< 12000",
                     "rec(", "continue L", "break L", "fns.push(function"):
            self.assertTrue(code in text, code)
        # the driver calls every unit
        for seed in (1, 2, 3):
            text = fuzz_program.program(seed)
            for u, params, _ in units(text):
                self.assertIn(f"u{u}({', '.join(['a', 'b', 'n'] + params[3:])})", text)

    def test_two_typed_arrays_share_a_buffer_and_are_written_and_read_in_turn(self):
        shared, overlaps = set(), 0
        for seed in range(1, 60):
            text = fuzz_program.program(seed)
            for u, params, lines in units(text):
                if "tb" not in params:
                    continue
                self.assertEqual(params[params.index("tb") - 1], "ta")
                m = re.search(rf"var tb = mktb\(\w+Array, ta, sel, (wild|true), {u}\);", text)
                self.assertTrue(m, u)
                shared.add(m.group(1))
                overlaps += sum(bool(re.search(r"\b(t[ab])\[(.*?)\] = .*; t[ab]\[.*\] = .*; \w+ \+= \1\[\2\];$", line))
                                for line in lines)
        self.assertEqual(shared, {"wild", "true"})
        self.assertGreater(overlaps, 10)


class FuzzTest(unittest.TestCase):
    def test_seed_ranges(self):
        self.assertEqual(fuzz.seed_range("3-9"), (3, 9))
        self.assertEqual(fuzz.seed_range("5-"), (5, None))
        self.assertEqual(fuzz.seed_range("7"), (7, 7))
        for bad in ("9-3", "-1", "x"):
            with self.assertRaises(ValueError):
                fuzz.seed_range(bad)

    def test_batches_are_consecutive_seeds(self):
        self.assertEqual(list(fuzz.batches(1, 10, 4)), [[1, 2, 3, 4], [5, 6, 7, 8], [9, 10]])
        self.assertEqual(list(itertools.islice(fuzz.batches(5, None, 2), 3)), [[5, 6], [7, 8], [9, 10]])

    def test_mixed_inlining_alternates_by_batch_between_the_profiling_build_and_the_others(self):
        self.assertEqual(fuzz.inlining("mixed", [1, 2, 3], 3), (True, False))
        self.assertEqual(fuzz.inlining("mixed", [4, 5, 6], 3), (False, True))
        self.assertEqual(fuzz.inlining("on", [4], 3), (True, True))
        self.assertEqual(fuzz.inlining("off", [4], 3), (False, False))
        self.assertEqual(fuzz.inlining("run", [1], 3), (False, True))

    def test_scrambled_profiles_keep_what_the_functions_are_matched_by(self):
        original = profile()
        self.assertEqual(fuzz.instruction_starts(original, original["functions"][0]), [0, 5, 10, 11])
        changed = 0
        for seed in range(40):
            p = fuzz.scramble(profile(), seed)
            self.assertEqual(p, fuzz.scramble(profile(), seed))
            self.assertEqual({k: v for k, v in original.items() if k != "functions"},
                             {k: v for k, v in p.items() if k != "functions"})
            for a, b in zip(original["functions"], p["functions"]):
                self.assertEqual({k: v for k, v in a.items() if k != "prof"},
                                 {k: v for k, v in b.items() if k != "prof"})
                for rec in b["prof"]:
                    self.assertEqual(len(rec), 10)
                    self.assertTrue(0 <= rec[0] < len(b["bytecode"]) // 2)
                    self.assertTrue(0 <= rec[1] <= 0xffffffff)
                    self.assertTrue(all(0 <= v <= 0xffff for v in rec[2:8]))
                changed += a["prof"] != b["prof"]
        self.assertGreater(changed, 20)

    def test_the_negative_control_makes_every_integer_addition_wrong(self):
        text = "if (__builtin_add_overflow(x, y, &z)) goto D1;\nif (__builtin_add_overflow(z, 1, &w)) goto D2;\n"
        out = fuzz.sabotage(text)
        self.assertNotIn("__builtin_add_overflow(x", out)
        self.assertEqual(out.count("nat_sabotaged_add("), 3)
        self.assertTrue(out.startswith("#define nat_sabotaged_add(a, b, r) "))
        self.assertTrue(out.endswith("#undef nat_sabotaged_add\n"))
        with self.assertRaisesRegex(ValueError, "no __builtin_add_overflow"):
            fuzz.sabotage("int x;\n")

    def test_a_translation_logs_its_command_and_what_does_not_match(self):
        engine = ROOT / "servo-quickjs" / "quickjs"
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            for unmatched, status in ((0, 0), (2, 0), (0, 1)):
                translator = d / f"t{unmatched}{status}"
                translator.write_text(f"#!/bin/sh\necho {unmatched} not matching their fingerprint or SHA-256\n"
                                      f"exit {status}\n")
                translator.chmod(0o755)
                log = d / "t.log"
                if status:
                    with self.assertRaisesRegex(RuntimeError, "the translator failed"):
                        check.translate(translator, engine, [d / "p"], d / "g c.c", ["--hot", "30"], log)
                    continue
                failure = check.translate(translator, engine, [d / "p"], d / "g c.c", ["--hot", "30"], log)
                self.assertEqual(failure is None, unmatched == 0)
                self.assertEqual(shlex.split(log.read_text().splitlines()[0]),
                                 [str(translator), str(d / "p"), "-o", str(d / "g c.c"), "--report", "--engine",
                                  f"{check.engine_id(engine):016x}", "--hot", "30"])

    def test_a_difference_is_shown_where_it_starts(self):
        ref = "a\n" + "x" * 100 + "object:[object Object];" + "y" * 100 + "\nb"
        out = ref.replace("object:[object Object]", "unknown:[unsupported type]")
        self.assertEqual(fuzz.difference(out, ref),
                         f"line 2, column 101: {'x' * 60 + 'unknown:[unsupported type];' + 'y' * 33!r}, "
                         f"the interpreter's: {'x' * 60 + 'object:[object Object];' + 'y' * 37!r}")
        self.assertEqual(fuzz.difference("a\nb", "a"), "2 lines, the interpreter's 1")
        self.assertEqual(fuzz.difference("a", "a"), "the same")

    def main(self, *argv):
        """The exit status of fuzz.main() with the arguments, and what it printed."""
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.object(sys, "argv", ["fuzz.py", "--translator", "t", "--out", d, *argv]), \
                contextlib.redirect_stdout(io.StringIO()) as out, contextlib.redirect_stderr(io.StringIO()) as err:
            try:
                status = fuzz.main()
            except SystemExit as e:
                status = e.code
        return status, out.getvalue() + err.getvalue()

    def test_a_session_that_would_compare_nothing_is_refused_or_fails(self):
        for argv in (["--variants", ","], ["--variants", "profile,profile"], ["--no-verify", "--modes", "loops"],
                     ["--modes", ","], ["--seconds", "-1"], ["--seconds", "nan"], ["--seconds", "inf"]):
            status, text = self.main("--seeds", "1-3", *argv)
            self.assertEqual(status, 2, argv)
            self.assertIn("error: --", text)
        status, text = self.main("--seeds", "1-", "--seconds", "1e-9")
        self.assertEqual(status, 1)
        self.assertIn("no batch was checked", text)

    def test_new_directories_do_not_replace_old_ones(self):
        with tempfile.TemporaryDirectory() as d:
            a = fuzz.new_dir(Path(d) / "batch-1-6")
            b = fuzz.new_dir(Path(d) / "batch-1-6")
            self.assertEqual((a.name, b.name), ("batch-1-6", "batch-1-6.2"))

    def test_the_command_of_a_run(self):
        prog = {"cwd": Path("/w"), "args": ["p3.js"]}
        self.assertEqual(fuzz.command(Path("/b/runner"), prog, 1, {"QJS_NATIVE": "1"}),
                         "cd /w && ASAN_OPTIONS=detect_leaks=1 QJS_NATIVE_KERNELS=0 QJS_NATIVE=1 /b/runner -N __mode=1 "
                         "p3.js")
        self.assertEqual(fuzz.command(Path("/b/runner"), prog, 2, {}),
                         "cd /w && ASAN_OPTIONS=detect_leaks=1 QJS_NATIVE_KERNELS=0 /b/runner -N __mode=2 "
                         "--from-bytecode p3.js")
        # a shell runs what check.run() runs, also with spaces and quotes in names
        with tempfile.TemporaryDirectory() as d:
            work = Path(d) / "a b"
            work.mkdir()
            runner = work / "run'ner"
            runner.write_text('#!/bin/sh\necho "$(pwd)|$ASAN_OPTIONS|$QJS_NATIVE_KERNELS|$QJS_NATIVE_PROFILE_DIR|$*" >&2\n')
            runner.chmod(0o755)
            env = {"QJS_NATIVE_PROFILE_DIR": work / "p d"}
            prog = {"cwd": work, "args": ["p 1.js"]}
            shell = subprocess.run(["/bin/sh", "-c", fuzz.command(runner, prog, 0, env)], capture_output=True, text=True,
                                   check=True).stderr
            r = check.run(runner, prog, fuzz.run_args(0), {k: str(v) for k, v in env.items()}, 10)
        self.assertEqual(shell, f"{work}|detect_leaks=1|0|{work / 'p d'}|-N __mode=0 p 1.js\n")
        self.assertEqual(r["stderr"], shell)
        self.assertEqual([fuzz.run_args(i)[-1] for i in range(6)],
                         ["__mode=0", "__mode=1", "--from-bytecode", "__mode=3", "--from-bytecode", "__mode=5"])


class BatchTest(unittest.TestCase):
    """batch() with builds, translations and runs that only pretend to: a run of the native code of a
    variant in `wrong` (and of the sabotaged code, if `sabotage_works`) prints something else than
    the interpreter. A run of native code finds the code of every function that got some but those
    it does not call (`not_called`: the prelude's copy() and hit() run only with the debugger, which
    has a breakpoint in hit() whenever it is called), is entered and runs it, but the code of a
    variant in `not_found`, which no function finds, and of one in `refused`, which refuses every
    frame."""

    def setUp(self):
        self.wrong = set()
        self.sabotage_works = True
        # (program, status) of the sabotaged code's runs that end abnormally
        self.sabotage_ends = {}
        # (binary, program) of runs that write too much
        self.too_much = set()
        self.not_found = set()
        self.refused = set()
        self.not_called = {"copy", "hit"}

    def fake_build(self, cc, engine, out, defines, extra, log):
        Path(log).write_text("cc ...\n")
        Path(out).write_text(" ".join(defines))
        return Path(out)

    def fake_translate(self, translator, engine, dirs, gen, opts, log):
        Path(log).write_text("qjs-native ...\n0 not matching their fingerprint or SHA-256\n")
        names = {fn["fp"]: fn["name"] for d in dirs for f in Path(d).glob("*.json")
                 for fn in json.loads(f.read_text())["functions"]}
        Path(gen).write_text("if (__builtin_add_overflow(a, b, &c)) goto D1;\n" + "".join(
            f'    {{ .fingerprint = 0x{fp}ull, .sha = {{ 0 }}, .func = nat_f0, .name = "p.js:1:1 {n}" }},\n'
            for fp, n in sorted(names.items())))
        return None

    def fake_run(self, binary, program, extra_args, env, timeout, limit=None):
        self.assertEqual(limit, fuzz.OUTPUT_LIMIT)
        out = f"result of {program['args'][0]} {extra_args[1]}"
        if "QJS_NATIVE_PROFILE_DIR" in env:
            p = profile()
            if Path(binary).name.endswith("-debugger"):
                p["functions"] += [{**p["functions"][0], "fp": "00000000000000cd", "name": "copy"},
                                   {**p["functions"][0], "fp": "0000000000000012", "name": "hit"}]
            (Path(env["QJS_NATIVE_PROFILE_DIR"]) / "p-0.json").write_text(json.dumps(p))
        variant = Path(binary).name.removeprefix("runner-")
        if (variant, program["name"]) in self.too_much:
            return {"status": "too much output", "result": None, "stderr": "", "stats": None, "attached": set(),
                    "ran": set()}
        if variant == "sabotaged" and program["name"] in self.sabotage_ends:
            return {"status": self.sabotage_ends[program["name"]], "result": None, "stderr": "", "stats": None,
                    "attached": set(), "ran": set()}
        if variant in self.wrong or variant == "sabotaged" and self.sabotage_works:
            out += " (wrong)"
        if "QJS_NATIVE" not in env:
            return {"status": 0, "result": None, "stderr": out, "stats": None, "attached": set(), "ran": set()}
        translated = check.TRANSLATED.findall((Path(binary).parent / f"gen-{variant}.c").read_text())
        found = {fp for fp, name in translated if name.split(" ", 1)[1] not in self.not_called}
        stats, ran = [len(found), 4, 1, 0, 0, 3], {(fp, program["args"][0]) for fp in found}
        if variant in self.not_found:
            stats, found, ran = [0] * 6, set(), set()
        elif variant in self.refused:
            stats, ran = [len(found), 4, 0, 0, 0, 0], set()
        return {"status": 0, "result": None, "stderr": out, "stats": stats, "attached": found, "ran": ran}

    def check_batch(self, negative_control=False, files=(), **settings):
        """The session after one batch (of the files, if given), the files the batch left and its
        failures.txt."""
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.object(check, "build", self.fake_build), \
                mock.patch.object(check, "translate", self.fake_translate), \
                mock.patch.object(check, "run", self.fake_run), \
                concurrent.futures.ThreadPoolExecutor(2) as pool:
            args = argparse.Namespace(**{
                "engine": ROOT / "servo-quickjs" / "quickjs", "out": Path(d), "translator": Path("t"), "cc": "cc",
                "cflag": [], "sanitize": False, "debugger": False, "no_verify": False,
                "variants": fuzz.DEFAULT_VARIANTS + ",debugger", "modes": "default,loops", "call_inlining": "off",
                "batch": 2, "wild_runs": 1, "timeout": 10, "keep": False, "negative_control": negative_control,
                **settings})
            s = fuzz.Session(args, pool)
            for name in files:
                (Path(d) / name).write_text("")
            with contextlib.redirect_stdout(io.StringIO()):
                fuzz.batch(s, [5, 6], [Path(d) / name for name in files])
            work = Path(d) / ("programs" if files else "batch-5-6")
            kept = {str(p.relative_to(work)) for p in work.rglob("*")} if work.exists() else set()
            return s, kept, (work / "failures.txt").read_text() if work.exists() else None

    def test_a_batch_whose_native_code_gives_the_interpreter_s_output_is_deleted(self):
        for debugger, not_called in ((False, {"copy", "hit"}), (True, {"hit"})):
            self.not_called = not_called
            s, kept, _ = self.check_batch(debugger=debugger)
            self.assertEqual(s.failures, [])
            self.assertEqual(kept, set())
            # 5 variants, 2 modes, 2 programs, 2 inputs
            self.assertEqual((s.programs, s.runs), (2, 40))
            self.assertEqual(s.totals["profile"][:4], [8, 8, 16 if not debugger else 24, 32])

    def test_native_code_that_is_not_found_or_refuses_every_frame_fails_the_batch(self):
        self.not_called = {"copy", "hit"}
        self.not_found = set(fuzz.VARIANTS)
        s, kept, failures = self.check_batch()
        for v in fuzz.VARIANTS:
            for m in ("default", "loops"):
                self.assertIn(f"[{v}, {m}] in every run of every program together: native code was not entered\n",
                              failures)
        # the debugger's copy() and hit() are not called without it
        for v in fuzz.FOUND:
            for fp, name in (("00000000000000ab", "f"), ("00000000000000ef", "g")):
                self.assertIn(f"[{v}] p.js:1:1 {name} (fingerprint {fp}) got native code but did not find it\n",
                              failures)
        self.assertEqual(len(s.failures), 10 + 4)
        self.not_found = set()
        self.refused = set(fuzz.VARIANTS)
        s, kept, failures = self.check_batch()
        for v in fuzz.VARIANTS:
            for m in ("default", "loops"):
                self.assertIn(f"[{v}, {m}] in every run of every program together: native code did not run (16 "
                              "entries, all refused)", failures)
        self.assertEqual(len(s.failures), 10)
        # with the debugger, a function that is called but without a breakpoint has to find its code
        self.refused = set()
        self.not_called = {"copy", "hit"}
        s, kept, failures = self.check_batch(debugger=True)
        self.assertEqual(s.failures, [f"batch-5-6: [profile] p.js:1:1 copy (fingerprint 00000000000000cd) got "
                                      "native code but did not find it"])

    def test_where_call_inlining_differs_functions_need_not_find_their_code_but_native_code_has_to_run(self):
        self.not_called = {"copy", "hit", "g"}
        for inlining in ("profile", "run"):
            s, kept, _ = self.check_batch(call_inlining=inlining)
            self.assertEqual(s.failures, [])
        self.not_found = set(fuzz.VARIANTS)
        s, kept, failures = self.check_batch(call_inlining="profile")
        self.assertEqual(len(s.failures), 10)
        self.assertNotIn("did not find it", failures)

    def test_native_code_need_not_run_in_a_reduced_program(self):
        self.not_found = set(fuzz.VARIANTS)
        s, kept, _ = self.check_batch(files=["reduced.js"])
        self.assertEqual((s.failures, s.runs), ([], 20))

    def test_a_difference_is_reported_and_kept_with_what_it_takes_to_run_it_again(self):
        self.wrong = {"scrambled"}
        s, kept, failures = self.check_batch()
        self.assertEqual(len(s.failures), 8)
        self.assertIn("[scrambled, loops, input 1] p6.js: status 0", failures)
        self.assertIn("result of p6.js __mode=1 (wrong)", failures)
        self.assertIn("stderr first differs at line 1, column 25: 'result of p6.js __mode=1 (wrong)', the "
                      "interpreter's: 'result of p6.js __mode=1'", failures)
        self.assertRegex(failures, r"run: cd \S+/batch-5-6 && ASAN_OPTIONS=detect_leaks=1 QJS_NATIVE_KERNELS=0 "
                                   r"QJS_NATIVE=1 .* QJS_NATIVE_LOOP_ALWAYS=1 \S+/batch-5-6/runner-scrambled -N "
                                   r"__mode=1 p6.js")
        self.assertRegex(failures, r"interpreter run: cd \S+/batch-5-6 && ASAN_OPTIONS=detect_leaks=1 "
                                   r"QJS_NATIVE_KERNELS=0 \S+/runner-ref -N __mode=1 p6.js")
        self.assertNotIn("sabotage", failures)
        self.assertLessEqual({"p5.js", "p6.js", "gen-scrambled.c", "translate-scrambled.log", "runner-scrambled",
                              "runner-scrambled.log", "runner-ref", "runner-prof", "profiles/p6.js/p-0.json",
                              "profiles-scrambled/p6.js/p-0.json"}, kept)

    def test_a_run_that_writes_too_much_fails_without_its_output(self):
        self.too_much = {("ref", "p5.js"), ("perturb", "p6.js")}
        s, kept, failures = self.check_batch()
        self.assertIn("[interpreter, input 0] p5.js: status too much output, result None", failures)
        self.assertIn("[perturb, default, input 1] p6.js: status too much output, result None", failures)
        self.assertNotIn("] p5.js: status 0", failures)
        # p5.js's two inputs, its two profiling runs that have to give the interpreter's output, and
        # p6.js's runs of the perturbed code, which then shows no entries in either mode; p5.js is not
        # run with native code
        self.assertEqual(len(s.failures), 2 + 2 + 4 + 2)
        self.assertEqual(s.runs, 20)
        self.assertLess(len(failures), 10000)

    def test_where_long_outputs_differ_is_found_without_a_walk_over_every_character(self):
        x = "a" * 3_000_000
        self.assertEqual(fuzz.first_difference(x, x[:2_999_999] + "b"), 2_999_999)
        self.assertEqual(fuzz.first_difference(x, x[:777_777] + "b" + x[777_778:]), 777_777)
        self.assertEqual(fuzz.first_difference(x, x[:10]), 10)
        self.assertEqual(fuzz.first_difference(x, x), len(x))
        self.assertEqual(fuzz.difference("p\n" + x + "c", "p\n" + x + "d"),
                         f"line 2, column 3000001: {'a' * 60 + 'c'!r}, the interpreter's: {'a' * 60 + 'd'!r}")

    def test_the_negative_control_has_to_find_a_difference(self):
        s, kept, _ = self.check_batch(negative_control=True)
        self.assertEqual((s.failures, s.control), ([], [8, 8]))
        self.sabotage_works = False
        s, kept, failures = self.check_batch(negative_control=True)
        self.assertEqual(s.control, [0, 8])
        self.assertIn("negative control: none of the 8 runs of the sabotaged code differs", failures)

    def test_a_sabotaged_run_that_crashes_times_out_or_prints_too_much_fails_and_differs_in_nothing(self):
        for status in (-11, "timeout", "too much output"):
            # p5.js's 4 runs end so, p6.js's give other results
            self.sabotage_ends = {"p5.js": status}
            s, kept, failures = self.check_batch(negative_control=True)
            self.assertEqual(s.control, [4, 8])
            self.assertEqual(len(s.failures), 4)
            self.assertIn("[sabotaged, loops, input 1] p5.js: the sabotaged code, whose integer additions are only "
                          f"wrong, does not end as the interpreter's run: status {status}", failures)
            self.assertNotIn("p6.js: the sabotaged code", failures)
            self.assertIn("that of the sabotaged code was changed after its translation", failures)
            # all of them: the negative control finds no difference either
            self.sabotage_ends = {"p5.js": status, "p6.js": status}
            s, kept, failures = self.check_batch(negative_control=True)
            self.assertEqual((s.control, len(s.failures)), ([0, 8], 9))
            self.assertIn("negative control: none of the 8 runs of the sabotaged code differs", failures)


if __name__ == "__main__":
    unittest.main()
