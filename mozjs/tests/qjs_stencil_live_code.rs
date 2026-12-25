/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the code that a stencil compiled in its caller's realm keeps, a script's or a
//! module's. The writes it defers run no script, leave a pending exception alone and give whole
//! bytecode or none; it gives the code up once it has its bytecode, however it got it, and writes
//! the code compiled for it whatever code of the script or module ends its collection, or nothing
//! once that code is gone; released on another thread, it leaves the code to the runtime's next
//! drain or GC; the code has the caller's stack limit, and compiling the source again stays within
//! the stack limit of the thread it is on; and a module's collection ends with the module written
//! through either of its handles, also after its link failed.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;
use std::sync::mpsc::channel;

use mozjs::context::JSContext;
use mozjs::glue::{EncodeStencilOffThread_C, EncodeStencil_C, FreeTranscodeBuffer};
use mozjs::jsapi::JS::{CollectDelazificationsResult, TranscodeResult};
use mozjs::jsapi::{
    self, AbortCollectingDelazifications, AbortCollectingDelazifications1, GCReason, JSObject,
    JSScript, Value,
};
use mozjs::jsval::{Int32Value, PrivateValue, UndefinedValue};
use mozjs::qjs;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    Compile1, CompileGlobalScriptToStencil, CompileModule1, CompileModuleScriptToStencil,
    CurrentGlobalOrNull, FinishCollectingDelazifications, FinishCollectingDelazifications1,
    GetModuleScript, InstantiateGlobalStencil, InstantiateModuleStencil, JS_ClearPendingException,
    JS_ExecuteScript, JS_GetPendingException, JS_IsExceptionPending, JS_SetNativeStackQuota,
    JS_SetPendingException, JS_SetProperty, ModuleEvaluate, ModuleLink,
    StartCollectingDelazifications, StartCollectingDelazifications1,
};
use mozjs::rust::{transform_str_to_source_text, CompileOptionsWrapper, Runtime, Stencil};

mod stencil_common;
use stencil_common::{
    compile, compile_in_own_runtime, decode, encode, encode_on_another_thread, encode_written,
    engine, evaluate, gc, held, instantiate_options, new_global, with_realm,
};
#[cfg(feature = "debugger")]
use stencil_common::{debug, evaluate_in, new_debugger_global, UNDEBUG};

/// A script or a module record, kept alive by the autorelease pool.
#[derive(Clone, Copy)]
enum Code {
    Script(*mut JSScript),
    Module(*mut JSObject),
}

fn instantiate(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    stencil: &Stencil,
    module: bool,
) -> Code {
    let options = instantiate_options(options);
    unsafe {
        if module {
            let record = InstantiateModuleStencil(cx, &options, **stencil, ptr::null_mut());
            assert!(!record.is_null());
            Code::Module(record)
        } else {
            let script = InstantiateGlobalStencil(cx, &options, **stencil, ptr::null_mut());
            assert!(!script.is_null());
            Code::Script(script)
        }
    }
}

fn start_collecting(cx: &mut JSContext, code: Code, stencil: &Stencil) {
    let mut collecting = CollectDelazificationsResult::NotSupported;
    unsafe {
        match code {
            Code::Script(script) => {
                rooted!(&in(cx) let script = script);
                assert!(StartCollectingDelazifications(
                    cx,
                    script.handle(),
                    **stencil,
                    &mut collecting
                ));
            }
            Code::Module(record) => {
                rooted!(&in(cx) let record = record);
                assert!(StartCollectingDelazifications1(
                    cx,
                    record.handle(),
                    **stencil,
                    &mut collecting
                ));
            }
        }
    }
    assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
}

/// Runs a script, or links and evaluates a module that imports nothing.
fn run(cx: &mut JSContext, code: Code) {
    rooted!(&in(cx) let mut rval = UndefinedValue());
    unsafe {
        match code {
            Code::Script(script) => {
                rooted!(&in(cx) let script = script);
                assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
            }
            Code::Module(record) => {
                rooted!(&in(cx) let record = record);
                assert!(ModuleLink(cx, record.handle()));
                assert!(ModuleEvaluate(cx, record.handle(), rval.handle_mut()));
            }
        }
    }
}

fn abort_collecting(code: Code) {
    unsafe {
        match code {
            Code::Script(script) => AbortCollectingDelazifications(script),
            Code::Module(record) => AbortCollectingDelazifications1(record),
        }
    }
}

