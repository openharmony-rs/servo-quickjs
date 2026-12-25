/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the code that a stencil compiled in its caller's realm keeps. The writes it
//! defers run no script, leave a pending exception alone and give whole bytecode or none; it gives
//! the code up once it has its bytecode, however it got it, and writes the code compiled for it
//! whatever code of the script ends its collection, or nothing once that code is gone; released on
//! another thread, it leaves the code to the runtime's next drain or GC; and the code has the
//! caller's stack limit, and compiling the source again stays within the stack limit of the
//! thread it is on.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;
use std::sync::mpsc::channel;

use mozjs::context::JSContext;
use mozjs::glue::{EncodeStencilOffThread_C, EncodeStencil_C, FreeTranscodeBuffer};
use mozjs::jsapi::JS::{CollectDelazificationsResult, TranscodeResult};
use mozjs::jsapi::{self, AbortCollectingDelazifications, GCReason, JSObject, JSScript, Value};
use mozjs::jsval::{Int32Value, PrivateValue, UndefinedValue};
use mozjs::qjs;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    Compile1, CompileGlobalScriptToStencil, CurrentGlobalOrNull, FinishCollectingDelazifications,
    InstantiateGlobalStencil, JS_ClearPendingException, JS_ExecuteScript, JS_GetPendingException,
    JS_IsExceptionPending, JS_SetNativeStackQuota, JS_SetPendingException, JS_SetProperty,
    StartCollectingDelazifications,
};
use mozjs::rust::{transform_str_to_source_text, CompileOptionsWrapper, Runtime, Stencil};

mod stencil_common;
use stencil_common::{
    compile, compile_in_own_runtime, decode, encode, encode_on_another_thread, encode_written,
    engine, evaluate, gc, held, instantiate_options, new_global, with_realm,
};
#[cfg(feature = "debugger")]
use stencil_common::{debug, evaluate_in, new_debugger_global, UNDEBUG};

/// A script, kept alive by the autorelease pool.
fn instantiate(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    stencil: &Stencil,
) -> *mut JSScript {
    let options = instantiate_options(options);
    let script = unsafe { InstantiateGlobalStencil(cx, &options, **stencil, ptr::null_mut()) };
    assert!(!script.is_null());
    script
}

fn start_collecting(cx: &mut JSContext, script: *mut JSScript, stencil: &Stencil) {
    let mut collecting = CollectDelazificationsResult::NotSupported;
    rooted!(&in(cx) let script = script);
    assert!(unsafe {
        StartCollectingDelazifications(cx, script.handle(), **stencil, &mut collecting)
    });
    assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
}

fn run(cx: &mut JSContext, script: *mut JSScript) {
    rooted!(&in(cx) let script = script);
    rooted!(&in(cx) let mut rval = UndefinedValue());
    assert!(unsafe { JS_ExecuteScript(cx, script.handle(), rval.handle_mut()) });
}

fn finish_collecting(cx: &mut JSContext, script: *mut JSScript) {
    let mut finished = ptr::null_mut();
    rooted!(&in(cx) let script = script);
    unsafe {
        assert!(FinishCollectingDelazifications(
            cx,
            script.handle(),
            &mut finished
        ));
        jsapi::StencilRelease(finished);
    }
}

/// Takes the pending exception, as `String(exception)`.
fn take_exception(cx: &mut JSContext) -> Option<String> {
    unsafe {
        if !JS_IsExceptionPending(cx) {
            return None;
        }
        rooted!(&in(cx) let mut exception = UndefinedValue());
        assert!(JS_GetPendingException(cx, exception.handle_mut()));
        JS_ClearPendingException(cx);
        rooted!(&in(cx) let global = CurrentGlobalOrNull(cx));
        assert!(JS_SetProperty(
            cx,
            global.handle(),
            c"exception".as_ptr(),
            exception.handle()
        ));
    }
    let text = evaluate(cx, "String(exception)");
    Some(unsafe {
        mozjs::conversions::jsstr_to_string(cx, std::ptr::NonNull::new(text.to_string()).unwrap())
    })
}

/// Runtime's stack quotas (`mozjs::rust::Runtime::new`).
fn default_stack_quota(cx: &mut JSContext) {
    unsafe { JS_SetNativeStackQuota(cx, 1_048_576, 1_038_336, 935_936) };
}

