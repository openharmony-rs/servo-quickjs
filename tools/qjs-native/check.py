#!/usr/bin/env python3
"""Run the native tier's pipeline (patch Q96) on test programs and compare with the interpreter.

A profiling build of the benchmark runner (bench/runner.c) runs every program and records its
profile; qjs-native translates the profiles as recorded and scrambled (--perturb); a build with
each generated file and the verifier (CONFIG_NATIVE_VERIFY) runs every program again with native
code on, in four entry modes, and has to give the output of a build without the tier. Native code
has to run: every function that got code from the profiles as recorded has to find it, and every
program has to enter native code and, with those profiles, run the native code of one of its own
functions and return to the interpreter at most as often as the manifest allows; the functions the
manifest names hot have to get code. --cross adds profiles of a build that differs in one setting,
whose code has to give the same output too, and for the debugger, be found and run as well, within
the same bound on returns. A program whose entry gives the position of a function that a native
kernel (patch Q86) takes (`kernel`) runs again with the kernels on, and with native code off: where
the kernel applies, it runs and that function's native code does not; elsewhere that native code
runs. See HACKING.md, "Native code".
"""

import argparse
import concurrent.futures
import functools
import io
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SANITIZE = ["-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-fno-omit-frame-pointer"]
TIER = ["-DCONFIG_NATIVE", "-DCONFIG_NATIVE_ENV"]
INLINING = ["-DCONFIG_CALL_INLINING_BY_DEFAULT"]
# a run with native code, with the counters and the traces that run() reads
NATIVE_ENV = {"QJS_NATIVE": "1", "QJS_NATIVE_STATS": "1", "QJS_NATIVE_TRACE": "attached"}
# what every run has unless its own variables say otherwise: leaks checked, the native kernels (Q86) off
RUN_ENV = {"ASAN_OPTIONS": "detect_leaks=1", "QJS_NATIVE_KERNELS": "0"}
# The entry modes: as built; never dropped; and with the verifier, every loop offered at once or entered
# at loops only.
MODES = {
    "default": {},
    "kept": {"QJS_NATIVE_MAX_LEFTS": "255"},
    "loops": {"QJS_NATIVE_MAX_LEFTS": "255", "QJS_NATIVE_LOOP_ALWAYS": "1"},
    "loops-only": {"QJS_NATIVE_MAX_LEFTS": "255", "QJS_NATIVE_LOOP_ALWAYS": "1", "QJS_NATIVE_LOOP_ONLY": "1"},
}
STATS = re.compile(r"^native: attached=(\d+) entered=(\d+) left=(\d+) dropped=(\d+) handed_over=(\d+) ran=(\d+)$",
                   re.MULTILINE)
ATTACHED = re.compile(r"^native attached: ([0-9a-f]{16}) .*$", re.MULTILINE)
# the fingerprint and the file of a function whose native code ran
RAN = re.compile(r"^native ran: ([0-9a-f]{16}) (.*?):\d+:\d+ .*$", re.MULTILINE)
# the file of the runner's own script
HOST = "<host>"
TRANSLATED = re.compile(r'\.fingerprint = 0x([0-9a-f]{16})ull,.*\.name = "([^"]*)"')
# how many times a native kernel (Q86) ran, which bench/runner.c prints with the counters
KERNEL_RUNS = re.compile(r"^native kernels: runs=(\d+)$", re.MULTILINE)
UNMATCHED = re.compile(r"(\d+) not matching their fingerprint or SHA-256")
# The settings a profiling build of --cross differs in from the others.
CROSS = ("debugger", "call-inlining")
# The engine sources whose identity profiles carry and generated code checks: NATIVE_ENGINE_FILES of
# servo-quickjs/build.rs.
ENGINE_FILES = ("quickjs.c", "quickjs.h", "quickjs-atom.h", "quickjs-opcode.h", "quickjs-native.h",
                "quickjs-native-rt.h", "quickjs-native-op.h", "quickjs-native-cfuncs.h", "cutils.h", "list.h",
                "dtoa.h")