fn finish_collecting(cx: &mut JSContext, code: Code) {
    let mut finished = ptr::null_mut();
    unsafe {
        match code {
            Code::Script(script) => {
                rooted!(&in(cx) let script = script);
                assert!(FinishCollectingDelazifications(
                    cx,
                    script.handle(),
                    &mut finished
                ));
            }
            Code::Module(record) => {
                rooted!(&in(cx) let record = record);
                assert!(FinishCollectingDelazifications1(
                    cx,
                    record.handle(),
                    &mut finished
                ));
            }
        }
        jsapi::StencilRelease(finished);
    }
}

/// The script of a module record (`GetModuleScript`).
fn module_script(cx: &mut JSContext, record: *mut JSObject) -> *mut JSScript {
    rooted!(&in(cx) let record = record);
    let script = unsafe { GetModuleScript(record.handle()) };
    assert!(!script.is_null());
    script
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
    for module in [false, true] {
        let source = format!(
            "{}return 1;{}{}",
            "function f(){".repeat(240),
            "}".repeat(240),
            if module { "export const x = 42;" } else { "42" }
        );
        for step in ["encode", "abort", "finish"] {
            for pending in [true, false] {
                with_realm(|cx| unsafe {
                    let options = CompileOptionsWrapper::new(
                        cx,
                        c"https://example.com/deep.js".to_owned(),
                        1,
                    );
                    let own =
                        encode(cx, *compile_in_own_runtime(&options, &source, module)).unwrap();
                    let stencil = compile(cx, &options, &source, module);
                    let code = instantiate(cx, &options, &stencil, module);
                    if step != "encode" {
                        start_collecting(cx, code, &stencil);
                    }
                    run(cx, code);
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
                            abort_collecting(code);
                            None
                        }
                        _ => {
                            finish_collecting(cx, code);
                            None
                        }
                    };
                    default_stack_quota(cx);
                    let expected = pending.then(|| "88".to_owned());
                    assert_eq!(take_exception(cx), expected, "{step} module={module}");
                    assert_eq!(evaluate(cx, "seen").to_int32(), 0, "{step} module={module}");
                    if let Some(encoded) = encoded {
                        assert_eq!(encoded, Err(TranscodeResult::Failure), "module={module}");
                    }
                    assert_eq!(encode(cx, *stencil), Ok(own), "{step} module={module}");
                });
            }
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
    for module in [false, true] {
        let source = if module {
            "export function keep() { return globalThis; }"
        } else {
            "var keep = function keep() { return globalThis; };"
        };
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
                stencil = compile(cx, &options, source, module);
                match order {
                    "encode" => {
                        encode(cx, *stencil).unwrap();
                    }
                    "encode-on-another-thread" => {
                        encode_on_another_thread(&stencil);
                    }
                    "instantiate-encode" => {
                        instantiate(cx, &options, &stencil, module);
                        encode(cx, *stencil).unwrap();
                    }
                    "instantiate-twice" => {
                        instantiate(cx, &options, &stencil, module);
                        instantiate(cx, &options, &stencil, module);
                    }
                    "encode-instantiate" => {
                        encode(cx, *stencil).unwrap();
                        instantiate(cx, &options, &stencil, module);
                    }
                    "encode-on-another-thread-instantiate" => {
                        encode_on_another_thread(&stencil);
                        instantiate(cx, &options, &stencil, module);
                    }
                    "instantiate-encode-on-another-thread" => {
                        instantiate(cx, &options, &stencil, module);
                        encode_on_another_thread(&stencil);
                    }
                    "another-realm-first" => {
                        rooted!(&in(cx) let other = new_global(cx));
                        let mut other_realm = AutoRealm::new_from_handle(cx, other.handle());
                        instantiate(&mut other_realm, &options, &stencil, module);
                        drop(other_realm);
                        instantiate(cx, &options, &stencil, module);
                    }
                    _ => {
                        instantiate(cx, &options, &stencil, module);
                    }
                }
            }
            gc(cx);
            let kept = mozjs::quickjs::realm_count() - start;
            assert_eq!(
                kept,
                usize::from(order == "first"),
                "{order} module={module}"
            );
            drop(stencil);
            gc(cx);
            assert_eq!(
                mozjs::quickjs::realm_count(),
                start,
                "{order} module={module}"
            );
        }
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
    for module in [false, true] {
        let source = if module {
            "export const keep = 1;"
        } else {
            "var keep = 1;"
        };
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
                    stencil = compile(&mut realm, &options, source, module);
                    instantiate(&mut realm, &options, &stencil, module);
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
                    "{point} encoded={encoded} module={module}"
                );
                drop(kept);
            }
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