/// The writes that a stencil compiled in its caller's realm defers to an encoding, or to the end
/// of a collection of delazifications, run no script and leave a pending exception as they found
/// it, also when the write fails, here because the stack quota is too small for the nesting. The
/// encoding then compiles the source again within the same quota: on that stack it fails too, and
/// with the quota back, it succeeds, with the same bytes.
#[test]
fn deferred_writes_run_no_script_and_keep_the_pending_exception() {
    let source = format!(
        "{}return 1;{}42",
        "function f(){".repeat(240),
        "}".repeat(240)
    );
    for step in ["encode", "abort", "finish"] {
        for pending in [true, false] {
            with_realm(|cx| unsafe {
                let options =
                    CompileOptionsWrapper::new(cx, c"https://example.com/deep.js".to_owned(), 1);
                let own = encode(cx, *compile_in_own_runtime(&options, &source, false)).unwrap();
                let stencil = compile(cx, &options, &source, false);
                let script = instantiate(cx, &options, &stencil);
                if step != "encode" {
                    start_collecting(cx, script, &stencil);
                }
                run(cx, script);
                evaluate(
                    cx,
                    "globalThis.seen = 0;\n\
                     Object.defineProperty(InternalError.prototype, 'name', {\n\
                       configurable: true, get() { seen++; return 'InternalError'; } });",
                );
                if pending {
                    rooted!(&in(cx) let exception = Int32Value(88));
                    JS_SetPendingException(
                        cx,
                        exception.handle(),
                        jsapi::ExceptionStackBehavior::Capture,
                    );
                }
                JS_SetNativeStackQuota(cx, 32_768, 32_768, 32_768);
                let encoded = match step {
                    "encode" => Some(encode(cx, *stencil)),
                    "abort" => {
                        AbortCollectingDelazifications(script);
                        None
                    }
                    _ => {
                        finish_collecting(cx, script);
                        None
                    }
                };
                default_stack_quota(cx);
                let expected = pending.then(|| "88".to_owned());
                assert_eq!(take_exception(cx), expected, "{step}");
                assert_eq!(evaluate(cx, "seen").to_int32(), 0, "{step}");
                if let Some(encoded) = encoded {
                    assert_eq!(encoded, Err(TranscodeResult::Failure));
                }
                assert_eq!(encode(cx, *stencil), Ok(own), "{step}");
            });
        }
    }
}

/// Once the stencil has its bytecode, in whatever order and however it got it, the stencil gives
/// the code up, whether an instantiation took it or not, so that holding it no longer keeps the
/// realm alive. Before that (`first`: instantiated, then nothing), it keeps the code, and with it
/// the realm, until it is released.
#[test]
fn stencils_give_their_code_up_once_they_have_their_bytecode() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/k.js".to_owned(), 1);
    let source = "var keep = function keep() { return globalThis; };";
    for order in [
        "first",
        "encode",
        "encode-on-another-thread",
        "instantiate-encode",
        "instantiate-twice",
        "encode-instantiate",
        "encode-on-another-thread-instantiate",
        "instantiate-encode-on-another-thread",
        "another-realm-first",
    ] {
        gc(cx);
        let start = mozjs::quickjs::realm_count();
        let stencil;
        {
            rooted!(&in(cx) let global = new_global(cx));
            let mut realm = AutoRealm::new_from_handle(cx, global.handle());
            let cx = &mut *realm;
            stencil = compile(cx, &options, source, false);
            match order {
                "encode" => {
                    encode(cx, *stencil).unwrap();
                }
                "encode-on-another-thread" => {
                    encode_on_another_thread(&stencil);
                }
                "instantiate-encode" => {
                    instantiate(cx, &options, &stencil);
                    encode(cx, *stencil).unwrap();
                }
                "instantiate-twice" => {
                    instantiate(cx, &options, &stencil);
                    instantiate(cx, &options, &stencil);
                }
                "encode-instantiate" => {
                    encode(cx, *stencil).unwrap();
                    instantiate(cx, &options, &stencil);
                }
                "encode-on-another-thread-instantiate" => {
                    encode_on_another_thread(&stencil);
                    instantiate(cx, &options, &stencil);
                }
                "instantiate-encode-on-another-thread" => {
                    instantiate(cx, &options, &stencil);
                    encode_on_another_thread(&stencil);
                }
                "another-realm-first" => {
                    rooted!(&in(cx) let other = new_global(cx));
                    let mut other_realm = AutoRealm::new_from_handle(cx, other.handle());
                    instantiate(&mut other_realm, &options, &stencil);
                    drop(other_realm);
                    instantiate(cx, &options, &stencil);
                }
                _ => {
                    instantiate(cx, &options, &stencil);
                }
            }
        }
        gc(cx);
        let kept = mozjs::quickjs::realm_count() - start;
        assert_eq!(kept, usize::from(order == "first"), "{order}");
        drop(stencil);
        gc(cx);
        assert_eq!(mozjs::quickjs::realm_count(), start, "{order}");
    }
}

/// A stencil released on another thread while it has its code, or encoded there, leaves the code
/// to the runtime's thread, which frees it when it next drains its whole autorelease pool, as
/// Servo does after each task, makes any full collection through the JSAPI, calls `JS_MaybeGC`,
/// or compiles to a stencil with a context, also outside a realm: the realm can go then, with no
/// other stencil operation needed.
#[test]
fn stencils_released_on_another_thread_free_their_code_at_the_next_task() {
    use mozjs::rust::wrappers2::{
        FinishIncrementalGC, JS_MaybeGC, NonIncrementalGC, PrepareForFullGC, SetLowMemoryState,
        StartIncrementalGC, JS_GC,
    };
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let rt = unsafe { jsapi::JS_GetRuntime(cx.raw_cx()) } as *mut qjs::JSRuntime;
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/o.js".to_owned(), 1);
    for encoded in [false, true] {
        for point in [
            "drain",
            "gc",
            "non-incremental",
            "incremental",
            "low-memory",
            "maybe",
            "compile",
        ] {
            gc(cx);
            let start = mozjs::quickjs::realm_count();
            let stencil;
            {
                rooted!(&in(cx) let global = new_global(cx));
                let mut realm = AutoRealm::new_from_handle(cx, global.handle());
                stencil = compile(&mut realm, &options, "var keep = 1;", false);
                instantiate(&mut realm, &options, &stencil);
            }
            mozjs::quickjs::drain_autorelease_pool();
            let kept = if encoded {
                encode_on_another_thread(&stencil);
                Some(stencil)
            } else {
                std::thread::spawn(move || drop(stencil)).join().unwrap();
                None
            };
            unsafe {
                match point {
                    "drain" => mozjs::quickjs::drain_autorelease_pool(),
                    "gc" => JS_GC(cx, GCReason::API),
                    "non-incremental" => {
                        PrepareForFullGC(cx);
                        NonIncrementalGC(cx, jsapi::GCOptions::Normal, GCReason::API);
                    }
                    "incremental" => {
                        StartIncrementalGC(
                            cx,
                            jsapi::GCOptions::Normal,
                            GCReason::API,
                            ptr::null(),
                        );
                        FinishIncrementalGC(cx, GCReason::API);
                    }
                    "low-memory" => {
                        SetLowMemoryState(cx, true);
                        SetLowMemoryState(cx, false);
                    }
                    "maybe" => JS_MaybeGC(cx),
                    _ => drop(compile(cx, &options, "1", false)),
                }
                // A collection that is no JSAPI call.
                qjs::JS_RunGC(rt);
            }
            assert_eq!(
                mozjs::quickjs::realm_count(),
                start,
                "{point} encoded={encoded}"
            );
            drop(kept);
        }
    }
}

