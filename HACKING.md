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
