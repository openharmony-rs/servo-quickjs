//! Calls inlined at compile time (Q85) behave as the calls do, with and without inlining, also
//! in random programs, and no call is inlined while a debugger is active.

use std::ffi::{c_int, CStr, CString};

use servo_quickjs::*;

const SOURCE: &str = include_str!("inline_calls.js");
const RANDOM: &str = include_str!("inline_random.js");

/// A direct eval anywhere in a script keeps its calls as they are: it may assign any binding.
const DIRECT_EVAL: &str = r#"
(function () {
  "use strict";
  function f(a) { return a + 1; }
  function mix(a, b) { return a + b; }
  const before = f(1);
  eval("f = function (a) { return a + 2; }");
  let framed;
  try { mix(1n, 1); } catch (e) { framed = e.stack.includes("at mix"); }
  return before + "," + f(1) + "," + framed;
})()
"#;

/// An inlinable call that throws, and whether its function has a frame in the stack.
const FRAME_PROBE: &str = r#"
(function () {
  function mix(a, b) { return a + b; }
  try { mix(1n, 1); } catch (e) { return e.stack.includes("at mix") ? "framed" : "inlined"; }
})()
"#;

unsafe extern "C" fn gc(
    ctx: *mut JSContext,
    _this: JSValue,
    _argc: c_int,
    _argv: *mut JSValue,
) -> JSValue {
    unsafe { JS_RunGC(JS_GetRuntime(ctx)) };
    JS_UNDEFINED
}

/// A runtime with inlining on or off, and a context with a global `gc()`.
unsafe fn new_runtime(inlining: bool) -> (*mut JSRuntime, *mut JSContext) {
    unsafe {
        let rt = JS_NewRuntime();
        JS_SetCallInlining(rt, inlining as c_int);
        let ctx = JS_NewContext(rt);
        let global = JS_GetGlobalObject(ctx);
        let f = JS_NewCFunction2(ctx, Some(gc), c"gc".as_ptr(), 0, JS_CFUNC_generic, 0);
        JS_SetPropertyStr(ctx, global, c"gc".as_ptr(), f);
        JS_FreeValue(ctx, global);
        (rt, ctx)
    }
}

unsafe fn free_runtime(rt: *mut JSRuntime, ctx: *mut JSContext) {
    unsafe {
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// The string of the script's value after its jobs ran, or of the exception it threw.
unsafe fn run(ctx: *mut JSContext, src: &str) -> String {
    let src = CString::new(src).unwrap();
    unsafe {
        let mut v = JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"inline_calls.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        let mut job_ctx = std::ptr::null_mut();
        loop {
            let r = JS_ExecutePendingJob(JS_GetRuntime(ctx), &mut job_ctx);
            if r <= 0 {
                if r < 0 {
                    JS_FreeValue(ctx, v);
                    v = JS_EXCEPTION;
                }
                break;
            }
        }
        if v.tag() == JS_TAG_EXCEPTION {
            v = JS_GetException(ctx);
        }
        let s = JS_ToCString(ctx, v);
        let out = CStr::from_ptr(s).to_string_lossy().into_owned();
        JS_FreeCString(ctx, s);
        JS_FreeValue(ctx, v);
        out
    }
}

#[test]
fn inline_calls() {
    for inlining in [true, false] {
        unsafe {
            let (rt, ctx) = new_runtime(inlining);
            run(ctx, &format!("var INLINED = {inlining};"));
            assert_eq!(run(ctx, SOURCE), "ok", "inlining {inlining}");
            assert_eq!(
                run(ctx, "lateFailures.join('; ')"),
                "",
                "inlining {inlining}"
            );
            free_runtime(rt, ctx);
        }
    }
}

#[test]
fn inline_calls_off_by_default() {
    unsafe {
        let rt = JS_NewRuntime();
        assert_eq!(JS_GetCallInlining(rt), 0);
        let ctx = JS_NewContext(rt);
        assert_eq!(run(ctx, FRAME_PROBE), "framed");
        free_runtime(rt, ctx);
    }
}

#[test]
fn inline_calls_direct_eval() {
    unsafe {
        let (rt, ctx) = new_runtime(true);
        assert_eq!(run(ctx, DIRECT_EVAL), "2,3,true");
        assert_eq!(run(ctx, FRAME_PROBE), "inlined");
        free_runtime(rt, ctx);
    }
}

#[test]
fn inline_calls_random() {
    unsafe {
        let (rt_gen, ctx_gen) = new_runtime(true);
        let (rt_on, ctx_on) = new_runtime(true);
        let (rt_off, ctx_off) = new_runtime(false);
        for seed in 1..=300 {
            let program = run(ctx_gen, &format!("({RANDOM})({seed})"));
            let on = run(ctx_on, &program);
            let off = run(ctx_off, &program);
            let (framed_on, on) = on
                .split_once('|')
                .unwrap_or_else(|| panic!("seed {seed}: {on}"));
            let (framed_off, off) = off
                .split_once('|')
                .unwrap_or_else(|| panic!("seed {seed}: {off}"));
            assert_eq!((framed_on, framed_off), ("false", "true"), "seed {seed}");
            assert_eq!(on, off, "seed {seed}:\n{program}");
        }
        free_runtime(rt_gen, ctx_gen);
        free_runtime(rt_on, ctx_on);
        free_runtime(rt_off, ctx_off);
    }
}

#[cfg(feature = "debugger")]
#[test]
fn inline_calls_debugger() {
    unsafe {
        let (rt, ctx) = new_runtime(true);
        JS_SetDebuggerPositions(rt, 1);
        assert_eq!(run(ctx, FRAME_PROBE), "framed");
        JS_SetDebuggerPositions(rt, 0);
        assert_eq!(run(ctx, FRAME_PROBE), "inlined");
        free_runtime(rt, ctx);
    }
}

#[cfg(feature = "debugger")]
unsafe extern "C" fn frame_exit_hook(
    _ctx: *mut JSContext,
    _kind: JSFrameExitKind,
    _value: JSValue,
    _opaque: *mut std::ffi::c_void,
) -> c_int {
    0
}

#[cfg(feature = "debugger")]
unsafe extern "C" fn native_call_hook(
    _ctx: *mut JSContext,
    _func: JSValue,
    _opaque: *mut std::ffi::c_void,
) -> c_int {
    0
}

/// A debugger that only watches frame exits, or only native calls, also keeps calls as they are.
#[cfg(feature = "debugger")]
#[test]
fn inline_calls_debugger_hooks() {
    unsafe {
        let (rt, ctx) = new_runtime(true);
        JS_SetFrameHooks(rt, None, Some(frame_exit_hook), std::ptr::null_mut());
        assert_eq!(run(ctx, FRAME_PROBE), "framed");
        JS_SetFrameHooks(rt, None, None, std::ptr::null_mut());
        JS_SetNativeCallHook(rt, Some(native_call_hook), std::ptr::null_mut());
        assert_eq!(run(ctx, FRAME_PROBE), "framed");
        JS_SetNativeCallHook(rt, None, std::ptr::null_mut());
        assert_eq!(run(ctx, FRAME_PROBE), "inlined");
        free_runtime(rt, ctx);
    }
}