thread_local! {
    /// Whether the hook ends a collection with Finish, not Abort.
    static FINISH_IN_HOOK: Cell<bool> = const { Cell::new(false) };
    /// How many collections the hook ended, with Abort or Finish, on this thread.
    static ENDED_IN_HOOK: Cell<usize> = const { Cell::new(0) };
}

/// A module load hook that ends the collection of the script that imports, the referrer, which
/// is the innermost running code: a function of the script, or eval or Function code it made.
unsafe extern "C" fn end_collection_hook(
    cx: *mut jsapi::JSContext,
    referrer: jsapi::Handle<*mut JSScript>,
    _request: jsapi::Handle<*mut JSObject>,
    _host_defined: jsapi::HandleValue,
    _payload: jsapi::HandleValue,
    _line: u32,
    _column: jsapi::ColumnNumberOneOrigin,
) -> bool {
    unsafe {
        if FINISH_IN_HOOK.get() {
            let mut finished = ptr::null_mut();
            if jsapi::FinishCollectingDelazifications(cx, referrer, &mut finished) {
                ENDED_IN_HOOK.set(ENDED_IN_HOOK.get() + 1);
                jsapi::StencilRelease(finished);
            } else {
                jsapi::JS_ClearPendingException(cx);
            }
        } else {
            let code = qjs::JSValue::mkptr(qjs::JS_TAG_FUNCTION_BYTECODE, *referrer.ptr as _);
            let collecting = !qjs::JS_GetScriptHostData(code).is_null();
            jsapi::AbortCollectingDelazifications(*referrer.ptr);
            if collecting && qjs::JS_GetScriptHostData(code).is_null() {
                ENDED_IN_HOOK.set(ENDED_IN_HOOK.get() + 1);
            }
        }
    }
    true
}

/// Whatever code of a script ends its collection, a function of it, its eval or `Function` code
/// (all of which share its [[ScriptOrModule]] record), the bytecode written, when it ends and not
/// before, is that of the code compiled for the stencil: an encoding that cannot compile has the
/// bytes of a compilation in a runtime of its own, and a stencil decoded from it runs the whole
/// script again.
#[test]
fn collections_ended_through_any_code_of_the_script_write_the_script() {
    for (how, import) in [
        ("nested", "(function inner() { import('abc'); })();"),
        ("eval", "eval(\"import('abc')\");"),
        ("indirect-eval", "(0, eval)(\"import('abc')\");"),
        ("function", "new Function(\"import('abc')\")();"),
    ] {
        for finish in [false, true] {
            with_realm(|cx| unsafe {
                let case = format!("{how} finish={finish}");
                FINISH_IN_HOOK.set(finish);
                jsapi::SetModuleLoadHook(
                    jsapi::JS_GetRuntime(cx.raw_cx()),
                    Some(end_collection_hook),
                );
                let options =
                    CompileOptionsWrapper::new(cx, c"https://example.com/h.js".to_owned(), 1);
                let source = format!("globalThis.hits = (globalThis.hits || 0) + 1; {import}");
                let control =
                    encode(cx, *compile_in_own_runtime(&options, &source, false)).unwrap();
                let stencil = compile(cx, &options, &source, false);
                let script = instantiate(cx, &options, &stencil);
                start_collecting(cx, script, &stencil);
                assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
                let ended = ENDED_IN_HOOK.get();
                run(cx, script);
                assert_eq!(take_exception(cx), None, "{case}");
                assert_eq!(ENDED_IN_HOOK.get() - ended, 1, "{case}");
                let encoded = encode_written(*stencil).unwrap();
                assert!(encoded == control, "{case}");
                let decoded = decode(cx, &options, &encoded).unwrap();
                let again = instantiate(cx, &options, &decoded);
                run(cx, again);
                assert_eq!(evaluate(cx, "hits").to_int32(), 2, "{case}");
            });
        }
    }
}