@functools.cache
def engine_id(engine):
    """CONFIG_NATIVE_ENGINE_ID of the engine sources, as servo-quickjs/build.rs computes it."""
    h = 0xcbf29ce484222325
    for name in ENGINE_FILES:
        for b in (engine / name).read_bytes().replace(b"\r", b""):
            h = ((h ^ b) * 0x100000001b3) & 0xffffffffffffffff
    return h


def programs(suite, suite_filter, manifest):
    """The programs to run: the workloads of the benchmark suite whose name starts with the filter,
    run from bench/, and those of the manifest, run from its directory. Their common files are
    those that every other program of the suite or of the manifest runs too."""
    out = []
    manifest_out = []
    max_left = 0.25
    progs = []
    if manifest:
        with open(manifest, "rb") as f:
            m = tomllib.load(f)
        max_left = m.get("max_left", max_left)
        progs = m.get("program", [])
    with open(suite, "rb") as f:
        for w in tomllib.load(f).get("workload", []):
            if not w["name"].startswith(suite_filter):
                continue
            args = []
            for name, value in w.get("strings", {}).items():
                args += ["-D", f"{name}={value}"]
            for name, value in w.get("numbers", {}).items():
                args += ["-N", f"{name}={value}"]
            args += w["files"]
            for call in w.get("calls", []):
                args += ["-c", call]
            out.append({"name": w["name"], "cwd": suite.parent, "args": args + ["--result", "__check"],
                        "profile_args": [], "run_args": [], "expect": w.get("expect"), "max_left": max_left,
                        "inlining_only": False, "breakpoints": False, "files": w["files"], "hot": [],
                        "kernel": None})
    for p in progs:
        numbers = lambda table: [a for k, v in table.items() for a in ("-N", f"{k}={v}")]
        texts = [a for k, v in p.get("texts", {}).items()
                 for a in ("-D", f"{k}={(manifest.parent / v).read_text()}")]
        manifest_out.append({"name": "native/" + p["name"], "cwd": manifest.parent,
                             "args": numbers(p.get("numbers", {})) + texts + p["files"],
                             "profile_args": numbers(p.get("profile", {})), "run_args": numbers(p.get("run", {})),
                             "expect": None, "max_left": p.get("max_left", max_left),
                             "inlining_only": p.get("inlining_only", False),
                             "breakpoints": p.get("breakpoints", False), "files": p["files"],
                             "hot": p.get("hot", []), "kernel": p.get("kernel")})
    for group in (out, manifest_out):
        common = set.intersection(*(set(p["files"]) for p in group)) if len(group) > 1 else set()
        for p in group:
            p["common"] = common
    for p in out + manifest_out:
        # an entry returns to the interpreter at most once, so a bound of 1 cannot fail
        if not 0 <= p["max_left"] < 1:
            raise ValueError(f"{p['name']}: max_left = {p['max_left']}, not from 0 to below 1")
    return out + manifest_out


def label(name):
    """A file's name as the generated table and the trace have it (`c_text` of
    tools/qjs-native/src/compile.rs: keep the two the same)."""
    return "".join(c if " " <= c <= "~" and c not in '*/"\\?' else "_" for c in name)


def missing_hot(program, names):
    """The functions that the manifest names as hot for the program (`hot`) and that none of the
    names of the generated table ("<file>:<line>:<column> <function>") gives to one of its own files."""
    own = {label(f) for f in set(program["files"]) - program["common"]}
    got = {(n.split(" ", 1)[0].rsplit(":", 2)[0], n.split(" ", 1)[1]) for n in names if " " in n}
    return [h for h in program["hot"] if not any((f, h) in got for f in own)]


def plain_functions(dirs):
    """The fingerprints of the functions of the profiles in the directories that are not
    generators or async functions: what a call looks up native code for."""
    fps = set()
    for d in dirs:
        for f in d.glob("*.json"):
            fps |= {fn["fp"] for fn in json.loads(f.read_text())["functions"] if fn["func_kind"] == 0}
    return fps


