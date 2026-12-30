# A Servo checkout with the `js-quickjs` feature, and the cargo target dirs of Servo and of this repo.
servo := absolute_path(env_var_or_default("SERVO_DIR", justfile_directory() + "/../servo"))
servo_target := absolute_path(env_var_or_default("SERVO_TARGET_DIR", servo + "/target"))
target := absolute_path(env_var_or_default("QJS_TARGET_DIR", justfile_directory() + "/target"))
libclang := env_var_or_default("LIBCLANG_PATH", "/usr/lib/llvm-18/lib")
patch := 'patch.crates-io.mozjs.path="' + justfile_directory() + '/mozjs"'

# Regenerate servo-quickjs bindings from the vendored QuickJS header.
gen-bindings:
    LIBCLANG_PATH={{libclang}} CARGO_TARGET_DIR={{target}} cargo run -p gen-bindings

# The mozjs tests that cannot pass on QuickJS: SpiderMonkey's stack positions, and root tracers (no-ops by design).
by_design := "--skip capture_stack --skip virtual_trace_called --skip custom_auto_rooter_macro"
clang := env_var_or_default("CLANG", "clang-20")
clangxx := replace(clang, "clang", "clang++")
# UBSan reports abort, so they fail a test or are kept as fuzzing crashes.
ubsan := "-fno-sanitize-recover=undefined"

test *args:
    CARGO_TARGET_DIR={{target}} cargo test -p mozjs {{args}} -- {{by_design}}

# Run the tests without the debugger (Servo's builds without devtools), in a separate target dir.
test-no-debugger *args:
    CARGO_TARGET_DIR={{target}}/no-debugger cargo test -p mozjs --no-default-features --features jit,libz-sys,intl {{args}} -- {{by_design}}

# Run the tests with the tracing verifier.
test-verify *args:
    QJS_VERIFY_TRACING=1 CARGO_TARGET_DIR={{target}} cargo test -p mozjs {{args}} -- {{by_design}}

# Run the tests with a rope for every string concatenation (`rope-stress`), in a separate target dir.
test-rope-stress *args:
    CARGO_TARGET_DIR={{target}}/rope-stress cargo test -p mozjs --features rope-stress {{args}} -- {{by_design}}

# Run the tests with QuickJS's 16-byte JSValue instead of the NaN-boxed one, in a separate target dir.
test-wide *args:
    CARGO_TARGET_DIR={{target}}/wide cargo test -p mozjs --features wide-jsvalue {{args}} -- {{by_design}}

# Run the tests of the QuickJS crate itself (`servo-quickjs/tests`), with the debugger and without it, then
# with a rope for every concatenation, with the 16-byte JSValue, and with `dump-leaks`, which fails when a
# runtime is freed with objects left, in separate target dirs.
test-quickjs *args:
    CARGO_TARGET_DIR={{target}} cargo test -p servo-quickjs --features debugger {{args}}
    CARGO_TARGET_DIR={{target}}/no-debugger cargo test -p servo-quickjs {{args}}
    CARGO_TARGET_DIR={{target}}/rope-stress cargo test -p servo-quickjs --features debugger,rope-stress {{args}}
    CARGO_TARGET_DIR={{target}}/wide cargo test -p servo-quickjs --features debugger,wide-jsvalue {{args}}
    CARGO_TARGET_DIR={{target}}/dump-leaks cargo test -p servo-quickjs --features debugger,dump-leaks {{args}}

# Run the tests with autorelease pool statistics (`engine/pool_stats.rs`), in a separate target dir.
test-pool-stats *args:
    QJS_POOL_STATS=1 CARGO_TARGET_DIR={{target}}/pool-stats cargo test -p mozjs {{args}} -- {{by_design}}