/// A collection that code of a script ends after the script's own code was freed writes nothing:
/// the script's record no longer knows that code (patch Q93), so an encoding compiles the source
/// again.
#[test]
fn collections_ended_after_the_scripts_code_is_gone_write_nothing() {
    for finish in [false, true] {
        with_realm(|cx| unsafe {
            FINISH_IN_HOOK.set(finish);
            jsapi::SetModuleLoadHook(jsapi::JS_GetRuntime(cx.raw_cx()), Some(end_collection_hook));
            let options = CompileOptionsWrapper::new(cx, c"https://example.com/g.js".to_owned(), 1);
            let source = "globalThis.later = function inner() { import('abc'); };";
            let control = encode(cx, *compile_in_own_runtime(&options, source, false)).unwrap();
            let stencil = compile(cx, &options, source, false);
            let script = instantiate(cx, &options, &stencil);
            start_collecting(cx, script, &stencil);
            run(cx, script);
            // Only the autorelease pool held the script's code.
            gc(cx);
            assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
            let ended = ENDED_IN_HOOK.get();
            evaluate(cx, "later()");
            assert_eq!(take_exception(cx), None, "finish={finish}");
            assert_eq!(ENDED_IN_HOOK.get() - ended, 1, "finish={finish}");
            assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
            assert!(encode(cx, *stencil).unwrap() == control, "finish={finish}");
        });
    }
}

/// Arrays nested `depth` deep.
fn nested(depth: usize) -> String {
    format!("var nested = {}1{};", "[".repeat(depth), "]".repeat(depth))
}

/// Compiles `source` with a native stack quota of 64 KiB, directly or (`stencil`) to a stencil
/// with the context: whether it compiled, and the error it threw.
fn compile_on_a_small_stack(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    source: &str,
    stencil: bool,
) -> (bool, Option<String>) {
    let mut text = transform_str_to_source_text(source);
    let compiled = unsafe {
        JS_SetNativeStackQuota(cx, 65_536, 65_536, 65_536);
        let compiled = if stencil {
            !Stencil::from_raw(CompileGlobalScriptToStencil(cx, options.ptr, &mut text)).is_null()
        } else {
            !Compile1(cx, options.ptr, &mut text).is_null()
        };
        default_stack_quota(cx);
        compiled
    };
    (compiled, take_exception(cx))
}

/// Compiled with a context, a stencil has the caller's native stack limit, as a direct
/// compilation has: the least nesting that the one rejects, the other rejects too, with the same
/// error, and half of it both accept. A compilation in a runtime of its own, with QuickJS's
/// default limit, accepts it.
#[test]
fn stencils_compile_with_the_callers_stack_limit() {
    with_realm(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/s.js".to_owned(), 1);
        let rejected = (0..13)
            .map(|k| 1 << k)
            .find(|&depth| !compile_on_a_small_stack(cx, &options, &nested(depth), false).0)
            .expect("nesting that a small stack rejects");
        for depth in [rejected / 2, rejected] {
            let direct = compile_on_a_small_stack(cx, &options, &nested(depth), false);
            let staged = compile_on_a_small_stack(cx, &options, &nested(depth), true);
            assert_eq!(staged, direct, "{depth}");
            let expected = (depth == rejected).then(|| "SyntaxError: stack overflow".to_owned());
            assert_eq!(direct, (expected.is_none(), expected), "{depth}");
        }
        compile_in_own_runtime(&options, &nested(rejected), false);
    });
}

/// The first instantiation in its realm takes the code as it is, without reading it, so it needs
/// less stack than a read: on a small stack, it instantiates nesting that a later instantiation,
/// which reads the bytecode (written by an encoding in between), rejects.
#[test]
fn first_instantiations_need_no_stack_for_reading() {
    with_realm(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/r.js".to_owned(), 1);
        let source = format!(
            "{}return 1;{}",
            "function f(){".repeat(240),
            "}".repeat(240)
        );
        let stencil = compile(cx, &options, &source, false);
        let instantiated: Vec<_> = (0..2)
            .map(|i| {
                if i == 1 {
                    encode(cx, *stencil).unwrap();
                }
                JS_SetNativeStackQuota(cx, 32_768, 32_768, 32_768);
                let options = instantiate_options(&options);
                let instantiated =
                    !InstantiateGlobalStencil(cx, &options, *stencil, ptr::null_mut()).is_null();
                default_stack_quota(cx);
                (instantiated, take_exception(cx))
            })
            .collect();
        assert_eq!(
            instantiated,
            [
                (true, None),
                (false, Some("InternalError: stack overflow".to_owned()))
            ]
        );
    });
}

/// The environment variable that gives a test the case to run in a process of its own.
const CASE: &str = "QJS_STENCIL_CASE";

/// Runs `test` of this binary in a process of its own for each of `cases`, given in `CASE`, and
/// returns what each printed after "RESULT ". A process that dies, as when a thread overruns its
/// stack, fails the test.
fn in_processes(test: &str, cases: &[String]) -> Vec<String> {
    cases
        .iter()
        .map(|case| {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([test, "--exact", "--nocapture", "--test-threads=1"])
                .env(CASE, case)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "{case}: {}\n{stdout}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            stdout
                .lines()
                .find_map(|line| Some(line.split_once("RESULT ")?.1))
                .unwrap_or_else(|| panic!("{case}: {stdout}"))
                .to_owned()
        })
        .collect()
}

/// The stack of the threads that compile a stencil again in `DeepCase`s.
const SMALL_STACK: usize = 256 << 10;

/// A case of a stencil compiled again on a thread with `SMALL_STACK`: whether it nests too deep
/// for that stack (functions 1000 deep, else arrays 10 deep for "set" and 60 deep otherwise), and
/// for an encoding whether its frontend context has the quota for a quarter of that stack ("set",
/// "mid"), none ("unset"), is a null context ("null"), or a context of a runtime without a quota
/// ("context"); an instantiation's runtime has three quarters of that stack, or 32 KiB ("mid").
struct DeepCase {
    deep: bool,
    mode: String,
}