def build(cc, engine, out, defines, extra, log):
    """The runner, with its test globals (RUNNER_TESTS), against the engine sources, with build.rs's
    flags and the defines."""
    version = (engine / "VERSION").read_text().strip()
    if "-DCONFIG_NATIVE" in defines:
        defines = [*defines, f"-DCONFIG_NATIVE_ENGINE_ID=0x{engine_id(engine):016x}ull"]
    cmd = [cc, "-O2", "-g", "-fwrapv", "-w", "-D_GNU_SOURCE", f'-DCONFIG_VERSION="{version}"',
           "-DJS_NAN_BOX_CHECK_POINTERS", "-DRUNNER_TESTS", *extra, *defines, f"-I{engine}", "-o", str(out),
           str(ROOT / "bench" / "runner.c"),
           *(str(engine / f) for f in ("quickjs.c", "dtoa.c", "libregexp.c", "libunicode.c", "cutils.c")),
           "-lm", "-lpthread"]
    with open(log, "w") as f:
        f.write(shlex.join(cmd) + "\n")
        f.flush()
        if subprocess.run(cmd, stdout=f, stderr=subprocess.STDOUT, check=False).returncode != 0:
            raise RuntimeError(f"building {out.name} failed, see {log}")
    return out


def translate(translator, engine, dirs, gen, opts, log):
    """Native code for the profiles of the directories, into gen, with the translator's options and
    its command and report in log; what is wrong with it, or None. Raises if the translator fails."""
    cmd = [str(translator), *map(str, dirs), "-o", str(gen), "--report", "--engine", f"{engine_id(engine):016x}",
           *opts]
    with open(log, "w") as f:
        f.write(shlex.join(cmd) + "\n")
        f.flush()
        if subprocess.run(cmd, stdout=f, stderr=subprocess.STDOUT, check=False).returncode != 0:
            raise RuntimeError(f"the translator failed, see {log}")
    m = UNMATCHED.search(log.read_text())
    if not m or int(m.group(1)):
        return f"the translator's fingerprint or SHA-256 of functions differs from the engine's, see {log}"
    return None


def bounded_run(cmd, cwd, env, timeout, limit):
    """(exit status, stdout, stderr) of a command, decoded as UTF-8 with their line ends, but with "too
    much output" as the status and nothing read if it writes more than limit bytes to either."""
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        status = subprocess.run(cmd, cwd=cwd, env=env, stdout=out, stderr=err, timeout=timeout,
                                check=False).returncode
        if max(os.fstat(f.fileno()).st_size for f in (out, err)) > limit:
            return "too much output", "", ""
        texts = []
        for f in (out, err):
            f.seek(0)
            with io.TextIOWrapper(f, encoding="utf-8", errors="replace", newline="") as t:
                texts.append(t.read())
        return status, *texts


def program_output(stderr):
    """stderr without the lines of the counters and traces, and the others with their line ends."""
    *lines, last = stderr.split("\n")
    return "".join(f"{line}\n" for line in lines
                   if not any(p.fullmatch(line) for p in (STATS, ATTACHED, RAN, KERNEL_RUNS))) + last


def run_env(env):
    """The environment of a run: the caller's without the variables of the tier and of call inlining, which
    only env sets, and with leaks checked and the native kernels off unless env says otherwise."""
    e = {k: v for k, v in os.environ.items()
         if not k.startswith("QJS_NATIVE") and k not in ("QJS_CALL_INLINING", "DEBUGINFOD_URLS")}
    return {**e, **RUN_ENV, **env}


def run(binary, program, extra_args, env, timeout, limit=None):
    """(exit status, result, stderr without the counters and traces, counters, functions that found
    native code, (fingerprint, file) of those whose native code ran, kernel runs) of one run; with
    limit, of bounded_run()."""
    e = run_env(env)
    cmd = [str(binary), *extra_args, *program["args"]]
    try:
        if limit is None:
            proc = subprocess.run(cmd, cwd=program["cwd"], env=e, capture_output=True, timeout=timeout, check=False)
            status = proc.returncode
            stdout, stderr = (b.decode(errors="replace") for b in (proc.stdout, proc.stderr))
        else:
            status, stdout, stderr = bounded_run(cmd, program["cwd"], e, timeout, limit)
    except subprocess.TimeoutExpired:
        status = "timeout"
    if status in ("timeout", "too much output"):
        return {"status": status, "result": None, "stderr": "", "stats": None, "attached": set(), "ran": set(),
                "kernel_runs": None}
    result = None
    for line in reversed(stdout.splitlines()):
        if line.startswith("{"):
            result = json.loads(line).get("result")
            break
    stats = [tuple(map(int, m)) for m in STATS.findall(stderr)]
    kernel_runs = [int(m) for m in KERNEL_RUNS.findall(stderr)]
    return {"status": status, "result": result, "stderr": program_output(stderr),
            "stats": [sum(column) for column in zip(*stats)] if stats else None,
            "attached": set(ATTACHED.findall(stderr)), "ran": set(RAN.findall(stderr)),
            "kernel_runs": sum(kernel_runs) if kernel_runs else None}