# Run the tests under ASan, LSan and UBSan, QuickJS's C code included; `tools/lsan.supp` lists the leaks that are by design.
test-asan *args:
    CC={{clang}} CFLAGS="-fsanitize=address,undefined {{ubsan}}" RUSTFLAGS="-Zsanitizer=address -C force-frame-pointers=yes" LSAN_OPTIONS=suppressions={{justfile_directory()}}/tools/lsan.supp CARGO_TARGET_DIR={{target}}/asan cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p mozjs {{args}} -- {{by_design}}

# Run the tests of the QuickJS crate itself under ASan, LSan and UBSan, with the debugger, then also with a
# rope for every concatenation, with the 16-byte JSValue and with `dump-leaks`.
test-quickjs-asan *args:
    CC={{clang}} CFLAGS="-fsanitize=address,undefined {{ubsan}}" RUSTFLAGS="-Zsanitizer=address -C force-frame-pointers=yes" LSAN_OPTIONS=suppressions={{justfile_directory()}}/tools/lsan.supp CARGO_TARGET_DIR={{target}}/asan cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p servo-quickjs --features debugger {{args}}
    CC={{clang}} CFLAGS="-fsanitize=address,undefined {{ubsan}}" RUSTFLAGS="-Zsanitizer=address -C force-frame-pointers=yes" LSAN_OPTIONS=suppressions={{justfile_directory()}}/tools/lsan.supp CARGO_TARGET_DIR={{target}}/asan cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p servo-quickjs --features debugger,rope-stress {{args}}
    CC={{clang}} CFLAGS="-fsanitize=address,undefined {{ubsan}}" RUSTFLAGS="-Zsanitizer=address -C force-frame-pointers=yes" LSAN_OPTIONS=suppressions={{justfile_directory()}}/tools/lsan.supp CARGO_TARGET_DIR={{target}}/asan cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p servo-quickjs --features debugger,wide-jsvalue {{args}}
    CC={{clang}} CFLAGS="-fsanitize=address,undefined {{ubsan}}" RUSTFLAGS="-Zsanitizer=address -C force-frame-pointers=yes" LSAN_OPTIONS=suppressions={{justfile_directory()}}/tools/lsan.supp CARGO_TARGET_DIR={{target}}/asan cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu -p servo-quickjs --features debugger,dump-leaks {{args}}

# The test262 commit that bellard's Makefile pins (TEST262_COMMIT), which tests/test262.patch applies to.
test262_commit := "7ab7fafa0003f73fc85c1b95d88094d33f7eb8bd"
# Out of servo-quickjs/quickjs, which build.rs watches: test262, the config and known errors (linked), the report.
test262_dir := target + "/test262"
# More C flags for test262, e.g. `-DCONFIG_CALL_INLINING_BY_DEFAULT -DCONFIG_NATIVE_KERNELS_BY_DEFAULT` to run
# it with call inlining (Q85) and native kernels (Q86) on.
test262_cflags := env_var_or_default("TEST262_CFLAGS", "")

# Fetch test262 at `test262_commit`, patched, into `test262_dir`, next to links to test262.conf and test262_errors.txt.
test262-fetch:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p {{test262_dir}}
    cd {{test262_dir}}
    ln -sf {{justfile_directory()}}/servo-quickjs/quickjs/test262.conf {{justfile_directory()}}/servo-quickjs/quickjs/test262_errors.txt .
    if [ "$(git -C test262 rev-parse HEAD 2>/dev/null)" != {{test262_commit}} ]; then
        rm -rf test262
        git init -q test262
        git -C test262 fetch -q --depth 1 https://github.com/tc39/test262.git {{test262_commit}}
        git -C test262 checkout -q FETCH_HEAD
        patch -d test262 -p1 -s < {{justfile_directory()}}/servo-quickjs/quickjs/tests/test262.patch
    fi