/// Whatever code of a script or module ends its collection, a function of it, its eval or
/// `Function` code (all of which share its [[ScriptOrModule]] record), the bytecode written, when it
/// ends and not before, is that of the code compiled for the stencil: an encoding that cannot
/// compile has the bytes of a compilation in a runtime of its own, and a stencil decoded from it
/// runs the whole script again.
#[test]
fn collections_ended_through_any_code_of_the_script_write_the_script() {
    for module in [false, true] {
        for (how, import) in [
            ("nested", "(function inner() { import('abc'); })();"),
            ("eval", "eval(\"import('abc')\");"),
            ("indirect-eval", "(0, eval)(\"import('abc')\");"),
            ("function", "new Function(\"import('abc')\")();"),
        ] {
            for finish in [false, true] {
                with_realm(|cx| unsafe {
                    let case = format!("{how} finish={finish} module={module}");
                    FINISH_IN_HOOK.set(finish);
                    jsapi::SetModuleLoadHook(
                        jsapi::JS_GetRuntime(cx.raw_cx()),
                        Some(end_collection_hook),
                    );
                    let options =
                        CompileOptionsWrapper::new(cx, c"https://example.com/h.js".to_owned(), 1);
                    let source = format!(
                        "globalThis.hits = (globalThis.hits || 0) + 1; {import}{}",
                        if module { " export {};" } else { "" }
                    );
                    let control =
                        encode(cx, *compile_in_own_runtime(&options, &source, module)).unwrap();
                    let stencil = compile(cx, &options, &source, module);
                    let code = instantiate(cx, &options, &stencil, module);
                    start_collecting(cx, code, &stencil);
                    assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
                    let ended = ENDED_IN_HOOK.get();
                    run(cx, code);
                    assert_eq!(take_exception(cx), None, "{case}");
                    assert_eq!(ENDED_IN_HOOK.get() - ended, 1, "{case}");
                    let encoded = encode_written(*stencil).unwrap();
                    assert!(encoded == control, "{case}");
                    let decoded = decode(cx, &options, &encoded).unwrap();
                    let again = instantiate(cx, &options, &decoded, module);
                    run(cx, again);
                    assert_eq!(evaluate(cx, "hits").to_int32(), 2, "{case}");
                });
            }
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
            let code = instantiate(cx, &options, &stencil, false);
            start_collecting(cx, code, &stencil);
            run(cx, code);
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

/// Arrays nested `depth` deep, in a script or a module.
fn nested(depth: usize, module: bool) -> String {
    format!(
        "{} nested = {}1{};",
        if module { "export const" } else { "var" },
        "[".repeat(depth),
        "]".repeat(depth)
    )
}

/// Compiles `source` with a native stack quota of 64 KiB, directly or (`stencil`) to a stencil
/// with the context: whether it compiled, and the error it threw.
fn compile_on_a_small_stack(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    source: &str,
    module: bool,
    stencil: bool,
) -> (bool, Option<String>) {
    let mut text = transform_str_to_source_text(source);
    let compiled = unsafe {
        JS_SetNativeStackQuota(cx, 65_536, 65_536, 65_536);
        let compiled = match (stencil, module) {
            (false, false) => !Compile1(cx, options.ptr, &mut text).is_null(),
            (false, true) => !CompileModule1(cx, options.ptr, &mut text).is_null(),
            (true, false) => {
                !Stencil::from_raw(CompileGlobalScriptToStencil(cx, options.ptr, &mut text))
                    .is_null()
            }
            (true, true) => {
                !Stencil::from_raw(CompileModuleScriptToStencil(cx, options.ptr, &mut text))
                    .is_null()
            }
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
        for module in [false, true] {
            let rejected = (0..13)
                .map(|k| 1 << k)
                .find(|&depth| {
                    !compile_on_a_small_stack(cx, &options, &nested(depth, module), module, false).0
                })
                .expect("nesting that a small stack rejects");
            for depth in [rejected / 2, rejected] {
                let source = nested(depth, module);
                let direct = compile_on_a_small_stack(cx, &options, &source, module, false);
                let staged = compile_on_a_small_stack(cx, &options, &source, module, true);
                assert_eq!(staged, direct, "{depth} module={module}");
                let expected =
                    (depth == rejected).then(|| "SyntaxError: stack overflow".to_owned());
                assert_eq!(
                    direct,
                    (expected.is_none(), expected),
                    "{depth} module={module}"
                );
            }
            compile_in_own_runtime(&options, &nested(rejected, module), module);
        }
    });
}

/// The first instantiation in its realm takes the code as it is, without reading it, so it needs
/// less stack than a read: on a small stack, it instantiates nesting that a later instantiation,
/// which reads the bytecode (written by an encoding in between), rejects.
#[test]
fn first_instantiations_need_no_stack_for_reading() {
    for module in [false, true] {
        with_realm(|cx| unsafe {
            let options = CompileOptionsWrapper::new(cx, c"https://example.com/r.js".to_owned(), 1);
            let source = format!(
                "{}return 1;{}{}",
                "function f(){".repeat(240),
                "}".repeat(240),
                if module { "export {};" } else { "" }
            );
            let stencil = compile(cx, &options, &source, module);
            let instantiated: Vec<_> = (0..2)
                .map(|i| {
                    if i == 1 {
                        encode(cx, *stencil).unwrap();
                    }
                    JS_SetNativeStackQuota(cx, 32_768, 32_768, 32_768);
                    let options = instantiate_options(&options);
                    let instantiated = if module {
                        !InstantiateModuleStencil(cx, &options, *stencil, ptr::null_mut()).is_null()
                    } else {
                        !InstantiateGlobalStencil(cx, &options, *stencil, ptr::null_mut()).is_null()
                    };
                    default_stack_quota(cx);
                    (instantiated, take_exception(cx))
                })
                .collect();
            assert_eq!(
                instantiated,
                [
                    (true, None),
                    (false, Some("InternalError: stack overflow".to_owned()))
                ],
                "module={module}"
            );
        });
    }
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

/// A case of a stencil compiled again on a thread with `SMALL_STACK`: whether it is a module,
/// whether it nests too deep for that stack (functions 1000 deep, else arrays 10 deep for "set" and
/// 60 deep otherwise), and for an encoding whether its frontend context has the quota for a quarter
/// of that stack ("set", "mid"), none ("unset"), is a null context ("null"), or a context of a
/// runtime without a quota ("context"); an instantiation's runtime has three quarters of that
/// stack, or 32 KiB ("mid").
struct DeepCase {
    module: bool,
    deep: bool,
    mode: String,
}

impl DeepCase {
    /// The cases of `modes`, each for a script and a module that fit and that nest too deep.
    fn all(modes: &[&str]) -> Vec<String> {
        let mut cases = Vec::new();
        for mode in modes {
            for module in [false, true] {
                for deep in [false, true] {
                    cases.push(format!("{module} {deep} {mode}"));
                }
            }
        }
        cases
    }

    fn parse(case: &str) -> DeepCase {
        let fields: Vec<&str> = case.split(' ').collect();
        DeepCase {
            module: fields[0] == "true",
            deep: fields[1] == "true",
            mode: fields[2].to_owned(),
        }
    }

    fn source(&self) -> String {
        let nested = if self.deep {
            format!(
                "{}return 1;{}",
                "function f(){".repeat(1000),
                "}".repeat(1000)
            )
        } else {
            let depth = if self.mode == "set" { 10 } else { 60 };
            format!("var a = {}1{};", "[".repeat(depth), "]".repeat(depth))
        };
        if self.module {
            format!("{nested}\nexport {{}};")
        } else {
            nested
        }
    }
}

/// Compiles the case's source with the context in a realm of a runtime with a large stack, and
/// calls `then` there with the stencil and the encoding of another one compiled so.
fn compiled_deep(case: &DeepCase, then: impl FnOnce(Stencil, Vec<u8>) -> String + Send) -> String {
    let source = case.source();
    let module = case.module;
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
                let stencil = compile(cx, &options, &source, module);
                let again = compile(cx, &options, &source, module);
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
        let (module, mid) = (case.module, case.mode == "mid");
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
                        let instantiated = if module {
                            !InstantiateModuleStencil(cx, &options, *stencil, ptr::null_mut())
                                .is_null()
                        } else {
                            !InstantiateGlobalStencil(cx, &options, *stencil, ptr::null_mut())
                                .is_null()
                        };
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

/// Whether a write of `code` itself works now, as the write the stencil defers would; it leaves
/// no exception.
fn writes_whole(cx: &mut JSContext, code: Code) -> bool {
    let script = match code {
        Code::Script(script) => script,
        Code::Module(record) => module_script(cx, record),
    };
    let script = qjs::JSValue::mkptr(qjs::JS_TAG_FUNCTION_BYTECODE, script as _);
    unsafe {
        let value = match code {
            Code::Script(_) => script,
            Code::Module(_) => {
                qjs::JSValue::mkptr(qjs::JS_TAG_MODULE, qjs::JS_GetScriptModule(script) as _)
            }
        };
        let realm = qjs::JS_GetScriptRealm(script);
        assert!(!realm.is_null());
        let mut len = 0;
        let flags = qjs::JS_WRITE_OBJ_BYTECODE | qjs::JS_WRITE_OBJ_NO_SOURCE_TEXT;
        let written = qjs::JS_WriteObject(realm, &mut len, value, flags as i32);
        if !written.is_null() {
            qjs::js_free(realm, written as *mut c_void);
        }
        let whole = !written.is_null() && qjs::JS_HasException(realm) == 0;
        qjs::JS_FreeValue(realm, qjs::JS_GetException(realm));
        whole
    }
}

/// Compiles, instantiates and runs a script or module in a new realm, with a name whose atom has a
/// high index (`atoms`) or a 256 KiB string, starts a collection for Abort and Finish, and makes
/// `step` with `extra` bytes of memory left. Checks that this leaves no exception and that the
/// stencil then encodes to the bytes of a compilation in a runtime of its own, and returns whether
/// a write of the code itself worked at that limit.
fn deferred_write_under_a_limit(module: bool, step: &str, atoms: bool, extra: usize) -> bool {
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
        let mut source = if atoms {
            "1;".to_owned()
        } else {
            format!("globalThis.value = '{}';", "a".repeat(1 << 18))
        };
        if module {
            source += "export {};";
        }
        let options = CompileOptionsWrapper::new(cx, name.to_owned(), 1);
        let control = encode(cx, *compile_in_own_runtime(&options, &source, module)).unwrap();
        let stencil = compile(cx, &options, &source, module);
        let code = instantiate(cx, &options, &stencil, module);
        if step != "encode" {
            start_collecting(cx, code, &stencil);
        }
        run(cx, code);
        let case = format!("{step} module={module} atoms={atoms} +{extra}");
        assert!(!JS_IsExceptionPending(cx), "{case}");
        qjs::JS_SetMemoryLimit(rt, malloc_size(rt) + extra);
        whole = writes_whole(cx, code);
        let encoded = match step {
            "encode" => Some(encode(cx, *stencil)),
            "abort" => {
                abort_collecting(code);
                None
            }
            _ => {
                finish_collecting(cx, code);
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
    for module in [false, true] {
        for step in ["encode", "abort", "finish"] {
            for atoms in [false, true] {
                let at = |extra| deferred_write_under_a_limit(module, step, atoms, extra);
                assert!(!at(0), "{step} module={module} atoms={atoms}");
                let (mut failing, mut working) = (0, 1024);
                while !at(working) {
                    failing = working;
                    working *= 2;
                    assert!(working < 1 << 26, "{step} module={module} atoms={atoms}");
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
    let mut cases = vec!["read", "start"];
    if cfg!(feature = "debugger") {
        cases.extend(["debugger", "debugger-end"]);
    }
    for module in [false, true] {
        let source = if module {
            "export function keep() { return globalThis; }"
        } else {
            "var keep = function keep() { return globalThis; };"
        };
        for &how in &cases {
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
                        let options = CompileOptionsWrapper::new(
                            cx,
                            c"https://example.com/x.js".to_owned(),
                            1,
                        );
                        let own =
                            encode(cx, *compile_in_own_runtime(&options, source, module)).unwrap();
                        #[cfg(feature = "debugger")]
                        let debugger = new_debugger_global(cx);
                        gc(cx);
                        let start = mozjs::quickjs::realm_count();
                        let mine;
                        {
                            rooted!(&in(cx) let global = new_global(cx));
                            let (local, other) = {
                                let mut realm = AutoRealm::new_from_handle(cx, global.handle());
                                mine = compile(&mut realm, &options, source, module);
                                let local = compile(&mut realm, &options, source, module);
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
                                let code = instantiate(cx, &options, met, module);
                                let hand_overs = mozjs::quickjs::stencil_hand_overs(*other);
                                assert_eq!(hand_overs, usize::from(how != "start"), "{how}");
                                start_collecting(cx, code, &other);
                                assert_eq!(mozjs::quickjs::stencil_hand_overs(*other), 1);
                                meet();
                                run(cx, code);
                                if how == "debugger-end" && index == 0 {
                                    abort_collecting(code);
                                    let script = match code {
                                        Code::Script(script) => script,
                                        Code::Module(record) => module_script(cx, record),
                                    };
                                    let script = qjs::JSValue::mkptr(
                                        qjs::JS_TAG_FUNCTION_BYTECODE,
                                        script as _,
                                    );
                                    assert!(unsafe { qjs::JS_GetScriptHostData(script) }.is_null());
                                }
                            }
                            #[cfg(feature = "debugger")]
                            if how.starts_with("debugger") {
                                evaluate_in(cx, debugger, UNDEBUG);
                            }
                        }
                        meet();
                        // Only a read in the other runtime compiled the source; else this
                        // runtime's next tidy point writes the bytecode from the code.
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
                assert_eq!(thread.join().unwrap(), 0, "module={module} {how}");
            }
        }
    }
}

/// A module whose link failed under a memory limit, which can leave it without the closure of its
/// code, still encodes whole: QuickJS writes no module without its code (patch Q89), so the
/// encoding compiles the source again and is that of a compilation in a runtime of its own.
#[test]
fn modules_whose_link_failed_under_a_memory_limit_encode_whole() {
    let source: String = (0..4000)
        .map(|i| format!("export let v{i} = {i};\n"))
        .collect();
    for extra in (0..200_000).step_by(16_384) {
        with_realm(|cx| unsafe {
            let rt = jsapi::JS_GetRuntime(cx.raw_cx()) as *mut qjs::JSRuntime;
            let options = CompileOptionsWrapper::new(cx, c"https://example.com/l.js".to_owned(), 1);
            let control = encode(cx, *compile_in_own_runtime(&options, &source, true)).unwrap();
            let stencil = compile(cx, &options, &source, true);
            let Code::Module(record) = instantiate(cx, &options, &stencil, true) else {
                unreachable!()
            };
            rooted!(&in(cx) let record = record);
            qjs::JS_RunGC(rt);
            qjs::JS_SetMemoryLimit(rt, malloc_size(rt) + extra);
            let linked = ModuleLink(cx, record.handle());
            qjs::JS_SetMemoryLimit(rt, usize::MAX);
            take_exception(cx);
            assert!(
                encode(cx, *stencil).unwrap() == control,
                "+{extra} linked={linked}"
            );
        });
    }
}

/// A module's collection ends with the module written, whether it is started and ended through
/// the module record or through its script (`GetModuleScript`), which share the module's
/// record: an encoding that cannot compile has the bytes of a compilation in a runtime of its
/// own, and the stencil and a stencil decoded from it instantiate. The module, linked and
/// evaluated, can be written itself (patch Q89).
#[test]
fn module_collections_write_the_module_through_either_handle() {
    for (start, end) in [
        ("module", "script"),
        ("script", "script"),
        ("script", "module"),
        ("module", "module"),
    ] {
        for finish in [true, false] {
            with_realm(|cx| {
                let options =
                    CompileOptionsWrapper::new(cx, c"https://example.com/m.js".to_owned(), 1);
                let source = "export const x = 42;";
                let control = encode(cx, *compile_in_own_runtime(&options, source, true)).unwrap();
                let stencil = compile(cx, &options, source, true);
                let code = instantiate(cx, &options, &stencil, true);
                let Code::Module(record) = code else {
                    unreachable!()
                };
                let script = Code::Script(module_script(cx, record));
                let handle = |which: &str| if which == "module" { code } else { script };
                start_collecting(cx, handle(start), &stencil);
                run(cx, code);
                let case = format!("{start}-{end} finish={finish}");
                assert!(writes_whole(cx, code), "{case}");
                assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
                if finish {
                    finish_collecting(cx, handle(end));
                } else {
                    abort_collecting(handle(end));
                }
                let encoded = encode_written(*stencil).unwrap();
                assert!(encoded == control, "{case}");
                instantiate(cx, &options, &stencil, true);
                let decoded = decode(cx, &options, &encoded).unwrap();
                instantiate(cx, &options, &decoded, true);
                assert_eq!(take_exception(cx), None, "{case}");
            });
        }
    }
}

thread_local! {
    /// The module stencil that `instantiate_in_hook` instantiates, and the record it gives.
    static IN_HOOK: Cell<(*mut jsapi::JS::Stencil, *mut JSObject)> =
        const { Cell::new((ptr::null_mut(), ptr::null_mut())) };
}

/// A module load hook that instantiates the module stencil of `IN_HOOK` while the referrer runs.
unsafe extern "C" fn instantiate_in_hook(
    cx: *mut jsapi::JSContext,
    _referrer: jsapi::Handle<*mut JSScript>,
    _request: jsapi::Handle<*mut JSObject>,
    _host_defined: jsapi::HandleValue,
    _payload: jsapi::HandleValue,
    _line: u32,
    _column: jsapi::ColumnNumberOneOrigin,
) -> bool {
    let (stencil, _) = IN_HOOK.get();
    let record =
        unsafe { jsapi::InstantiateModuleStencil(cx, ptr::null(), stencil, ptr::null_mut()) };
    IN_HOOK.set((stencil, record));
    true
}

/// A module stencil instantiated while another module evaluates, by the load hook of an
/// `import()` in it, takes the module compiled for it, which goes back on its realm's list of
/// modules; linked and evaluated afterwards, it runs.
#[test]
fn modules_instantiated_while_another_module_evaluates() {
    with_realm(|cx| unsafe {
        let rt = jsapi::JS_GetRuntime(cx.raw_cx());
        jsapi::SetModuleLoadHook(rt, Some(instantiate_in_hook));
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/b.js".to_owned(), 1);
        let inner = compile(cx, &options, "globalThis.b = 2; export {};", true);
        let outer_options =
            CompileOptionsWrapper::new(cx, c"https://example.com/a.js".to_owned(), 1);
        let outer = compile(cx, &outer_options, "import('c'); export {};", true);
        let reads = |cx: &mut JSContext| {
            let mut usage = std::mem::zeroed::<qjs::JSMemoryUsage>();
            qjs::JS_ComputeMemoryUsage(jsapi::JS_GetRuntime(cx.raw_cx()) as _, &mut usage);
            usage.binary_object_count
        };
        IN_HOOK.set((*inner, ptr::null_mut()));
        let code = instantiate(cx, &outer_options, &outer, true);
        let before = reads(cx);
        run(cx, code);
        let (_, record) = IN_HOOK.get();
        assert!(!record.is_null());
        assert_eq!(reads(cx), before);
        let script = qjs::JSValue::mkptr(
            qjs::JS_TAG_FUNCTION_BYTECODE,
            module_script(cx, record) as _,
        );
        let realm = qjs::JS_GetScriptRealm(script);
        let name = qjs::JS_NewAtom(realm, c"https://example.com/b.js".as_ptr());
        assert_eq!(
            qjs::JS_FindLoadedModule(realm, name),
            qjs::JS_GetScriptModule(script)
        );
        qjs::JS_FreeAtom(realm, name);
        run(cx, Code::Module(record));
        assert_eq!(evaluate(cx, "b").to_int32(), 2);
    });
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
        let Code::Script(script) = instantiate(cx, &options, stencil, false) else {
            unreachable!()
        };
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
        let another = instantiate(cx, &options, &other, false);
        let Code::Script(script) = another else {
            unreachable!()
        };
        ABORTED.set(script);
        start_collecting(cx, another, &stencil);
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
    for module in [false, true] {
        with_realm(|cx| unsafe {
            let options = CompileOptionsWrapper::new(cx, c"https://example.com/e.js".to_owned(), 1);
            rooted!(&in(cx) let exception = Int32Value(88));
            JS_SetPendingException(
                cx,
                exception.handle(),
                jsapi::ExceptionStackBehavior::Capture,
            );
            let source = if module {
                "export const x = [(`4` / 2)];"
            } else {
                "[(`4` / 2)]"
            };
            compile(cx, &options, source, module);
            assert_eq!(take_exception(cx), Some("88".to_owned()), "module={module}");
        });
    }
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
        let code = instantiate(cx, &options, &stencil, false);
        start_collecting(cx, code, &stencil);
        assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
        abort_collecting(code);
        assert_eq!(
            encode_written(*stencil).unwrap(),
            encode(cx, *compile_in_own_runtime(&options, source, false)).unwrap()
        );
    });
}