def activity_failure(program, stats, ran, must_run, max_left):
    """Why the counters and the functions whose native code ran (run()'s "ran") of a run do not show
    that native code was entered; with must_run, that the native code of one of the program's own
    functions ran rather than refused the frame; with max_left, that it returned to the interpreter
    at most that often per entry. None if they do."""
    entered, left, handed_over, runs = stats[1], stats[2], stats[4], stats[5]
    if not entered:
        return "native code was not entered"
    if must_run and not runs:
        return f"native code did not run ({entered} entries, all refused)"
    common = {label(f) for f in program["common"]}
    if must_run and not {fp for fp, f in ran if f != HOST and f not in common}:
        return "native code of the program's own functions did not run, only of " + (
            ", ".join(sorted({f for _, f in ran})) or "none")
    if max_left is not None and left + handed_over > max_left * entered:
        return (f"native code returned to the interpreter {left + handed_over} times in {entered} entries, more "
                f"than max_left = {max_left}")
    return None


def kernel_failure(program, r, translated, applies, native):
    """Why a run of a program whose function at `kernel` (file:line:column) a native kernel (Q86)
    takes does not show which of the two ran, or None: the kernel has to run if it applies (it was
    on, with call inlining), and not otherwise; the native code of that function (in the generated
    table's (fingerprint, name) pairs `translated`) has to run if `native` is True, and not if it is
    False."""
    runs = r["kernel_runs"]
    if runs is None:
        return "the runner printed no count of kernel runs"
    if applies and not runs:
        return "the native kernel did not run"
    if not applies and runs:
        return f"the native kernel ran {runs} times"
    fps = {fp for fp, n in translated if n.split(" ", 1)[0] == label(program["kernel"])}
    ran = any(fp in fps for fp, _ in r["ran"])
    if native is not None and ran != native:
        return f"native code of {program['kernel']} {'did not run' if native else 'ran'}"
    return None


def same(a, b):
    return a["status"] == b["status"] and a["result"] == b["result"] and a["stderr"] == b["stderr"]


def profiling_failure(r, ref, compare):
    """What is wrong with a profiling run r, or None: it has to succeed, and where it runs as the
    others do (compare), give the output of the interpreter's run ref."""
    if r["status"] != 0:
        return f"the profiling build gives status {r['status']}"
    if compare and not same(r, ref):
        return "the profiling build gives another output"
    return None


def without_profile(dirs):
    """The directories that hold no profile."""
    return [d for d in dirs if next(d.glob("*.json"), None) is None]


def with_profiles(dirs):
    """The directories that hold more than one profile, with how many: a run of the runner makes one
    runtime, whose writes (also those that SIGUSR2 asks for) replace each other."""
    return {d: n for d in dirs if (n := len(list(d.glob("*.json")))) > 1}