# Run test262 under ASan, LSan and UBSan, with build.rs's -fwrapv; fails on results other than test262_errors.txt (`-u` updates it).
test262 *args: test262-fetch
    #!/usr/bin/env bash
    set -euo pipefail
    cd servo-quickjs/quickjs
    flags=(-O2 -g -fwrapv -fsanitize=address,undefined {{ubsan}} -fno-omit-frame-pointer -D_GNU_SOURCE
           -DCONFIG_VERSION="\"$(cat VERSION)\"" -DCONFIG_DEBUGGER -DJS_NAN_BOX_CHECK_POINTERS {{test262_cflags}})
    objs=()
    for f in quickjs dtoa libregexp libunicode cutils quickjs-libc run-test262; do
        {{clang}} "${flags[@]}" -c $f.c -o {{test262_dir}}/$f.o
        objs+=({{test262_dir}}/$f.o)
    done
    {{clang}} "${flags[@]}" -o {{test262_dir}}/run-test262 "${objs[@]}" -lm -lpthread -ldl
    cd {{test262_dir}}
    ./run-test262 -m -c test262.conf -a -T "$(nproc)" {{args}}

# The native tier's pipeline (Q96) on bench/kernels and servo-quickjs/tests/native: profile, translate (also
# scrambled), build with the checks, compare with the interpreter (e.g. `--sanitize`, `--call-inlining on`).
[positional-arguments]
test-native *args:
    CARGO_TARGET_DIR={{target}} cargo test --release -p qjs-native
    CARGO_TARGET_DIR={{target}} cargo build --release -p qjs-native
    python3 tools/qjs-native/check.py --translator {{target}}/release/qjs-native --out {{target}}/native --cc {{clang}} "$@"

# Fuzz the native tier (Q96) with random programs against the interpreter, for `seconds` (0: until `--seeds FROM-TO`
# run out), e.g. `--sanitize --debugger`, `--call-inlining mixed`, `--seeds 1000-`, `--jobs 6` (tools/qjs-native/fuzz.py).
[positional-arguments]
fuzz-native seconds *args:
    CARGO_TARGET_DIR={{target}} cargo build --release -p qjs-native
    python3 tools/qjs-native/fuzz.py --translator {{target}}/release/qjs-native --out {{target}}/native-fuzz --cc {{clang}} --seconds "$@"

# Fail if the QuickJS bindings are out of date.
check-bindings: gen-bindings
    git diff --exit-code servo-quickjs/src/bindings.rs

# Check the commits on top of origin/main against HACKING.md's "Commits" (e.g. `--check-build`, `--verbose`).
[positional-arguments]
check-commits *args:
    python3 tools/analyze_commits.py "$@"

# Run the clippy lints the source denies, e.g. `mut_from_ref` in `src/engine` (HACKING.md, "Re-entrancy").
lint:
    CARGO_TARGET_DIR={{target}} cargo clippy -p mozjs -- -A clippy::all

# Build Servo's servoshell (in `SERVO_DIR`) against the shim.
servo cmd="build":
    cd {{servo}} && SERVO_QUICKJS_DEBUGGER=1 LIBCLANG_PATH={{libclang}} CARGO_TARGET_DIR={{servo_target}} cargo {{cmd}} -p servoshell --config '{{patch}}'

# Run the shim-backed servoshell headless on a page (`just servo "build --features js-quickjs"` first).
run page *args:
    {{servo_target}}/debug/servoshell --headless --exit {{args}} {{page}}

# Run WPT tests (e.g. `dom/nodes`) with the shim-backed servoshell and the tracing verifier.
wpt log *tests:
    cd {{servo}} && QJS_VERIFY_TRACING=1 ./mach test-wpt --bin {{servo_target}}/debug/servoshell --log-raw {{log}} {{tests}}

