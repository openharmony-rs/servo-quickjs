#!/usr/bin/env python3
"""Fuzz the native tier (patch Q96) with random programs, against the interpreter.

Programs of fuzz_program.py, in batches of consecutive seeds: a profiling build of the benchmark
runner (bench/runner.c) runs each with its tame values (__mode 0); qjs-native translates the
profiles of the batch as recorded ("profile"), as recorded of runs with other values (__mode 1,
"wild"), scrambled by --perturb ("perturb") and with what they observed changed by scramble() and
most of the code made for size ("scrambled"), and optionally as recorded by a build with the other
setting of the debugger ("debugger"); a build with each generated file (and the verifier) runs
every program with its tame values and with others (__mode 1 to --wild-runs, every second one from
2 on with the scripts read back from bytecode) in the entry modes of check.py, and has to give
what a build without the tier gives. The runs of each variant's code have to enter native code
and run that of the programs' own functions in every mode, and where the profiling build and the
others agree on call inlining, every plain function that got code from the profiles as recorded
(also of the debugger's other setting) has to find it: check.py's checks, on the runs of the
batch together. The builds, runs and translations are check.py's. A batch without failures
is deleted; one with failures stays in the output directory with failures.txt, which says what
differs or what native code did not do, and how to run it again. See HACKING.md, "Native code".
"""

import argparse
import concurrent.futures
import json
import math
import os
import random
import shlex
import shutil
import sys
import threading
import time
from pathlib import Path

import check
import fuzz_program

VARIANTS = ("profile", "wild", "perturb", "scrambled", "debugger")
DEFAULT_VARIANTS = "profile,wild,perturb,scrambled"
# --negative-control: a copy of the code of the profiles as recorded whose integer additions add
# one more where their first operand is 3
SABOTAGE = "__builtin_add_overflow("
SABOTAGED = "nat_sabotaged_add("
SABOTAGE_MACRO = "#define nat_sabotaged_add(a, b, r) __builtin_add_overflow((a), (b) + ((a) == 3), (r))\n"
# what scramble() gives a record: kinds of values (each bit of model.rs's K_*) and builtins a call
# is said to call
KIND_BITS = [1 << b for b in (0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 15)]
CFUNCS = ["Math.floor", "Math.ceil", "Math.trunc", "Math.round", "Math.sqrt", "Math.abs", "Math.fround", "Math.sin",
          "Math.cos", "Math.tan", "Math.atan", "Math.exp", "Math.log", "Math.atan2", "Math.pow", "Math.min",
          "Math.max", "Math.imul", "String.prototype.charCodeAt", "?"]
# the fields of a profile record: offset, count, kinds of the three values on top of the stack, their
# classes, what a call called (JS_NATIVE_AUX_x) and which
COUNT, MASKS, CLASSES, AUX_KIND, AUX = 1, slice(2, 5), slice(5, 8), 8, 9
AUX_CFUNC = 2
# the most a run may write to its stdout or its stderr: a program prints well under a megabyte
OUTPUT_LIMIT = 8 << 20
# the variants whose code every plain function that got some has to find, as check.py's: of the
# profiles as recorded, also by a build with the other setting of the debugger
FOUND = ("profile", "debugger")
# the function of the programs that breakpoints stop in (fuzz_program.py), which with the debugger
# has one whenever it is called and so never looks for its native code
BREAKPOINT_TARGET = "hit"


def seed_range(text):
    """(first, last) of "FROM-TO", "FROM-" (last None: no end) or "SEED"."""
    first, sep, last = text.partition("-")
    first = int(first)
    last = (int(last) if last else None) if sep else first
    if first < 0 or last is not None and last < first:
        raise ValueError(f"not a range of seeds: {text}")
    return first, last


def batches(first, last, size):
    """The seeds of each batch: size consecutive ones from first, up to last (None: no end)."""
    while last is None or first <= last:
        yield list(range(first, first + size if last is None else min(first + size, last + 1)))
        first += size