impl DeepCase {
    /// The cases of `modes`, each for a script that fits and one that nests too deep.
    fn all(modes: &[&str]) -> Vec<String> {
        let mut cases = Vec::new();
        for mode in modes {
            for deep in [false, true] {
                cases.push(format!("{deep} {mode}"));
            }
        }
        cases
    }

    fn parse(case: &str) -> DeepCase {
        let fields: Vec<&str> = case.split(' ').collect();
        DeepCase {
            deep: fields[0] == "true",
            mode: fields[1].to_owned(),
        }
    }

    fn source(&self) -> String {
        if self.deep {
            format!(
                "{}return 1;{}",
                "function f(){".repeat(1000),
                "}".repeat(1000)
            )
        } else {
            let depth = if self.mode == "set" { 10 } else { 60 };
            format!("var a = {}1{};", "[".repeat(depth), "]".repeat(depth))
        }
    }
}

/// Compiles the case's source with the context in a realm of a runtime with a large stack, and
/// calls `then` there with the stencil and the encoding of another one compiled so.
fn compiled_deep(case: &DeepCase, then: impl FnOnce(Stencil, Vec<u8>) -> String + Send) -> String {
    let source = case.source();
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn_scoped(scope, move || {
                let mut runtime = Runtime::new(engine());
                let cx = runtime.cx();
                unsafe { JS_SetNativeStackQuota(cx, 48 << 20, 48 << 20, 48 << 20) };
                let options =
                    CompileOptionsWrapper::new(cx, c"https://example.com/deep.js".to_owned(), 1);
                rooted!(&in(cx) let global = new_global(cx));
                let mut realm = AutoRealm::new_from_handle(cx, global.handle());
                let cx = &mut *realm;
                let stencil = compile(cx, &options, &source, false);
                let again = compile(cx, &options, &source, false);
                let control = encode(cx, *again).unwrap();
                then(stencil, control)
            })
            .unwrap()
            .join()
            .unwrap()
    })
}

/// Whether the shim knows the calling thread's stack, which bounds QuickJS's default limit.
const STACK_KNOWN: bool = cfg!(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
));

/// A stencil without bytecode yet, encoded off its runtime's thread on a thread with a small stack,
/// whose frontend context has the quota for a quarter of that stack, is compiled again within that
/// quota: deep nesting fails the encoding instead of overrunning the stack, and so does nesting that
/// QuickJS's default limit fits ("mid"). Without a quota, with a null context, and with a context
/// whose runtime has no quota, that limit is bounded by nine tenths of the thread's stack where the
/// shim knows it. Each case runs in a process of its own.
#[test]
fn off_thread_encodings_compile_within_the_frontend_contexts_quota() {
    if let Ok(case) = std::env::var(CASE) {
        let case = DeepCase::parse(&case);
        let mode = case.mode.clone();
        let result = compiled_deep(&case, |stencil, control| {
            std::thread::Builder::new()
                .stack_size(SMALL_STACK)
                .spawn(move || {
                    let fc = mozjs::offthread::FrontendContext::new();
                    if mode == "set" || mode == "mid" {
                        fc.set_stack_quota(SMALL_STACK / 4);
                    }
                    let (mut data, mut len) = (ptr::null_mut(), 0);
                    let result = unsafe {
                        match mode.as_str() {
                            "null" => {
                                EncodeStencil_C(ptr::null_mut(), *stencil, &mut data, &mut len)
                            }
                            "context" => {
                                let cx = jsapi::JS_NewContext(u32::MAX, ptr::null_mut());
                                let result = EncodeStencil_C(cx, *stencil, &mut data, &mut len);
                                jsapi::JS_DestroyContext(cx);
                                result
                            }
                            _ => EncodeStencilOffThread_C(*fc, *stencil, &mut data, &mut len),
                        }
                    };
                    if result != TranscodeResult::Ok {
                        return format!("{result:?}");
                    }
                    let same = unsafe { std::slice::from_raw_parts(data, len) } == control;
                    unsafe { FreeTranscodeBuffer(data, len) };
                    if same { "same" } else { "different" }.to_owned()
                })
                .unwrap()
                .join()
                .unwrap()
        });
        println!("RESULT {result}");
        return;
    }
    let modes: &[&str] = if STACK_KNOWN {
        &["set", "mid", "unset", "null", "context"]
    } else {
        &["set", "mid"]
    };
    let cases = DeepCase::all(modes);
    let results = in_processes(
        "off_thread_encodings_compile_within_the_frontend_contexts_quota",
        &cases,
    );
    for (case, result) in cases.iter().zip(&results) {
        let parsed = DeepCase::parse(case);
        let expected = if parsed.deep || parsed.mode == "mid" {
            "Failure"
        } else {
            "same"
        };
        assert_eq!(result, expected, "{case}");
    }
}

