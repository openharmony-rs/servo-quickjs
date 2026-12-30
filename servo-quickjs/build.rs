use std::path::Path;

fn main() {
    let dir = Path::new("quickjs");
    let version = std::fs::read_to_string(dir.join("VERSION")).unwrap();
    let mut build = cc::Build::new();
    build
        .include(dir)
        .define("_GNU_SOURCE", None)
        .define("CONFIG_VERSION", format!("\"{}\"", version.trim()).as_str())
        .flag_if_supported("-fwrapv")
        .flag_if_supported("-Wno-array-bounds")
        .flag_if_supported("-Wno-format-truncation")
        .flag_if_supported("-Wno-infinite-recursion")
        .warnings(false);
    // Optimized in debug builds too, like SpiderMonkey: at -O0 a promise job takes twice the
    // instructions. Profiles that optimize for size (opt-level "s" or "z") still get -O2 for the
    // interpreter's speed, unless `SERVO_QUICKJS_OPT_FOR_SIZE=1`. `CFLAGS` (e.g. `-O0`, for
    // debugging QuickJS itself) still applies after this.
    println!("cargo:rerun-if-env-changed=SERVO_QUICKJS_OPT_FOR_SIZE");
    let for_size = std::env::var("SERVO_QUICKJS_OPT_FOR_SIZE").as_deref() == Ok("1");
    let opt_level = std::env::var("OPT_LEVEL").unwrap_or_default();
    if opt_level == "0" || (matches!(opt_level.as_str(), "s" | "z") && !for_size) {
        build.opt_level(2);
    }
    if std::env::var_os("CARGO_FEATURE_DUMP_LEAKS").is_some() {
        build.define("DUMP_LEAKS", "1");
    }
    // Servo can't name the feature, which SpiderMonkey's mozjs doesn't have, so its mach sets the
    // variable for builds with devtools.
    println!("cargo:rerun-if-env-changed=SERVO_QUICKJS_DEBUGGER");
    if std::env::var_os("CARGO_FEATURE_DEBUGGER").is_some()
        || std::env::var("SERVO_QUICKJS_DEBUGGER").as_deref() == Ok("1")
    {
        build.define("CONFIG_DEBUGGER", None);
        // `DEP_QUICKJS_DEBUGGER` for mozjs's build script.
        println!("cargo:debugger=1");
    }
    if std::env::var_os("CARGO_FEATURE_LAZY_BINDING").is_some() {
        build.define("CONFIG_LAZY_BINDING", None);
    }
    if std::env::var_os("CARGO_FEATURE_ROPE_STRESS").is_some() {
        build.define("CONFIG_ROPE_STRESS", None);
    }
    // The 16-byte `JSValue` where quickjs.h would NaN-box values (x86_64, aarch64 OpenHarmony and
    // macOS), for systems whose pointers may not fit on 47 bits. Servo can't name the feature.
    println!("cargo:rerun-if-env-changed=SERVO_QUICKJS_WIDE_JSVALUE");
    if std::env::var_os("CARGO_FEATURE_WIDE_JSVALUE").is_some()
        || std::env::var("SERVO_QUICKJS_WIDE_JSVALUE").as_deref() == Ok("1")
    {
        build.define("JS_NO_NAN_BOXING", None);
    }
    // Native code for bytecode functions (Q96), compiled out by default: `SERVO_QUICKJS_NATIVE=1`
    // compiles the tier in, without native code; `SERVO_QUICKJS_NATIVE_INCLUDE=<absolute path>` with
    // the C file that tools/qjs-native made from a profile; `SERVO_QUICKJS_NATIVE_PROFILE=1` with the
    // profiler, which writes the profiles of every runtime to `QJS_NATIVE_PROFILE_DIR`;
    // `SERVO_QUICKJS_NATIVE_VERIFY=1` with the checks of the native code against the interpreter,
    // for tests. A runtime runs native code when `JS_SetNativeCode` turns it on. The engine reads
    // the variables `QJS_NATIVE*` only in the profiling and the checking builds, or with
    // `SERVO_QUICKJS_NATIVE_ENV=1`.
    for var in [
        "SERVO_QUICKJS_NATIVE",
        "SERVO_QUICKJS_NATIVE_PROFILE",
        "SERVO_QUICKJS_NATIVE_INCLUDE",
        "SERVO_QUICKJS_NATIVE_VERIFY",
        "SERVO_QUICKJS_NATIVE_ENV",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let native_include = std::env::var("SERVO_QUICKJS_NATIVE_INCLUDE").ok();
    let native_profile = std::env::var("SERVO_QUICKJS_NATIVE_PROFILE").as_deref() == Ok("1");
    let native_verify = std::env::var("SERVO_QUICKJS_NATIVE_VERIFY").as_deref() == Ok("1");
    if std::env::var("SERVO_QUICKJS_NATIVE").as_deref() == Ok("1")
        || native_profile
        || native_include.is_some()
    {
        build.define("CONFIG_NATIVE", None);
        build.define(
            "CONFIG_NATIVE_ENGINE_ID",
            format!("0x{:016x}ull", native_engine_id(dir)).as_str(),
        );
        if native_profile
            || native_verify
            || std::env::var("SERVO_QUICKJS_NATIVE_ENV").as_deref() == Ok("1")
        {
            build.define("CONFIG_NATIVE_ENV", None);
        }
        if native_profile {
            build.define("CONFIG_NATIVE_PROFILE", None);
        }
        if native_verify {
            build.define("CONFIG_NATIVE_VERIFY", None);
        }
        if let Some(file) = &native_include {
            build.define("CONFIG_NATIVE_INCLUDE", format!("\"{file}\"").as_str());
            println!("cargo:rerun-if-changed={file}");
        }
    }
    // Every pointer QuickJS boxes is checked to fit; `JSValue::mkptr_checked` is for those of Rust.
    build.define("JS_NAN_BOX_CHECK_POINTERS", None);
    // `src/lib.rs` defines `JSValue` in the representation the header selects for this target.
    println!("cargo:rustc-check-cfg=cfg(qjs_nan_boxing)");
    if nan_boxing(&build) {
        println!("cargo:rustc-cfg=qjs_nan_boxing");
        // `DEP_QUICKJS_NAN_BOXING` for mozjs's build script.
        println!("cargo:nan_boxing=1");
        // `src/jsvalue_layout.c` compares the answer with the header as compiled.
        build.define("SERVO_QUICKJS_NAN_BOXING", None);
    }
    build
        .files(
            [
                "quickjs.c",
                "dtoa.c",
                "libregexp.c",
                "libunicode.c",
                "cutils.c",
            ]
            .iter()
            .map(|f| dir.join(f)),
        )
        .file("src/static_wrappers.c")
        .file("src/jsvalue_layout.c")
        .compile("quickjs");
    println!("cargo:rerun-if-changed=quickjs");
    println!("cargo:rerun-if-changed=src/static_wrappers.c");
    println!("cargo:rerun-if-changed=src/jsvalue_layout.c");
}

/// The engine sources that native code (Q96) relies on beyond the bytecode it is matched by:
/// the magic numbers of builtins, the layout of structures, what instructions do.
/// `tools/qjs-native/check.py` has the same list.
const NATIVE_ENGINE_FILES: [&str; 11] = [
    "quickjs.c",
    "quickjs.h",
    "quickjs-atom.h",
    "quickjs-opcode.h",
    "quickjs-native.h",
    "quickjs-native-rt.h",
    "quickjs-native-op.h",
    "quickjs-native-cfuncs.h",
    "cutils.h",
    "list.h",
    "dtoa.h",
];

/// The identity of `NATIVE_ENGINE_FILES`, which profiles carry and generated code checks at
/// compile time: FNV-1a over their bytes but carriage returns, as `check.py` computes it.
fn native_engine_id(dir: &Path) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for name in NATIVE_ENGINE_FILES {
        for b in std::fs::read(dir.join(name)).unwrap() {
            if b != b'\r' {
                h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    h
}

/// Whether `quickjs.h` defines `JS_NAN_BOXING` with the build's target, flags and defines.
fn nan_boxing(build: &cc::Build) -> bool {
    let probe = Path::new(&std::env::var("OUT_DIR").unwrap()).join("nan_boxing_probe.c");
    std::fs::write(
        &probe,
        "#include \"quickjs.h\"\n#ifdef JS_NAN_BOXING\nservo_quickjs_nan_boxing\n#else\nservo_quickjs_wide_jsvalue\n#endif\n",
    )
    .unwrap();
    let expanded = build.clone().file(&probe).expand();
    let expanded = String::from_utf8_lossy(&expanded);
    let found = |marker| expanded.lines().any(|line| line.trim() == marker);
    match (
        found("servo_quickjs_nan_boxing"),
        found("servo_quickjs_wide_jsvalue"),
    ) {
        (true, false) => true,
        (false, true) => false,
        _ => panic!("the preprocessor did not say which JSValue quickjs.h selects (CFLAGS?)"),
    }
}