def inlining(setting, seeds, size):
    """Whether the profiling build of a batch inlines calls, and whether the others do: "mixed"
    alternates by batch between the profiling build only and the others only."""
    if setting == "mixed":
        setting = ("profile", "run")[seeds[0] // size % 2]
    return setting in ("on", "profile"), setting in ("on", "run")


def instruction_starts(profile, function):
    """The offsets of the instructions of a function of a profile."""
    sizes = [op[1] for op in profile["opcodes"]]
    code = bytes.fromhex(function["bytecode"])
    starts, pos = [], 0
    while pos < len(code):
        starts.append(pos)
        pos += sizes[code[pos]]
    return starts


def scramble(profile, seed):
    """The profile with what it observed changed at random: counts (also of instructions that did
    not run), kinds and classes of values, the builtin a call called, and the records of functions
    of the same bytecode length swapped. What the fingerprint and the SHA-256 hash stays."""
    r = random.Random(seed)
    classes = list(profile["classes"].values()) + [0, 0xffff, 1, 7]
    for f in profile["functions"]:
        records = {rec[0]: rec for rec in f["prof"]}
        if r.random() < 0.3:
            starts = instruction_starts(profile, f)
            for pos in r.sample(starts, min(len(starts), r.randint(1, 8))):
                records.setdefault(pos, [pos, 1, 0, 0, 0, 0, 0, 0, 0, 0])
        for pos, rec in list(records.items()):
            x = r.random()
            if x < 0.05 and pos != 0:
                del records[pos]
                continue
            if x < 0.10:
                rec[COUNT] = r.choice([0, 1, 0xffffffff, 65536])
            for k in range(3):
                if r.random() < 0.2:
                    rec[MASKS.start + k] = sum(set(r.choice(KIND_BITS) for _ in range(r.randint(1, 3))))
                if r.random() < 0.15:
                    rec[CLASSES.start + k] = r.choice(classes)
            if r.random() < 0.05:
                rec[AUX_KIND] = AUX_CFUNC
                rec[AUX] = r.choice(CFUNCS)
        f["prof"] = sorted(records.values())
    by_length = {}
    for f in profile["functions"]:
        by_length.setdefault(len(f["bytecode"]), []).append(f)
    for fs in by_length.values():
        if len(fs) >= 2 and r.random() < 0.5:
            a, b = r.sample(fs, 2)
            a["prof"], b["prof"] = b["prof"], a["prof"]
    return profile


def sabotage(text):
    """The generated C with its integer additions made wrong where the first operand is 3."""
    if SABOTAGE not in text:
        raise ValueError(f"the generated code has no {SABOTAGE}, which the negative control changes")
    return SABOTAGE_MACRO + text.replace(SABOTAGE, SABOTAGED) + "#undef nat_sabotaged_add\n"


def activity_failures(variant, runs, must_find):
    """What the runs of a variant's code in a batch, (mode, counters, functions that found code,
    (fingerprint, file) of those whose code ran) of each, do not show of native code doing its part:
    in each mode, native code has to be entered and run, that of a function of the programs' own
    among it; every function of must_find (fingerprint: name) has to find its code."""
    out = []
    for mode in dict.fromkeys(m for m, *_ in runs):
        stats = [sum(c) for c in zip(*(r[1] or [0] * 6 for r in runs if r[0] == mode))]
        ran = set().union(*(r[3] for r in runs if r[0] == mode))
        failure = check.activity_failure({"common": set()}, stats, ran, True, None)
        if failure:
            out.append(f"[{variant}, {mode}] in every run of every program together: {failure}")
    attached = set().union(*(r[2] for r in runs))
    out += [f"[{variant}] {name} (fingerprint {fp}) got native code but did not find it"
            for fp, name in sorted(must_find.items()) if fp not in attached]
    return out


def new_dir(path):
    """A new directory at path, or at path.2, path.3, ... if it exists."""
    for k in range(1, 1000):
        d = path if k == 1 else path.with_name(f"{path.name}.{k}")
        try:
            d.mkdir(parents=True)
            return d
        except FileExistsError:
            continue
    raise RuntimeError(f"no free name for {path}")


def modes(args):
    """The entry modes of --modes that the build runs: without the verifier, not the loop modes."""
    return [m for m in args.modes.split(",") if m and not (args.no_verify and m.startswith("loops"))]


def run_args(i):
    """The runner's arguments for input i: __mode, and from 2 on, every second one with the scripts
    written out as bytecode and read back."""
    return ["-N", f"__mode={i}"] + (["--from-bytecode"] if i >= 2 and i % 2 == 0 else [])


def command(binary, program, i, env):
    """The shell command of a run, with the variables that check.run() sets."""
    variables = [f"{k}={shlex.quote(str(v))}" for k, v in {**check.RUN_ENV, **env}.items()]
    return " ".join([f"cd {shlex.quote(str(program['cwd']))} &&", *variables,
                     shlex.join([str(binary), *run_args(i), *program["args"]])])


def describe(r):
    tail = r["stderr"][-1500:].replace("\n", "\n      ")
    return f"status {r['status']}, result {r['result']!r}, stderr ends:\n      {tail}"


def first_difference(x, y):
    """The first position where two strings differ, or the length of the shorter one."""
    n = min(len(x), len(y))
    k = next((k for k in range(0, n, 4096) if x[k:k + 4096] != y[k:k + 4096]), n)
    return next((i for i in range(k, min(k + 4096, n)) if x[i] != y[i]), n)


def difference(out, ref):
    """Where an output first differs from the interpreter's, with some of each around it."""
    a, b = out.splitlines(), ref.splitlines()
    for n, (x, y) in enumerate(zip(a, b)):
        if x != y:
            k = first_difference(x, y)
            return (f"line {n + 1}, column {k + 1}: {x[max(0, k - 60):k + 60]!r}, "
                    f"the interpreter's: {y[max(0, k - 60):k + 60]!r}")
    return f"{len(a)} lines, the interpreter's {len(b)}" if len(a) != len(b) else "the same"


class Session:
    """The settings, the builds without generated code, shared by the batches, and the totals."""

    def __init__(self, args, pool):
        self.args = args
        self.pool = pool
        self.engine = args.engine.resolve()
        self.out = args.out.resolve()
        # this session's: a batch keeps copies of those it used
        self.builds_dir = new_dir(self.out / "builds")
        self.extra = (check.SANITIZE if args.sanitize else []) + args.cflag
        self.debugger = ["-DCONFIG_DEBUGGER"] if args.debugger else []
        self.variants = [v for v in args.variants.split(",") if v]
        self.modes = modes(args)
        self.lock = threading.Lock()
        self.built = {}
        # per variant: runs, the same as the interpreter, and the sums of the counters of check.STATS
        self.totals = {}
        self.batches = self.programs = self.runs = 0
        self.failures = []
        # runs of the sabotaged code that end as the interpreter's and print otherwise, and runs of it
        self.control = [0, 0]

    def runner(self, kind, inline, debugger=None):
        """The future of the reference ("ref") or profiling ("prof") runner of a setting of call
        inlining (and of the debugger, by default the session's), built on first use."""
        debugger = self.debugger if debugger is None else debugger
        name = f"runner-{kind}{'-inlining' if inline else ''}{'-debugger' if debugger else ''}"
        with self.lock:
            if name not in self.built:
                defines = debugger + (check.INLINING if inline else [])
                if kind == "prof":
                    defines += check.TIER + ["-DCONFIG_NATIVE_PROFILE"]
                self.built[name] = self.pool.submit(check.build, self.args.cc, self.engine, self.builds_dir / name,
                                                    defines, self.extra, self.builds_dir / f"{name}.log")
            return self.built[name]

    def log(self, line):
        with self.lock:
            with open(self.out / "log.txt", "a") as f:
                f.write(line + "\n")
        print(line, flush=True)


def batch(s, seeds, files):
    """Checks the programs of the seeds, or the files, as one batch, and adds to the session's totals."""
    args = s.args
    started = time.time()
    size = args.batch
    label = f"seeds {seeds[0]}-{seeds[-1]}" if not files else "programs " + ", ".join(f.name for f in files)
    work = new_dir(s.out / (f"batch-{seeds[0]}-{seeds[-1]}" if not files else "programs"))
    prof_inline, run_inline = inlining(args.call_inlining, seeds, size)
    progs = []
    if files:
        for f in files:
            (work / f.name).write_bytes(f.read_bytes())
            progs.append({"name": f.name, "cwd": work, "args": [f.name]})
    else:
        for seed in seeds:
            (work / f"p{seed}.js").write_text(fuzz_program.program(seed))
            progs.append({"name": f"p{seed}.js", "cwd": work, "args": [f"p{seed}.js"]})
    variant_seed = seeds[0]
    failures = []
    # programs that native code does not run, as their interpreter or profiling runs failed
    broken = set()
    pool = s.pool
    # the session's builds the batch uses, which it copies if it is kept, and which its commands name
    used = [s.runner("ref", run_inline), s.runner("prof", prof_inline)]
    if "debugger" in s.variants:
        used.append(s.runner("prof", prof_inline, [] if s.debugger else ["-DCONFIG_DEBUGGER"]))
    used = [b.result() for b in used]
    ref_bin, prof_bin = used[:2]
    # __mode of a run: 0, the values that the profile saw, then others
    inputs = range(args.wild_runs + 1)
    cells = [(p["name"], i) for p in progs for i in inputs]
    by_name = {p["name"]: p for p in progs}
    refs = dict(zip(cells, pool.map(lambda c: check.run(ref_bin, by_name[c[0]], run_args(c[1]), {}, args.timeout,
                                                        OUTPUT_LIMIT), cells)))
    for (name, i), r in refs.items():
        if r["status"] != 0:
            broken.add(name)
            failures.append(f"[interpreter, input {i}] {name}: {describe(r)}\n"
                            f"  run: {command(work / ref_bin.name, by_name[name], i, {})}")

    # the profiling runs: (directory, binary, input, whether it has to print what the interpreter prints)
    profiling = {"profile": ("profiles", prof_bin, 0, prof_inline == run_inline)}
    if "wild" in s.variants:
        profiling["wild"] = ("profiles-wild", prof_bin, 1, prof_inline == run_inline)
    if "debugger" in s.variants:
        profiling["debugger"] = ("profiles-debugger", used[2], 0, False)
    dirs = {k: [work / d / p["name"] for p in progs] for k, (d, *_) in profiling.items()}
    for ds in dirs.values():
        for d in ds:
            d.mkdir(parents=True)

    def profile(cell):
        k, n = cell
        _, binary, i, compare = profiling[k]
        p = progs[n]
        r = check.run(binary, p, run_args(i), {"QJS_NATIVE_PROFILE_DIR": str(dirs[k][n])}, args.timeout,
                      OUTPUT_LIMIT)
        failure = check.profiling_failure(r, refs[(p["name"], i)], compare)
        if failure:
            broken.add(p["name"])
            failures.append(f"[{k} profiling run, input {i}] {p['name']}: {failure}: {describe(r)}\n"
                            f"  run: {command(work / binary.name, p, i, {'QJS_NATIVE_PROFILE_DIR': dirs[k][n]})}")
    list(pool.map(profile, [(k, n) for k in profiling for n in range(len(progs))]))
    for d in check.without_profile(d for ds in dirs.values() for d in ds):
        broken.add(d.name)
        failures.append(f"[{d.parent.name}] {d.name}: no profile was written")

    if "scrambled" in s.variants:
        dirs["scrambled"] = [work / "profiles-scrambled" / d.name for d in dirs["profile"]]
        for n, (src, dst) in enumerate(zip(dirs["profile"], dirs["scrambled"])):
            dst.mkdir(parents=True)
            for k, f in enumerate(sorted(src.glob("*.json"))):
                p = scramble(json.loads(f.read_text()), variant_seed * 1000 + n * 10 + k)
                (dst / f.name).write_text(json.dumps(p))
    if "perturb" in s.variants:
        dirs["perturb"] = dirs["profile"]
    if args.negative_control:
        dirs["sabotaged"] = dirs["profile"]
    options = {"perturb": ["--perturb", str(variant_seed)], "scrambled": ["--hot", "30"]}
    defines = (check.TIER + s.debugger + ([] if args.no_verify else ["-DCONFIG_NATIVE_VERIFY"])
               + (check.INLINING if run_inline else []))

    def make(variant):
        gen = work / f"gen-{variant}.c"
        failure = check.translate(args.translator, s.engine, dirs[variant], gen, options.get(variant, []),
                                  work / f"translate-{variant}.log")
        if failure:
            failures.append(f"[{variant}] {failure}")
        if variant == "sabotaged":
            gen.write_text(sabotage(gen.read_text()))
        return check.build(args.cc, s.engine, work / f"runner-{variant}",
                           defines + [f'-DCONFIG_NATIVE_INCLUDE="{gen}"'], s.extra, work / f"runner-{variant}.log")
    building = time.time()
    made = {v: pool.submit(make, v) for v in [*s.variants, "sabotaged"] if v in dirs}
    binaries = {}
    for v, future in made.items():
        try:
            binaries[v] = future.result()
        except (RuntimeError, ValueError) as e:
            failures.append(f"[{v}] {e}")

    def check_run(cell):
        """A run of a variant's code, compared with the interpreter's as it finishes: whether it gives
        the same, its counters, and if not (but for the sabotaged code, which only has to end as the
        interpreter's run does), what differs. Its output is not kept."""
        v, m, p, i = cell
        env = {**check.NATIVE_ENV, **check.MODES[m]}
        r = check.run(binaries[v], p, run_args(i), env, args.timeout, OUTPUT_LIMIT)
        ref = refs[(p["name"], i)]
        ok = check.same(r, ref)
        failure = None
        if v == "sabotaged" and r["status"] != ref["status"]:
            failure = (f"[{v}, {m}, input {i}] {p['name']}: the sabotaged code, whose integer additions are only "
                       f"wrong, does not end as the interpreter's run: {describe(r)}\n"
                       f"  run: {command(binaries[v], p, i, env)}")
        elif not ok and v != "sabotaged":
            failure = (f"[{v}, {m}, input {i}] {p['name']}: {describe(r)}\n"
                       f"  interpreter: {describe(ref)}\n"
                       f"  stderr first differs at {difference(r['stderr'], ref['stderr'])}\n"
                       f"  run: {command(binaries[v], p, i, env)}\n"
                       f"  interpreter run: {command(work / ref_bin.name, p, i, {})}")
        return ok, r["stats"], failure, r["attached"], r["ran"]

    running = time.time()
    runs = [(v, m, p, i) for v in binaries for m in s.modes for p in progs for i in inputs if p["name"] not in broken]
    results = list(pool.map(check_run, runs))
    ran_for = time.time() - running
    # what native code did, but in a program of --program, which may have been reduced to code that
    # gets none; where the profiling build and the others differ in call inlining, the code of
    # functions with inlined calls is not found
    if not files:
        for v in [v for v in binaries if v != "sabotaged"]:
            done = [(m, rec[1], rec[3], rec[4]) for (w, m, _, _), rec in zip(runs, results) if w == v]
            must_find = {}
            if v in FOUND and prof_inline == run_inline:
                plain = check.plain_functions(d for d in dirs[v] if d.name not in broken)
                if v == "debugger":
                    # what the session's build runs too
                    plain &= check.plain_functions(d for d in dirs["profile"] if d.name not in broken)
                must_find = {fp: name for fp, name in check.TRANSLATED.findall((work / f"gen-{v}.c").read_text())
                             if fp in plain and not (s.debugger and name.split(" ", 1)[-1] == BREAKPOINT_TARGET)}
            failures += activity_failures(v, done, must_find)
    totals = {}
    control = [0, 0]
    for (v, m, p, i), (ok, stats, failure, _, _) in zip(runs, results):
        t = totals.setdefault(v, [0] * 8)
        t[0] += 1
        t[1] += ok
        for k, x in enumerate(stats or [0] * 6):
            t[k + 2] += x
        if v == "sabotaged":
            control[0] += not ok and not failure
            control[1] += 1
        if failure:
            failures.append(failure)
    setting = (f"call inlining {'on' if prof_inline else 'off'} in the profiling build, "
               f"{'on' if run_inline else 'off'} in the others")
    if args.negative_control and not control[0]:
        failures.append(f"negative control: none of the {control[1]} runs of the sabotaged code differs from the "
                        "interpreter")
    if failures:
        for b in used:
            shutil.copy2(b, work / b.name)
            shutil.copy2(b.with_name(b.name + ".log"), work / (b.name + ".log"))
        made_by = (f"{label[0].upper()}{label[1:]}, {setting}, variant seed {variant_seed}; "
                   f"{shlex.join(sys.argv[1:])}. The generated C of each variant was made by the first line of its "
                   "translate-*.log and built by the first line of its runner-*.log"
                   + ("; that of the sabotaged code was changed after its translation, by sabotage() of fuzz.py"
                      if args.negative_control else "")
                   + f"; the interpreter and the profiling build are {ref_bin.name} and {prof_bin.name}.\n\n")
        (work / "failures.txt").write_text(made_by + "\n\n".join(failures) + "\n")
    elif not args.keep:
        shutil.rmtree(work)
    entered = sum(t[3] for v, t in totals.items() if v != "sabotaged")
    ran = sum(t[7] for v, t in totals.items() if v != "sabotaged")
    s.log(f"{label} ({setting}): {len(progs)} programs, {len(binaries)} variants, "
          f"{len(runs)} runs, native code entered {entered} times, ran {ran}; "
          + (f"negative control: {control[0]} of {control[1]} sabotaged runs differ; " if args.negative_control
             else "")
          + f"{len(failures)} failures{f', see {work}' if failures else ''}; {time.time() - started:.0f} s "
          f"(profiling {building - started:.0f} s, native builds {running - building:.0f} s, runs {ran_for:.0f} s)")
    with s.lock:
        s.batches += 1
        s.programs += len(progs)
        s.runs += len(runs)
        s.failures += [f"{work.name}: {f.splitlines()[0]}" for f in failures]
        for v, t in totals.items():
            s.totals[v] = [a + b for a, b in zip(s.totals.get(v, [0] * 8), t)]
        s.control = [a + b for a, b in zip(s.control, control)]


def main():
    started = time.time()
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--engine", type=Path, default=check.ROOT / "servo-quickjs" / "quickjs")
    parser.add_argument("--translator", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--cc", default=os.environ.get("CC", "cc"))
    parser.add_argument("--cflag", action="append", default=[], help="another flag for every build (repeatable)")
    parser.add_argument("--seconds", type=float, default=0,
                        help="start no batch after this many seconds (0: run the seeds to their end)")
    parser.add_argument("--seeds", default="1-",
                        help="the seeds of the programs: FROM-TO, FROM- (no end, with --seconds) or one")
    parser.add_argument("--batch", type=int, default=6, help="programs per batch, which share their native code")
    parser.add_argument("--wild-runs", type=int, default=3,
                        help="runs of each program with other values than the profile's, each with others")
    parser.add_argument("--program", type=Path, action="append", default=[],
                        help="check these programs as one batch instead (repeatable), to reduce a failure")
    parser.add_argument("--variants", default=DEFAULT_VARIANTS,
                        help=f"the native code each batch is checked with, comma separated, of {', '.join(VARIANTS)}")
    parser.add_argument("--modes", default=",".join(check.MODES), help="entry modes of check.py, comma separated")
    parser.add_argument("--sanitize", action="store_true", help="build with ASan and UBSan, leaks checked")
    parser.add_argument("--call-inlining", choices=("off", "on", "profile", "run", "mixed"), default="off",
                        help="start runtimes with call inlining on (Q85): in every build, in the profiling build "
                             "only, in the others only, or by batch in the profiling build only and in the others "
                             "only")
    parser.add_argument("--no-verify", action="store_true",
                        help="build the native code without the verifier, which the loop modes need")
    parser.add_argument("--debugger", action="store_true",
                        help="build every engine with the debugger: the programs then stop at breakpoints")
    parser.add_argument("--negative-control", action="store_true",
                        help="also run a copy of the code of the profiles as recorded with wrong integer additions, "
                             "of which runs have to differ from the interpreter, in every batch")
    parser.add_argument("--keep", action="store_true", help="keep the batches whose runs all agree")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 1, help="processes at a time (builds and runs)")
    parser.add_argument("--timeout", type=int, default=300, help="seconds a run may take")
    args = parser.parse_args()
    try:
        first, last = seed_range(args.seeds)
    except ValueError as e:
        parser.error(str(e))
    variants = [v for v in args.variants.split(",") if v]
    if not variants or any(v not in VARIANTS for v in variants):
        parser.error(f"--variants takes one or more of {', '.join(VARIANTS)}")
    if len(set(variants)) != len(variants):
        parser.error("--variants names a variant twice")
    if any(m not in check.MODES for m in args.modes.split(",") if m):
        parser.error(f"--modes takes {', '.join(check.MODES)}")
    if not modes(args):
        parser.error("--modes leaves no entry mode (the loop modes need the verifier)")
    if args.batch < 1 or args.jobs < 1 or args.wild_runs < 1:
        parser.error("--batch, --jobs and --wild-runs take a number from 1")
    if not math.isfinite(args.seconds) or args.seconds < 0:
        parser.error("--seconds takes a number from 0")
    if not args.seconds and last is None and not args.program:
        parser.error("--seeds without an end needs --seconds")

    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        s = Session(args, pool)
        s.log(f"{time.strftime('%Y-%m-%d %H:%M:%S')}: {' '.join(sys.argv[1:])}")
        todo = iter([[first]] if args.program else batches(first, last, args.batch))
        todo_lock = threading.Lock()

        # set when the fuzzer itself fails (a build of the session's, the file system): the batch's
        # directory stays, and no batch starts
        stop = threading.Event()

        def worker():
            while not stop.is_set() and (not args.seconds or time.time() - started < args.seconds):
                with todo_lock:
                    seeds = next(todo, None)
                if seeds is None:
                    return
                try:
                    batch(s, seeds, args.program)
                except Exception as e:
                    stop.set()
                    s.log(f"seeds {seeds[0]}-{seeds[-1]}: the fuzzer failed: {e!r}")
                    with s.lock:
                        s.failures.append(f"seeds {seeds[0]}-{seeds[-1]}: the fuzzer failed: {e!r}")
        # two batches at a time, so that one's runs fill the processors while the other builds
        workers = [threading.Thread(target=worker) for _ in range(1 if args.program or args.jobs < 2 else 2)]
        for w in workers:
            w.start()
        for w in workers:
            w.join()
    if not s.failures:
        shutil.rmtree(s.builds_dir)
    if not s.batches:
        s.failures.append("no batch was checked")

    s.log(f"{'variant':10} {'runs':>7} {'same':>7} {'attached':>9} {'entered':>11} {'left':>10} {'dropped':>8} "
          f"{'handed over':>11} {'ran':>11}")
    for v, t in s.totals.items():
        s.log(f"{v:10} {t[0]:>7} {t[1]:>7} {t[2]:>9} {t[3]:>11} {t[4]:>10} {t[5]:>8} {t[6]:>11} {t[7]:>11}")
    for f in s.failures:
        print(f, file=sys.stderr)
    s.log(f"{s.programs} programs, {s.runs} runs, {time.time() - started:.0f} s: "
          + (f"{len(s.failures)} failures, see {s.out}" if s.failures else "all the same as the interpreter")
          + (f"; negative control: {s.control[0]} of {s.control[1]} sabotaged runs differ" if args.negative_control
             else ""))
    return 1 if s.failures else 0


if __name__ == "__main__":
    sys.exit(main())