# Coverage of the shim, and of SpiderMonkey, by the tests and by WPT (docs/coverage.md).
coverage_dir := target + "/coverage"
coverage_servo_target := absolute_path(env_var_or_default("SERVO_COVERAGE_TARGET_DIR", servo_target + "-coverage"))
coverage_servo_sm_target := absolute_path(env_var_or_default("SERVO_COVERAGE_SM_TARGET_DIR", servo_target + "-coverage-sm"))
coverage_servo_profile := env_var_or_default("SERVO_COVERAGE_PROFILE", "medium")
coverage_servo_profile_dir := if coverage_servo_profile == "dev" { "debug" } else { coverage_servo_profile }

# The unit-side report: instrumented tests on QuickJS, the same tests on SpiderMonkey, and the report.
coverage: coverage-units coverage-sm coverage-report

# Run each mozjs test alone in an instrumented build, with its own profile.
coverage-units:
    LIBCLANG_PATH={{libclang}} python3 tools/coverage.py units {{coverage_dir}}/units --target {{target}}/coverage-units --servo-dir {{servo}} {{by_design}}

# Build `mozjs/tests` against the crates.io mozjs of the same version (SpiderMonkey) and run each test alone.
coverage-sm:
    python3 tools/coverage.py sm {{coverage_dir}}/sm --target {{target}}/coverage-sm --servo-dir {{servo}}

# The same, with SpiderMonkey built from source and instrumented by the clang of rustc's LLVM version.
coverage-spidermonkey:
    python3 tools/coverage.py sm {{coverage_dir}}/spidermonkey --instrument --target {{target}}/coverage-spidermonkey --servo-dir {{servo}}

# Build Servo's servoshell (in `SERVO_DIR`) against the shim, with the shim's code instrumented wherever it is compiled.
coverage-servo:
    LIBCLANG_PATH={{libclang}} python3 tools/coverage.py servo quickjs --target {{coverage_servo_target}} --servo-dir {{servo}} --profile {{coverage_servo_profile}}

# Build servoshell on SpiderMonkey, built from source, with SpiderMonkey and the crates that link it instrumented.
coverage-servo-sm:
    python3 tools/coverage.py servo spidermonkey --target {{coverage_servo_sm_target}} --servo-dir {{servo}} --profile {{coverage_servo_profile}}

# Run WPT tests (all without arguments) with the `coverage-servo` build and export what they reach.
[positional-arguments]
coverage-wpt *args:
    python3 tools/coverage.py wpt quickjs {{coverage_dir}}/wpt --binary {{coverage_servo_target}}/{{coverage_servo_profile_dir}}/servoshell --servo-dir {{servo}} -- "$@"

# The same with the `coverage-servo-sm` build.
[positional-arguments]
coverage-wpt-sm *args:
    python3 tools/coverage.py wpt spidermonkey {{coverage_dir}}/wpt-spidermonkey --binary {{coverage_servo_sm_target}}/{{coverage_servo_profile_dir}}/servoshell --servo-dir {{servo}} -- "$@"

# Report coverage per group, against the WPT reach set if there is one (`--engine`, `--match`, `--gaps`, `--lcov`: docs/coverage.md).
[positional-arguments]
coverage-report *args:
    python3 tools/coverage.py report {{coverage_dir}} "$@"

fuzz_target := absolute_path(env_var_or_default("FUZZ_TARGET_DIR", target + "/fuzz"))

# Fuzz a target (clone_read, eval, strings) under ASan and UBSan, QuickJS's C code included; extra args go to libFuzzer.
# The host target is passed explicitly: a prebuilt cargo-fuzz (a musl binary) defaults to its own target.
fuzz target *args:
    CC={{clang}} CXX={{clangxx}} CFLAGS="-fsanitize=address,undefined,fuzzer-no-link {{ubsan}}" LIBCLANG_PATH={{libclang}} CARGO_TARGET_DIR={{fuzz_target}} cargo +nightly fuzz run --target "$(rustc +nightly -vV | sed -n 's/^host: //p')" {{target}} fuzz/corpus/{{target}} -- {{args}}