def main():
    started = time.time()
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--engine", type=Path, default=ROOT / "servo-quickjs" / "quickjs")
    parser.add_argument("--translator", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--cc", default=os.environ.get("CC", "cc"))
    parser.add_argument("--cflag", action="append", default=[], help="another flag for every build (repeatable)")
    parser.add_argument("--suite", type=Path, default=ROOT / "bench" / "suite.toml")
    parser.add_argument("--suite-filter", default="kernels/", help="workloads of the suite whose name starts with this")
    parser.add_argument("--manifest", type=Path, default=ROOT / "servo-quickjs" / "tests" / "native" / "programs.toml")
    parser.add_argument("--filter", default="", help="only programs whose name contains this")
    parser.add_argument("--seeds", default="1,2", help="seeds of the scrambled profiles, comma separated")
    parser.add_argument("--modes", default=",".join(MODES), help="entry modes, comma separated")
    parser.add_argument("--sanitize", action="store_true", help="build with ASan and UBSan, leaks checked")
    parser.add_argument("--call-inlining", choices=("off", "on", "profile", "run"), default="off",
                        help="start runtimes with call inlining on (Q85): in every build, in the profiling "
                             "build only, or in the others only")
    parser.add_argument("--no-verify", action="store_true",
                        help="build the native code without the verifier, which the loop modes need")
    parser.add_argument("--debugger", action="store_true",
                        help="build every engine with the debugger (CONFIG_DEBUGGER), as the shim's default build "
                             "has it: the programs then set breakpoints (__breakpoint of bench/runner.c)")
    parser.add_argument("--cross", default="",
                        help="settings, comma separated (debugger, call-inlining), for each of which a profiling "
                             "build that differs in it profiles the programs; the code made from those profiles "
                             "runs every program in the first mode, and for the debugger also the code made from "
                             "them together with the others, of every other program")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 1)
    parser.add_argument("--timeout", type=int, default=600)
    args = parser.parse_args()

    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    engine = args.engine.resolve()
    cross = [c for c in args.cross.split(",") if c]
    if any(c not in CROSS for c in cross):
        parser.error(f"--cross takes {', '.join(CROSS)}")
    inlining = {"profile": args.call_inlining in ("on", "profile"), "run": args.call_inlining in ("on", "run")}
    progs = [p for p in programs(args.suite.resolve(), args.suite_filter,
                                 args.manifest.resolve() if args.manifest else None)
             if args.filter in p["name"] and (not p["inlining_only"] or inlining["profile"] and inlining["run"])]
    if not progs:
        print("no programs", file=sys.stderr)
        return 2
    sanitize = (SANITIZE if args.sanitize else []) + args.cflag
    debugger = ["-DCONFIG_DEBUGGER"] if args.debugger else []
    inline = {k: INLINING if v else [] for k, v in inlining.items()}
    # the profiling builds: the leg's, and those of --cross
    prof_builds = {"": (debugger, inline["profile"])}
    if "debugger" in cross:
        prof_builds["debugger"] = ([] if args.debugger else ["-DCONFIG_DEBUGGER"], inline["profile"])
    if "call-inlining" in cross:
        prof_builds["call-inlining"] = (debugger, [] if inlining["profile"] else INLINING)
    modes = [m for m in args.modes.split(",") if m and not (args.no_verify and m.startswith("loops"))]
    # native code runs, and is found, when the profiles were recorded as the runs go
    matching = inlining["profile"] == inlining["run"]
    failures = []

    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        builds = [("runner-ref", debugger + inline["run"])]
        builds += [(f"runner-prof{'-' + k if k else ''}", d + TIER + ["-DCONFIG_NATIVE_PROFILE"] + i)
                   for k, (d, i) in prof_builds.items()]
        built = list(pool.map(lambda a: build(args.cc, engine, out / a[0], a[1], sanitize, out / f"{a[0]}.log"),
                              builds))
        ref_bin = built[0]
        prof_bins = dict(zip(prof_builds, built[1:]))
        refs = dict(zip((p["name"] for p in progs),
                        pool.map(lambda p: run(ref_bin, p, p["run_args"], {}, args.timeout), progs)))
        for p in progs:
            r = refs[p["name"]]
            if r["status"] != 0 or (p["expect"] is not None and r["result"] != p["expect"]):
                failures.append(f"{p['name']}: the interpreter gives status {r['status']}, result {r['result']!r}")

        # a directory of profiles per build and program
        prof_dirs = {k: [out / f"profiles{'-' + k if k else ''}" / f"{i:03d}" for i in range(len(progs))]
                     for k in prof_builds}
        for dirs in prof_dirs.values():
            for d in dirs:
                d.mkdir(parents=True, exist_ok=True)
                for f in d.glob("*.json"):
                    f.unlink()

        def profile(cell):
            k, i = cell
            p = progs[i]
            r = run(prof_bins[k], p, p["profile_args"], {"QJS_NATIVE_PROFILE_DIR": str(prof_dirs[k][i])},
                    args.timeout)
            failure = profiling_failure(r, refs[p["name"]], not k and p["profile_args"] == p["run_args"]
                                        and inlining["profile"] == inlining["run"])
            if failure:
                failures.append(f"{p['name']}{f' [{k}]' if k else ''}: {failure}")
        list(pool.map(profile, [(k, i) for k in prof_builds for i in range(len(progs))]))
        missing = set(without_profile(d for dirs in prof_dirs.values() for d in dirs))
        failures += [f"{progs[i]['name']}{f' [{k}]' if k else ''}: no profile was written"
                     for k, dirs in prof_dirs.items() for i, d in enumerate(dirs) if d in missing]
        extra = with_profiles(d for dirs in prof_dirs.values() for d in dirs)
        failures += [f"{progs[i]['name']}{f' [{k}]' if k else ''}: {extra[d]} profiles of one runtime were written"
                     for k, dirs in prof_dirs.items() for i, d in enumerate(dirs) if d in extra]
        if failures:
            print("\n".join(failures), file=sys.stderr)
            return 1

        # name: (profile directories, translator options, modes)
        variants = {"profile": (prof_dirs[""], [], modes)}
        for s in [s for s in args.seeds.split(",") if s]:
            variants[f"perturb-{s}"] = (prof_dirs[""], ["--perturb", s], modes)
        for k in prof_builds:
            if k:
                variants[f"cross-{k}"] = (prof_dirs[k], [], modes[:1])
        if "debugger" in cross:
            # profiles of builds with and without the debugger together, of different programs
            mixed = [prof_dirs["debugger" if i % 2 else ""][i] for i in range(len(progs))]
            variants["mixed"] = (mixed, [], modes[:1])

        def make(variant):
            dirs, opts, _ = variants[variant]
            gen = out / f"gen-{variant}.c"
            failure = translate(args.translator, engine, dirs, gen, opts, out / f"translate-{variant}.log")
            if failure:
                failures.append(f"[{variant}] {failure}")
            defines = (TIER + debugger + ([] if args.no_verify else ["-DCONFIG_NATIVE_VERIFY"])
                       + [f'-DCONFIG_NATIVE_INCLUDE="{gen}"'] + inline["run"])
            return build(args.cc, engine, out / f"runner-{variant}", defines, sanitize, out / f"runner-{variant}.log")
        binaries = dict(zip(variants, pool.map(make, variants)))

        cells = [(v, m, p) for v in variants for m in variants[v][2] for p in progs]

        def check(cell):
            variant, mode, p = cell
            return run(binaries[variant], p, p["run_args"], {**NATIVE_ENV, **MODES[mode]}, args.timeout)
        results = list(pool.map(check, cells))

        # a program with a function that a native kernel takes, again with the kernels on, and both ways
        # with native code off: (variant, mode, program, kernels, native code)
        kernel_progs = [p for p in progs if p["kernel"]]
        kernel_cells = [(v, m, p, True, True) for v in variants for m in variants[v][2] for p in kernel_progs]
        kernel_cells += [("profile", modes[0], p, k, False) for p in kernel_progs for k in (True, False)]

        def check_kernel(cell):
            variant, mode, p, kernels, native = cell
            env = {"QJS_NATIVE": str(int(native)), "QJS_NATIVE_KERNELS": str(int(kernels)), "QJS_NATIVE_STATS": "1",
                   "QJS_NATIVE_TRACE": "attached", **MODES[mode]}
            return run(binaries[variant], p, p["run_args"], env, args.timeout)
        kernel_results = list(pool.map(check_kernel, kernel_cells))

    # the variants whose code has to be found and run: the profiles as recorded, also those of a build
    # with the other setting of the debugger, whose code builds with and without it share
    found = [v for v in ("profile", "cross-debugger", "mixed") if v in variants] if matching else []
    report = []
    totals = {}
    attached = {}
    for (variant, mode, p), r in zip(cells, results):
        ok = same(r, refs[p["name"]])
        stats = r["stats"] or [0] * 6
        t = totals.setdefault((variant, mode), [0] * 7)
        t[0] += ok
        for i in range(6):
            t[i + 1] += stats[i]
        attached.setdefault(variant, set()).update(r["attached"])
        report.append({"program": p["name"], "variant": variant, "mode": mode, "same": ok, "status": r["status"],
                       "stats": r["stats"]})
        where = f"{p['name']} [{variant}, {mode}]"
        if not ok:
            ref = refs[p["name"]]
            failures.append(f"{where}: status {r['status']} (interpreter {ref['status']}), "
                            f"result {r['result']!r} (interpreter {ref['result']!r})"
                            + ("" if r["stderr"] == ref["stderr"] else f", stderr differs:\n{r['stderr'][-2000:]}"))
        elif matching and (variant in found or variant.startswith("perturb-")):
            # scrambled profiles make code that a loop can refuse every time
            failure = activity_failure(p, stats, r["ran"], variant in found, p["max_left"] if variant in found else None)
            if failure:
                failures.append(f"{where}: {failure}")
    # which of the native kernel and the native code of the function it takes ran: the kernel where it
    # applies, the native code where it does not and the code is found
    generated = {v: TRANSLATED.findall((out / f"gen-{v}.c").read_text()) for v in variants}
    as_built = [((v, m, p, False, True), r) for (v, m, p), r in zip(cells, results) if p["kernel"]]
    for (variant, mode, p, kernels, native), r in as_built + list(zip(kernel_cells, kernel_results)):
        where = (f"{p['name']} [{variant}, {mode}, kernels {'on' if kernels else 'off'}, "
                 f"native code {'on' if native else 'off'}]")
        if kernels or not native:
            report.append({"program": p["name"], "variant": variant, "mode": mode, "kernels": kernels,
                           "native": native, "same": same(r, refs[p["name"]]), "status": r["status"],
                           "stats": r["stats"], "kernel_runs": r["kernel_runs"]})
        if not same(r, refs[p["name"]]):
            # the runs as built are compared above
            if kernels or not native:
                failures.append(f"{where}: status {r['status']}, result {r['result']!r}, not the interpreter's")
            continue
        applies = kernels and inlining["run"]
        must_run = False if applies or not native else True if variant in found else None
        failure = kernel_failure(p, r, generated[variant], applies, must_run)
        if failure:
            failures.append(f"{where}: {failure}")
    for variant in variants:
        if variant.startswith("perturb-"):
            continue
        names = TRANSLATED.findall((out / f"gen-{variant}.c").read_text())
        for p in progs:
            for h in missing_hot(p, [n for _, n in names]):
                failures.append(f"{p['name']} [{variant}]: {h}, hot in programs.toml, got no native code")
    for variant in found:
        # Every function that got code looks it up at its first call, and finds it: but
        # generators and async functions, whose frames the interpreter resumes, only at loops,
        # and with the debugger, a function that has breakpoints whenever it is called.
        translated = dict(TRANSLATED.findall((out / f"gen-{variant}.c").read_text()))
        called = plain_functions(d for p, d in zip(progs, variants[variant][0])
                                 if not (args.debugger and p["breakpoints"]))
        for fp in sorted(set(translated) & called - attached.get(variant, set())):
            failures.append(f"[{variant}] {translated[fp]} (fingerprint {fp}) got native code but did not find it")
    (out / "report.json").write_text(json.dumps(report, indent=1) + "\n")
    print(f"{'variant':20} {'mode':11} {'same':>9} {'attached':>9} {'entered':>11} {'left':>9} {'dropped':>8} "
          f"{'handed over':>11} {'ran':>11}")
    for (variant, mode), t in totals.items():
        print(f"{variant:20} {mode:11} {t[0]:>4}/{len(progs):<4} {t[1]:>9} {t[2]:>11} {t[3]:>9} {t[4]:>8} {t[5]:>11} "
              f"{t[6]:>11}")
    for f in failures:
        print(f, file=sys.stderr)
    print(f"{len(progs)} programs, {len(variants)} profiles, {len(modes)} modes, {time.time() - started:.0f} s: "
          f"{'all the same as the interpreter' if not failures else f'{len(failures)} failures'}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