/// A stencil without bytecode yet, instantiated by another runtime on a thread with a small stack,
/// whose quota is set for that stack, is compiled again within what is left of that quota: deep
/// nesting throws a stack overflow instead of overrunning the stack, and so does nesting that fits
/// nine tenths of the stack but not a quota of 32 KiB ("mid"). Each case runs in a process of its
/// own.
#[test]
fn instantiations_in_other_runtimes_compile_within_their_quota() {
    if let Ok(case) = std::env::var(CASE) {
        let case = DeepCase::parse(&case);
        let mid = case.mode == "mid";
        let result = compiled_deep(&case, |stencil, _| {
            std::thread::Builder::new()
                .stack_size(SMALL_STACK)
                .spawn(move || {
                    let mut runtime = Runtime::new(engine());
                    let cx = runtime.cx();
                    let quota = SMALL_STACK - SMALL_STACK / 4;
                    unsafe { JS_SetNativeStackQuota(cx, quota, quota, quota) };
                    let options = CompileOptionsWrapper::new(
                        cx,
                        c"https://example.com/deep.js".to_owned(),
                        1,
                    );
                    rooted!(&in(cx) let global = new_global(cx));
                    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
                    let cx = &mut *realm;
                    let options = instantiate_options(&options);
                    let instantiated = unsafe {
                        if mid {
                            JS_SetNativeStackQuota(cx, 32 << 10, 32 << 10, 32 << 10);
                        }
                        let instantiated =
                            !InstantiateGlobalStencil(cx, &options, *stencil, ptr::null_mut())
                                .is_null();
                        JS_SetNativeStackQuota(cx, quota, quota, quota);
                        instantiated
                    };
                    let exception = take_exception(cx);
                    drop(stencil);
                    match (instantiated, exception) {
                        (true, None) => "instantiated".to_owned(),
                        (false, Some(exception)) => exception,
                        other => format!("{other:?}"),
                    }
                })
                .unwrap()
                .join()
                .unwrap()
        });
        println!("RESULT {result}");
        return;
    }
    let cases = DeepCase::all(&["set", "mid"]);
    let results = in_processes(
        "instantiations_in_other_runtimes_compile_within_their_quota",
        &cases,
    );
    for (case, result) in cases.iter().zip(&results) {
        let parsed = DeepCase::parse(case);
        if parsed.deep || parsed.mode == "mid" {
            assert!(
                result.ends_with("Error: stack overflow"),
                "{case}: {result}"
            );
        } else {
            assert_eq!(result, "instantiated", "{case}");
        }
    }
}

fn malloc_size(rt: *mut qjs::JSRuntime) -> usize {
    unsafe {
        let mut usage = std::mem::zeroed::<qjs::JSMemoryUsage>();
        qjs::JS_ComputeMemoryUsage(rt, &mut usage);
        usage.malloc_size as usize
    }
}

/// Whether a write of `script` itself works now, as the write the stencil defers would; it leaves
/// no exception.
fn writes_whole(script: *mut JSScript) -> bool {
    let script = qjs::JSValue::mkptr(qjs::JS_TAG_FUNCTION_BYTECODE, script as _);
    unsafe {
        let realm = qjs::JS_GetScriptRealm(script);
        assert!(!realm.is_null());
        let mut len = 0;
        let flags = qjs::JS_WRITE_OBJ_BYTECODE | qjs::JS_WRITE_OBJ_NO_SOURCE_TEXT;
        let written = qjs::JS_WriteObject(realm, &mut len, script, flags as i32);
        if !written.is_null() {
            qjs::js_free(realm, written as *mut c_void);
        }
        let whole = !written.is_null() && qjs::JS_HasException(realm) == 0;
        qjs::JS_FreeValue(realm, qjs::JS_GetException(realm));
        whole
    }
}

/// Compiles, instantiates and runs a script in a new realm, with a name whose atom has a high
/// index (`atoms`) or a 256 KiB string, starts a collection for Abort and Finish, and makes `step`
/// with `extra` bytes of memory left. Checks that this leaves no exception and that the stencil
/// then encodes to the bytes of a compilation in a runtime of its own, and returns whether a write
/// of the code itself worked at that limit.
fn deferred_write_under_a_limit(step: &str, atoms: bool, extra: usize) -> bool {
    let mut whole = false;
    with_realm(|cx| unsafe {
        let rt = jsapi::JS_GetRuntime(cx.raw_cx()) as *mut qjs::JSRuntime;
        let name = if atoms {
            evaluate(
                cx,
                "globalThis.a = {}; for (let i = 0; i < 20000; i++) a['word' + i] = i;",
            );
            c"word19999"
        } else {
            c"https://example.com/limit.js"
        };
        let source = if atoms {
            "1;".to_owned()
        } else {
            format!("globalThis.value = '{}';", "a".repeat(1 << 18))
        };
        let options = CompileOptionsWrapper::new(cx, name.to_owned(), 1);
        let control = encode(cx, *compile_in_own_runtime(&options, &source, false)).unwrap();
        let stencil = compile(cx, &options, &source, false);
        let script = instantiate(cx, &options, &stencil);
        if step != "encode" {
            start_collecting(cx, script, &stencil);
        }
        run(cx, script);
        let case = format!("{step} atoms={atoms} +{extra}");
        assert!(!JS_IsExceptionPending(cx), "{case}");
        qjs::JS_SetMemoryLimit(rt, malloc_size(rt) + extra);
        whole = writes_whole(script);
        let encoded = match step {
            "encode" => Some(encode(cx, *stencil)),
            "abort" => {
                AbortCollectingDelazifications(script);
                None
            }
            _ => {
                finish_collecting(cx, script);
                None
            }
        };
        qjs::JS_SetMemoryLimit(rt, usize::MAX);
        assert_eq!(take_exception(cx), None, "{case}");
        let encoded = encoded.unwrap_or_else(|| encode(cx, *stencil));
        assert!(encoded == Ok(control), "{case}");
    });
    whole
}

