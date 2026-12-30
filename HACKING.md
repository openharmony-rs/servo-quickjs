# Implementing SpiderMonkey API functions on QuickJS

Design: `docs/design.md`. Read it first.

## How a function gets implemented

- `mozjs/upstream-bindgen/*.rs` is SpiderMonkey's bindgen output for mozjs_sys 153.6.0-2 with the patches of servo-ohos's `ohos-main` (`third_party/patches/mozjs`; x86_64 Linux, from a Servo debug build's `mozjs_sys` `OUT_DIR`). Don't edit it.
- `mozjs/build.rs` runs `mozjs/stub_bindings.py`. It turns every SpiderMonkey function into a Rust function:
  - If `mozjs/src/engine/**/*.rs` contains `pub(crate) unsafe fn NAME(`, the function forwards to it.
  - Otherwise its body panics with "`NAME` is not implemented".
- To implement `NAME`:
  1. Run `python3 tools/sig.py NAME`. It prints the exact signature.
  2. Paste it into the engine module for its area. Engine modules alias the jsapi module as `root`; types that exist only in the glue bindings (e.g. `GetSize`, `ProxyTraps`) are in `crate::sys::glue`.
  3. Write the body. Rebuilding picks it up.
- Helpers that are not SpiderMonkey functions should be `pub(crate) fn` or `pub(crate) unsafe fn` with a name that is not a SpiderMonkey function name.
- The Rust layers copied from mozjs (`mozjs/src/*.rs`, `mozjs/src/sys/*.rs`) may be changed where they depend on SpiderMonkey internals. Mark each such change with a `QuickJS:` comment.

## Rules

- **Context and realm.** `Cx::from_raw(cx)` gives the runtime state; `cx.qctx()` is the QuickJS context of the current realm. Functions without a `cx` parameter use `super::current()`.
- **Re-entrancy.** Any call into QuickJS or the embedder can run natives, hooks and finalizers that reach the same runtime state (`current()`) and object data (`JS_GetOpaque`) again. Allocating a QuickJS object counts too: it can start a GC, whose `gc_mark` hooks read object data. If that code touches data behind a `&mut` that is used after the call, or that is an argument of the function making it, the behaviour is undefined, and the compiler optimizes on it.
  - `Cx` is only borrowed shared (`&Cx`), and only pointed to by `*const Cx`. State that changes goes in a cell: a `Cell`, or a `Stack`/`Queue` from `engine/reentrant.rs`, which hand out copies only. Never add a method that returns a reference into one.
  - For object data, copy out what you need and end the `&mut` borrow before the call. Free replaced values after the borrow ends, not while it is live. New accessors return `&T`, with cells for the fields that change. Such a reference is only valid while the object is alive, so keep the object retained (rooted, pooled or counted) while you use it. A `RefCell` in object data is only borrowed around Rust code that calls nothing in QuickJS: `gc_mark` hooks borrow it during any GC, and a conflicting borrow aborts.
  - What is checked:
    - `src/engine` denies clippy's `mut_from_ref` (`just lint`, in CI). It rejects a `&mut` returned from a shared reference, such as a `&mut` into a cell or an accessor taking `cx: &Cx`.
    - `tests/qjs_aliasing_rules.rs` rejects `&mut Cx` in a type, a `&mut self` method of `Cx`, and a `*mut Cx` or `NonNull<Cx>` outside `JS_DestroyContext`.
    - The same test lists the functions that hand out a `&mut` from a raw pointer with a lifetime no argument bounds. Only structured clone's writer, reader and data buffer are left: they pass the caller's own data through the embedder's callbacks, and each borrow ends before the caller's is used again.
    - None of these sees whether a `&mut` stays in use across a call into QuickJS. Neither the compiler nor Miri (which can't run the C code) checks that; review does.
- **Values** (`JSVal`) are QuickJS `JSValue`s (`.to_qjs()`, `JSVal::from_qjs()`). `*mut JSObject`, `*mut JSString` and `*mut JS::Symbol` are the QuickJS pointers. Use `obj_val(obj)` / `val_obj(v)`.
- **Ownership.**
  - Anything returned to Rust or written to an out-parameter must stay alive for the rest of the task:
    - `cx.adopt(v)` takes over a reference you own (e.g. a QuickJS API result);
    - `cx.retain(v)` adds one.
  - Never return a borrowed QuickJS value to Rust without one of these.
  - Values passed *into* QuickJS functions that consume a reference (`JS_SetProperty`, `JS_DefinePropertyValue`, `JS_Throw`, …) need a `JS_DupValueRT` first.
  - Free every temporary you own.
  - Atoms work the same way: `cx.adopt_atom`, `JS_FreeAtomRT`.
- **Counted storage** (`Heap<T>`, reserved slots, anything kept beyond the task) holds exactly one reference. Only such storage may be marked during `gc_mark`; marking anything else causes use-after-free.
- **Strings.**
  - Rust never sees a rope: `cx.adopt`/`cx.retain` flatten them, and so does `cx.flatten`, for values QuickJS lends to Rust (a native's `this` and arguments, a trap's value or receiver, a hook's arguments). `JSVal::from_qjs` asserts it in debug builds.
  - Create strings with `JS_NewStringLatin1` / `JS_NewStringUTF16` (patch Q3) or `JS_NewStringLen` (UTF-8).
  - Read them with `JS_GetStringData`.
- **Exceptions.** On failure, return `false` / null with a QuickJS exception pending (`JS_Throw*`). A `false` without an exception means uncatchable termination.
- **Property keys** (`jsid`) map to QuickJS atoms: `id.to_atom()` (borrowed), `crate::sys::jsid::from_atom`.
- **QuickJS patches** go in `servo-quickjs/quickjs`:
  - Mark them with a `/* Servo: ... */` comment.
  - Add the declaration to `quickjs.h` and run `just gen-bindings`.
  - Commit them separately with a `quickjs:` prefix.
  - List them in the design doc's patch table.

## Lazy DOM bindings

The `mozjs/lazy-binding` feature enables `qjs_lazy_binding` in the Rust
shim and forwards to `servo-quickjs/lazy-binding`, which defines
`CONFIG_LAZY_BINDING` in the C build. For ServoShell, select the shim
feature with `--features js/lazy-binding` on a QuickJS build command.

The C APIs `JS_NewDomStub` and `JS_TransferDomStubData` are declared
in `quickjs.h` in both modes. Without `CONFIG_LAZY_BINDING`, allocation
returns `JS_NULL` and the transfer has no effect.

With `qjs_lazy_binding`, the Rust shim checks stub identity from the
allocation header. Materialization creates a real object with an empty
opaque slot via `new_dom_object_for_stub`. After initializing the object's
properties, Servo calls `transfer_dom_stub_data` to move the shared
`ObjectData` and the reflector's counted references to the real object.
The transfer clears the stub's opaque slot. Temporary autorelease pool
entries keep referring to the stub until the pool drains.

Regenerate the checked-in `bindings.rs` with `cargo run -p gen-bindings`
from the shim workspace when a C API signature changes. Set
`LIBCLANG_PATH` if libclang is outside the loader's search path.

## Testing

- `just test` (`QJS_TARGET_DIR` sets the target dir), `just test-verify` with the tracing verifier, and `just test-rope-stress` with a rope for every string concatenation.
- `just test-quickjs` runs the tests of the QuickJS crate (`servo-quickjs/tests`), with and without the debugger, with ropes, with the 16-byte `JSValue` and with `dump-leaks`. `just test-asan` and `just test-quickjs-asan` run the two suites under ASan, LSan and UBSan.
- `just test-native` runs the native tier's pipeline (Q96, "Native code" below).
- The mozjs 0.26.14 tests are in `mozjs/tests/` (see `mozjs/upstream-tests/README.md` for the local changes).
- Add focused tests for your area as `mozjs/tests/qjs_<area>.rs`, and for a QuickJS patch as `servo-quickjs/tests/<area>.rs`.
- `qjs_intl` expects ICU 74's data, on Linux the system ICU's (Ubuntu 24.04's).

## Benchmarks

The suite in `bench/suite.toml` counts the instructions QuickJS executes for a fixed amount of work, so a change can be compared with its base exactly. It measures the engine alone (the five C files, built as `build.rs` builds them for production), not the shim.

- Groups: `apps` (React, Vue, Babel, Ant Design and Element Plus pages on a DOM stub, built by `bench/apps/build.sh`) and `kernels` (`bench/kernels`: decode and build loops) model generated-UI pages and decide. `octane` (a subset at fixed iteration counts) is a tripwire for the interpreter loop, the collector and the regexp engine.
- `just bench [filter]` runs it on the working tree and prints the table: instructions per phase (compile, run, read of written bytecode) and the peak heap. `just bench-ab <commit> [filter]` compares the working tree with a commit and applies `bench/limits.toml`. The first run fetches Octane and installs the applications' libraries with npm, into `QJS_TARGET_DIR`.
- Counts come from the hardware counter (`perf_event_open`), which needs `kernel.perf_event_paranoid` at 2 or lower. Without one, the table shows CPU time and `bench-ab` refuses to judge.
- Counts depend on the instruction set and on the compiler. CI (`bench.yml`) builds the runner as a static aarch64 binary with the OpenHarmony SDK's compiler and counts on an arm64 runner with address randomisation off, where two runs agree within about a hundred instructions; `BENCH_TARGET=ohos` with `OHOS_SDK_NATIVE` set builds the same binary. On x86-64 the same change can show a difference of the opposite sign, and with address randomisation on counts vary by up to 0.2%: take a local result as a hint and CI's as the measurement.
- When the job reports a workload over its limit, look at the phase: a change in `compile` or `read` points at the parser or the bytecode reader, one in `run` at the interpreter or the runtime. An instruction count can raise a flag but not clear a change alone: if the trade is intended, say so in the pull request with what it buys. The job warns and does not fail while the limits are calibrated.
- A workload runs once in a fresh process and must be deterministic: no clock, no unseeded randomness (the runner gives `performance.now`, `Date.now` and `Math.random` fixed sequences), a result that `__check()` returns and `expect` pins. Aim for 0.3 to 3 G instructions. A new kernel goes into `bench/kernels`, a new application into `bench/apps`; third-party code is fetched at a commit of `bench/corpus.lock` or installed from the lock file, never committed.
- `just bench-private <dir>` runs a suite of your own from a directory outside the repository.
- With the repository secret `BENCHER_API_KEY`, the `track` job sends each run to the Bencher project `servo-quickjs` (or the one the repository variable `BENCHER_PROJECT` names): a push to `main` as history (a manual run goes to a branch named after the one it ran on), and the base and head of a pull request as a pair of branches. Its thresholds there are generated from `bench/limits.toml` (per-workload instructions by group, peak heap, engine text), so the boundaries in its plots are the ones of the comparison; the group means exist only in the comparison. A pull request from a branch of the repository also gets one comment with the summary (group means, largest changes, peak heap, engine text), replaced by each run; the job summary has the table of all workloads.

## Native code

Patch Q96 gives hot bytecode functions native code, made ahead of time from a profile by `tools/qjs-native` and compiled into the engine. It is compiled out by default; `docs/design.md` (Q96) has how it works and what an embedder keeps in step.

- `servo-quickjs/build.rs` compiles it in with `SERVO_QUICKJS_NATIVE=1` (no native code), `SERVO_QUICKJS_NATIVE_PROFILE=1` (with the profiler), `SERVO_QUICKJS_NATIVE_INCLUDE=<absolute path>` (with the generated C); the last two imply the first. `SERVO_QUICKJS_NATIVE_VERIFY=1` adds the checks for tests to any of them. The generated C rounds every double operation as the interpreter does: it turns the contraction of a multiply and an add off for its own code (GCC fuses them by default where the target has FMA), and it does not compile with `-ffast-math` or where doubles are evaluated with more precision (`FLT_EVAL_METHOD` other than 0, as on i386 with x87 arithmetic). It calls the `Math` functions whose results IEEE 754 leaves to the library (`sin`, `pow` …) through pointers the compiler cannot know (`nat_opaque_*` in `quickjs-native-rt.h`), so that a compiler does not compute a call with constant arguments itself and round it otherwise than the library that the interpreter calls. Clang's `-ffp-contract=fast` overrides what the file says, and it cannot tell: do not build the engine with it.
- A runtime runs native code when `mozjs::quickjs::set_native_code` turns it on before its scripts run, or with `QJS_NATIVE=1`, which the shim reads once per process. `native_code_stats` counts what happened. Native code does not run the interrupt callbacks (`JS_AddInterruptCallback`) itself: where they are due in its loops, it hands the frame to the interpreter, which runs them and gives the loop back, so they may run script. Native code is not entered while a debugger is active; a debugger that becomes active while native code runs a frame (at a breakpoint in a function it calls) can neither read nor write that frame's arguments and local variables (they show as optimized out), only its closure variables, `this` and position; a breakpoint or a step that starts then takes effect in that frame where one of its loops next polls for interrupts, and code without a loop runs natively until the frame returns; until then, a native-call hook installed meanwhile is not called for the builtins that native code computes in place (the `Math` functions it knows, `charCodeAt`).
- The engine's own variables exist only in the profiling and the checking builds, or with `SERVO_QUICKJS_NATIVE_ENV=1`; a build for use reads none. `QJS_NATIVE=1` turns native code on in every runtime (for C programs such as `bench/runner.c`), `QJS_NATIVE_STATS=1` prints the counts when a runtime is freed (and how often native code returned to the interpreter where it was made to, and how often it ran: the entries that it did not refuse), `QJS_NATIVE_TRACE=1` each function that finds native code, first runs it or returns to the interpreter (`=attached`: only the first two, with their fingerprint), `QJS_NATIVE_MAX_LEFTS` and, with the checks, `QJS_NATIVE_LOOP_ALWAYS` and `QJS_NATIVE_LOOP_ONLY` change when native code is dropped and entered (the modes of `just test-native` below), and `QJS_NATIVE_PROFILE_DIR` collects profiles.
- To make native code for a workload:
  1. Build with `SERVO_QUICKJS_NATIVE_PROFILE=1` and run the workload with `QJS_NATIVE_PROFILE_DIR=<dir>`: each runtime writes its profile there when it is freed, to a JSON file of its own (`p<process id>-<number>.json`), which each write replaces whole. One that is not freed writes it when the process exits if the exiting thread made it; the runtimes of other threads, which may still run scripts, are not written then, so free them before the process exits. `SIGUSR2` makes every runtime write its profile without ending it, on its own thread when it next enters a function, once for the signals that came meanwhile: a runtime whose scripts are idle writes when it next runs script. The runtime's next write replaces it, so the directory holds each runtime's counts once. A function that has breakpoints when its profile is written is left out.
  2. `cargo run --release -p qjs-native -- <dir> -o native.c --report`, with `--budget-kb N` to stay under an estimated size (the options are listed in `tools/qjs-native/src/main.rs`).
  3. Build with `SERVO_QUICKJS_NATIVE_INCLUDE=<absolute path of native.c>` and run with native code on.
  The profile, the generated C and the build belong together: the same engine sources and build options, NaN-boxed values, and the same settings of call inlining (Q85) and of the native kernels (Q86) in the profiled runs and the runs that use the code. A function that a native kernel takes starts with the kernel's instruction when it is compiled with the kernels and call inlining on, and then gets no native code (`qjs-native` refuses it): the kernel runs it, which takes about a quarter of the instructions of its native code, and the interpreter while the kernels are off; compiled otherwise, it has the bytecode it has without the kernels and runs its native code (`kernel` in `programs.toml` tests both). What is checked:
  - `qjs-native` computes the fingerprint and the SHA-256 of each function from what the profile says of it, as the engine computes them from the bytecode (`tools/qjs-native/src/hash.rs`, `js_native_hash_function()` in `quickjs-native.h`: keep them the same), and makes code only for the functions whose values are the profile's. Everything the code is made from is then what the engine matches it by: the instructions and the names and constants they use, the arguments, variables and closure variables, the frame sizes, the kind, mode and flags of the function. It refuses profiles whose fields are out of their range, profiles of a build without NaN boxing, profiles of a big-endian build (the operands of the bytecode are in the engine's byte order, and it reads them as little-endian), and profiles together whose engines' opcodes differ but for the debugger's `breakpoint` (builds with and without the debugger can share profiles and code).
  - The generated file names the engine's classes, kinds of values, tags and atoms, and checks at compile time (`_Static_assert`) the value, size, stack effect and format of every opcode of the bytecode it was made from, and the tags and atom type it hashed: it does not compile with an engine whose opcodes differ, and still works with one that numbers classes otherwise. A change of what an instruction does is caught by the engine identity below. Nor does it compile into a build without NaN boxing (`JS_NO_NAN_BOXING`), whose values it would treat otherwise than the interpreter (the payloads of NaNs).
  - At run time a function gets code only if its bytecode length, fingerprint and the first 16 bytes of its SHA-256 are those of an entry. Code profiled with other JavaScript sources or another setting of call inlining is not found, and the function runs in the interpreter: such a mismatch costs speed, not results; `native_code_stats` shows it.
  - The hashes cover the bytecode, not the engine: the code also relies on what the engine does with that bytecode (the magic numbers of builtins, the layout of its structures, what an instruction does), and with another engine it can attach and compute something else. So profiles carry the identity of the engine sources the code relies on (`CONFIG_NATIVE_ENGINE_ID`, a hash of `quickjs.c`, `quickjs.h`, `quickjs-atom.h`, `quickjs-opcode.h`, the `quickjs-native*.h` headers, `cutils.h`, `list.h` and `dtoa.h`, which `build.rs` and `check.py` compute and the profile records), `qjs-native` refuses profiles without one, profiles of different identities together and, with `--engine ID`, profiles of another identity, and the generated file does not compile (`#error`) into an engine of another identity: after a change to any of these files, profile and translate again. A change to the other sources (`libregexp.c`, `libunicode.c`, `dtoa.c`, `cutils.c`) or to the build's options is not seen; of the options the code depends on, NaN boxing, the opcodes, `FLT_EVAL_METHOD` and `-ffast-math` are checked otherwise (above), clang's `-ffp-contract=fast` is not.
- `just test-native` runs the whole pipeline on the kernels of `bench/kernels` (the `kernels/` workloads of `bench/suite.toml`) and the programs of `servo-quickjs/tests/native/programs.toml`, with `bench/runner.c`: a profiling build runs every program, `qjs-native` translates the profiles as recorded and scrambled twice (`--perturb`), and a build of each with the checks runs every program in four entry modes (as built; never dropped, `QJS_NATIVE_MAX_LEFTS=255`; every loop offered at once, `QJS_NATIVE_LOOP_ALWAYS=1`; entered at loops only, `QJS_NATIVE_LOOP_ONLY=1`). Each run has to print what a build without the tier prints. Native code has to run, where the profiling and the other builds agree on call inlining: every program enters it in every mode; with the profiles as recorded, the native code of one of the program's own functions (not of the runner's script or of a file that every other program of the suite or of `programs.toml` runs too) runs, rather than refuses the frame, in every mode, and it returns to the interpreter at most `max_left` times per entry (`programs.toml`), and every function that got code finds it (`QJS_NATIVE_TRACE=attached`), but generators and async functions, which look for it only at loops; the same holds for the code of profiles of a build with the other setting of the debugger (`--cross debugger`, below), in its one mode; the functions that `programs.toml` names `hot` for a program get code from every profile but the scrambled ones; and the translator computes every fingerprint and SHA-256 as the profile has it. `--sanitize` builds with ASan and UBSan, `--no-verify` without the checks, as for use (and so without the two loop modes), `--call-inlining on` (or `profile`, `run`: in the profiling build only, in the others only) starts the runtimes with call inlining on, `--debugger` builds with the debugger, as the shim's default build has it, so that programs set breakpoints that read the variables of every frame and write some, also of frames that native code runs, where reads and writes of arguments and locals fail (`__breakpoint` of `bench/runner.c`), `--cross debugger,call-inlining` adds profiles of a build that differs in that setting (and, for the debugger, the code of both kinds of profiles of different programs together), whose code runs every program once with the same output (the code of the other setting of call inlining is not found where calls were inlined, so its runs only compare output), `--cc` and `--cflag` choose the compiler and add flags, `--filter` selects programs; see `tools/qjs-native/check.py --help`. CI runs it under ASan and UBSan with the debugger, again without it and with call inlining on, and with `--no-verify` built by GCC with FMA (`-mfma`), each with the other setting of what it varies (`--cross`), and with `--no-verify --debugger`, as the shim's default build is.
- A new program for the tier goes into `servo-quickjs/tests/native` with an entry in `programs.toml`: deterministic, printing its results with `__out`, and short (about a second). One that is to be profiled with tame values and run with others reads `__mode` (`profile` and `run` in its entry). One that is made to return to the interpreter often sets `max_left`, below 1: an entry returns to the interpreter at most once, so 1 could not fail. `hot` names the functions it is about, which have to get code.
- Output comparisons miss what does not change a result. The verifier catches a wrong stack height or cache, ASan and UBSan the memory errors; review the generated C of a new specialisation (`check.py` keeps it in its output directory) for references held across calls that can run code and for cached values read after an allocation.

## Commits

- Sign off every commit as its author (`git commit -s`, [Developer Certificate of Origin](https://developercertificate.org/)). A co-author (`Co-authored-by:`) signs off too; an AI agent is no co-author.
- Short subject and a short body. The prefix names the part:
  - `quickjs: … (Qn)` for one QuickJS patch: the C change, `quickjs.h`, the bindings and its row in the patch table. A later fix to the patch names the same `Qn` and updates the row if needed. A change to several patches is one commit per patch, so the patches can be replayed onto a newer QuickJS;
  - `quickjs: update to Bellard QuickJS <commit>` for an update, and `quickjs: … from Bellard QuickJS <commit>` for more of its files;
  - `mozjs: …` for the shim;
  - `quickjs, mozjs: … (Qn)` for a small patch together with its use in the shim, and always when a patch changes a QuickJS API the shim already uses, so neither builds without the other.
- Every commit that changes `servo-quickjs/quickjs` is a `quickjs` commit of one of these forms.
- Every commit builds (`cargo check -p mozjs --tests`) and is formatted.
- Commits written with an AI agent carry one `AI-assisted:` trailer before the sign-off, e.g. `AI-assisted: Yes (agent session; written and tested by the agent)`.
- `just check-commits` checks the sign-offs, trailers, prefixes and patch IDs of the commits on top of `origin/main`; `--check-build` also builds and checks the formatting of each commit. CI checks pull requests and manual runs. It can't tell whether an agent wrote a commit, or whether code is really from upstream.

## Branches and versions

- `main` is linear. A topic branch is rebased onto `main` and lands by fast-forward once CI passed on it (a pull request, or a manual run of the workflow).
- `main` follows the `mozjs` version of servo-ohos's `ohos-main`. A version update is one `mozjs: port to mozjs <version>` commit, after the QuickJS patches it needs. Before it lands, tag the last commit for the old version `mozjs-<old version>`.
- Fixes for an older version go on a branch `mozjs-<version>` made from its tag, only when someone needs them.