# Run each fuzz target for `seconds` from its corpus, then `eval` again with call inlining (Q85) and the
# native kernels (Q86) on.
fuzz-smoke seconds="60":
    for t in clone_read eval strings; do just fuzz $t -max_total_time={{seconds}} -timeout=10 -rss_limit_mb=4096 || exit 1; done
    QJS_CALL_INLINING=1 QJS_NATIVE_KERNELS=1 just fuzz eval -max_total_time={{seconds}} -timeout=10 -rss_limit_mb=4096

bench_dir := target + "/bench"
# "ohos" builds the runner as a static aarch64 binary with the OpenHarmony SDK's compiler (the default
# when OHOS_SDK_NATIVE is set, and what CI measures), "host" for this machine.
bench_target := env_var_or_default("BENCH_TARGET", "")

# Fill the benchmark corpus: the kernels, Octane at the commit of bench/corpus.lock, and the applications built from their lock file.
bench-fetch:
    python3 tools/bench/fetch.py --out {{bench_dir}}/corpus

# Run the benchmark suite (bench/suite.toml) on the working tree and print the table; `filter` selects workloads by name.
bench filter="": bench-fetch
    sh bench/build.sh servo-quickjs/quickjs {{bench_dir}}/local/runner {{bench_target}}
    python3 tools/bench/run.py --runner {{bench_dir}}/local/runner --corpus {{bench_dir}}/corpus --suite bench/suite.toml --out {{bench_dir}}/local/results.json --filter "{{filter}}" --table

# Build the runner against the working tree's engine and against the engine at `base`, next to the corpus, into the input directory.
bench-build base: bench-fetch
    #!/usr/bin/env bash
    set -euo pipefail
    commit=$(git rev-parse --verify "{{base}}^{commit}")
    mkdir -p {{bench_dir}}/base-src/$commit {{bench_dir}}/input
    git archive $commit servo-quickjs/quickjs | tar -x -C {{bench_dir}}/base-src/$commit
    sh bench/build.sh {{bench_dir}}/base-src/$commit/servo-quickjs/quickjs {{bench_dir}}/input/base/runner {{bench_target}}
    sh bench/build.sh servo-quickjs/quickjs {{bench_dir}}/input/head/runner {{bench_target}}
    mkdir -p {{bench_dir}}/input/corpus
    cp -r {{bench_dir}}/corpus/kernels {{bench_dir}}/corpus/octane {{bench_dir}}/corpus/apps {{bench_dir}}/input/corpus/
    echo $commit > {{bench_dir}}/input/base/commit

# Run the suite with both runners of the input directory, head twice, and compare against bench/limits.toml.
# Exit status 1: over a limit; 2: the comparison is not valid.
bench-compare filter="":
    #!/usr/bin/env bash
    set -uo pipefail
    in={{bench_dir}}/input out={{bench_dir}}/out
    chmod +x $in/base/runner $in/head/runner
    status=0
    for run in base head head-repeat; do
        python3 tools/bench/run.py --runner $in/${run%-repeat}/runner --corpus $in/corpus --suite bench/suite.toml --out $out/$run.json --filter "{{filter}}" || status=2
    done
    python3 tools/bench/compare.py $out/base.json $out/head.json --repeat $out/head-repeat.json --limits bench/limits.toml --out $out/report.md --summary $out/summary.md || status=$(( status > $? ? status : $? ))
    exit $status

# Compare the working tree with `base` (a commit): `bench-build`, then `bench-compare`.
bench-ab base filter="": (bench-build base) (bench-compare filter)

# Run a suite of your own, `dir`/suite.toml with paths relative to `dir`, with the working tree's runner. Nothing leaves the machine.
bench-private dir:
    sh bench/build.sh servo-quickjs/quickjs {{bench_dir}}/local/runner {{bench_target}}
    python3 tools/bench/run.py --runner {{bench_dir}}/local/runner --corpus "{{dir}}" --suite "{{dir}}/suite.toml" --out {{bench_dir}}/local/private.json --table