/// The writes a stencil defers give whole bytecode or none (patch Q90): under a memory limit,
/// bisected from one at which a write fails at once to one at which it works, encodings, Abort
/// and Finish leave no exception, and the stencil encodes to the bytes of a compilation in a
/// runtime of its own, written from the code or, when that failed, compiled again.
#[test]
fn deferred_writes_under_a_memory_limit_give_whole_bytecode() {
    for step in ["encode", "abort", "finish"] {
        for atoms in [false, true] {
            let at = |extra| deferred_write_under_a_limit(step, atoms, extra);
            assert!(!at(0), "{step} atoms={atoms}");
            let (mut failing, mut working) = (0, 1024);
            while !at(working) {
                failing = working;
                working *= 2;
                assert!(working < 1 << 26, "{step} atoms={atoms}");
            }
            while working - failing > 16 {
                let middle = failing + (working - failing) / 2;
                if at(middle) {
                    working = middle;
                } else {
                    failing = middle;
                }
            }
        }
    }
}

/// A stencil that only another runtime meets leaves its code to the runtime that compiled it,
/// which writes the bytecode from the code, if the stencil has none, and frees the code at its next
/// tidy point, so that its realm goes, also while the other runtime's script collects into the
/// stencil: an instantiation, which read the bytecode ("read") or, while a debugger is active,
/// compiled the source ("debugger"), hands the code over at once, and so does a collection started
/// into it by another script ("start"). Two runtimes whose scripts collect into each other's
/// stencils (also when one of them ends its collection, "debugger-end") so keep no realm alive.
#[test]
fn stencils_that_only_other_runtimes_instantiate_give_their_code_up() {
    let source = "var keep = function keep() { return globalThis; };";
    let mut cases = vec!["read", "start"];
    if cfg!(feature = "debugger") {
        cases.extend(["debugger", "debugger-end"]);
    }
    for how in cases {
        let (to_second, from_first) = channel::<Option<Stencil>>();
        let (to_first, from_second) = channel::<Option<Stencil>>();
        let ends = [(to_second, from_second), (to_first, from_first)];
        let threads: Vec<_> = ends
            .into_iter()
            .enumerate()
            .map(|(index, (send, receive))| {
                std::thread::spawn(move || {
                    // Waits for the other thread, or fails once it is gone.
                    let meet = || {
                        let _ = send.send(None);
                        assert!(receive.recv().unwrap().is_none());
                    };
                    let mut runtime = Runtime::new(engine());
                    let cx = runtime.cx();
                    let options =
                        CompileOptionsWrapper::new(cx, c"https://example.com/x.js".to_owned(), 1);
                    let own = encode(cx, *compile_in_own_runtime(&options, source, false)).unwrap();
                    #[cfg(feature = "debugger")]
                    let debugger = new_debugger_global(cx);
                    gc(cx);
                    let start = mozjs::quickjs::realm_count();
                    let mine;
                    {
                        rooted!(&in(cx) let global = new_global(cx));
                        let (local, other) = {
                            let mut realm = AutoRealm::new_from_handle(cx, global.handle());
                            mine = compile(&mut realm, &options, source, false);
                            let local = compile(&mut realm, &options, source, false);
                            send.send(Some(held(*mine))).unwrap();
                            (local, receive.recv().unwrap().unwrap())
                        };
                        #[cfg(feature = "debugger")]
                        if how.starts_with("debugger") {
                            debug(cx, debugger, global.get());
                        }
                        {
                            let mut realm = AutoRealm::new_from_handle(cx, global.handle());
                            let cx = &mut *realm;
                            let met = if how == "start" { &local } else { &other };
                            let script = instantiate(cx, &options, met);
                            let hand_overs = mozjs::quickjs::stencil_hand_overs(*other);
                            assert_eq!(hand_overs, usize::from(how != "start"), "{how}");
                            start_collecting(cx, script, &other);
                            assert_eq!(mozjs::quickjs::stencil_hand_overs(*other), 1);
                            meet();
                            run(cx, script);
                            if how == "debugger-end" && index == 0 {
                                unsafe { AbortCollectingDelazifications(script) };
                                let code =
                                    qjs::JSValue::mkptr(qjs::JS_TAG_FUNCTION_BYTECODE, script as _);
                                assert!(unsafe { qjs::JS_GetScriptHostData(code) }.is_null());
                            }
                        }
                        #[cfg(feature = "debugger")]
                        if how.starts_with("debugger") {
                            evaluate_in(cx, debugger, UNDEBUG);
                        }
                    }
                    meet();
                    // Only a read in the other runtime compiled the source; else this runtime's
                    // next tidy point writes the bytecode from the code.
                    if how != "read" {
                        assert_eq!(encode_written(*mine), Err(TranscodeResult::Failure));
                    }
                    unsafe { mozjs::rust::wrappers2::JS_MaybeGC(cx) };
                    assert!(encode_written(*mine) == Ok(own), "{how}");
                    drop(mine);
                    gc(cx);
                    let kept = mozjs::quickjs::realm_count() - start;
                    meet();
                    kept
                })
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), 0, "{how}");
        }
    }
}

/// However often other threads encode a stencil, it waits for the runtime's thread to give its
/// code up once, with one reference, until that thread does.
#[test]
fn stencils_are_handed_over_once() {
    with_realm(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/once.js".to_owned(), 1);
        let stencil = compile(cx, &options, "var once = 1;", false);
        for _ in 0..10 {
            encode_on_another_thread(&stencil);
        }
        assert_eq!(mozjs::quickjs::stencil_hand_overs(*stencil), 1);
        mozjs::rust::wrappers2::JS_MaybeGC(cx);
        assert_eq!(mozjs::quickjs::stencil_hand_overs(*stencil), 0);
    });
}

thread_local! {
    /// The object whose last reference the release hook of script privates drops.
    static HELD: Cell<*mut JSObject> = const { Cell::new(ptr::null_mut()) };
    /// The script whose collection the release hook of script privates aborts.
    static ABORTED: Cell<*mut JSScript> = const { Cell::new(ptr::null_mut()) };
}

unsafe extern "C" fn add_ref_private(_private: *const Value) {}

unsafe extern "C" fn release_private(_private: *const Value) {
    let held = HELD.replace(ptr::null_mut());
    if !held.is_null() {
        unsafe { mozjs::quickjs::release_object(held) };
    }
    let aborted = ABORTED.replace(ptr::null_mut());
    if !aborted.is_null() {
        unsafe { AbortCollectingDelazifications(aborted) };
    }
}

/// A stencil's first instance (`script`), with a private that the release hook acts on, which the
/// stencil alone keeps.
fn instance_with_private(cx: &mut JSContext, stencil: &Stencil) -> *mut JSScript {
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/p.js".to_owned(), 1);
    unsafe {
        let rt = jsapi::JS_GetRuntime(cx.raw_cx());
        jsapi::SetScriptPrivateReferenceHooks(rt, Some(add_ref_private), Some(release_private));
        let script = instantiate(cx, &options, stencil);
        jsapi::SetScriptPrivate(script, &PrivateValue(1 as *const c_void));
        mozjs::quickjs::drain_autorelease_pool();
        script
    }
}

/// Freeing the code that a stencil released on another thread left to the runtime's thread can
/// release more into the autorelease pool, here an object that a script private's release hook
/// drops: the whole drain of the pool that frees the code drains that too, also the one before a
/// GC (`drain_pool_and_gc`).
#[test]
fn drains_that_free_left_code_drain_what_it_releases() {
    for and_gc in [false, true] {
        with_realm(|cx| unsafe {
            let options = CompileOptionsWrapper::new(cx, c"https://example.com/p.js".to_owned(), 1);
            let held = evaluate(cx, "({})").to_object();
            mozjs::quickjs::retain_object(held);
            HELD.set(held);
            let stencil = compile(cx, &options, "1;", false);
            instance_with_private(cx, &stencil);
            std::thread::spawn(move || drop(stencil)).join().unwrap();
            if and_gc {
                mozjs::quickjs::drain_pool_and_gc();
            } else {
                mozjs::quickjs::drain_autorelease_pool();
            }
            assert!(HELD.get().is_null(), "and_gc={and_gc}");
            assert_eq!(mozjs::quickjs::autorelease_pool_len(), 0, "and_gc={and_gc}");
        });
    }
}

/// A collection that another script starts into a stencil whose code only the stencil keeps makes
/// the stencil give its code up: freeing it can run the release hook of its script's private,
/// which here aborts that collection, which ends once. A write into the ended collection would
/// show only under the address sanitizer.
#[test]
fn collections_aborted_while_they_start() {
    with_realm(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/p.js".to_owned(), 1);
        let stencil = compile(cx, &options, "1;", false);
        instance_with_private(cx, &stencil);
        let other = compile(cx, &options, "2;", false);
        let script = instantiate(cx, &options, &other);
        ABORTED.set(script);
        start_collecting(cx, script, &stencil);
        assert!(ABORTED.get().is_null());
        rooted!(&in(cx) let script = script);
        assert!(!FinishCollectingDelazifications(
            cx,
            script.handle(),
            &mut ptr::null_mut()
        ));
        assert!(take_exception(cx).is_some());
    });
}

/// A compilation to a stencil with the context while an exception is pending leaves it as it was:
/// it compiles in a runtime of its own then, as QuickJS's parser can replace the exception with an
/// error it throws and drops while it looks ahead, here at a division after a template.
#[test]
fn compilations_with_an_exception_pending_keep_it() {
    with_realm(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/e.js".to_owned(), 1);
        rooted!(&in(cx) let exception = Int32Value(88));
        JS_SetPendingException(
            cx,
            exception.handle(),
            jsapi::ExceptionStackBehavior::Capture,
        );
        compile(cx, &options, "[(`4` / 2)]", false);
        assert_eq!(take_exception(cx), Some("88".to_owned()));
    });
}

/// The bytecode a stencil writes from its code when its collection ends has the bytes of a
/// frontend context's compilation also when code run before made a string of its source with
/// 16-bit characters, here a property key that the script's literal is the atom of (patch Q95).
#[test]
fn encodings_do_not_depend_on_the_strings_made_before() {
    with_realm(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/w.js".to_owned(), 1);
        evaluate(cx, "globalThis[RegExp.escape('\\u2028')] = 17;");
        let source = "globalThis['\\\\u2028']";
        let stencil = compile(cx, &options, source, false);
        let script = instantiate(cx, &options, &stencil);
        start_collecting(cx, script, &stencil);
        assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
        unsafe { AbortCollectingDelazifications(script) };
        assert_eq!(
            encode_written(*stencil).unwrap(),
            encode(cx, *compile_in_own_runtime(&options, source, false)).unwrap()
        );
    });
}
