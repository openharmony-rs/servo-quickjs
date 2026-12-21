//! Method calls of charCodeAt (Q79): the same results as other method calls for every kind of
//! receiver, argument and property value, also after the bytecode is written and read again, and
//! the same interrupt polls, native-call hook calls and calls for debuggers.

use std::ffi::{c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};

use servo_quickjs::*;

const SOURCE: &str = include_str!("char_code_at.js");

unsafe fn eval(ctx: *mut JSContext, src: &str, flags: u32) -> JSValue {
    let src = CString::new(src).unwrap();
    unsafe {
        JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"char_code_at.js".as_ptr(),
            (JS_EVAL_TYPE_GLOBAL | flags) as c_int,
        )
    }
}

/// The string of `v`, or of the pending exception if `v` is one; frees `v`.
unsafe fn result(ctx: *mut JSContext, v: JSValue) -> String {
    unsafe {
        let v = if v.tag() == JS_TAG_EXCEPTION {
            JS_GetException(ctx)
        } else {
            v
        };
        let s = JS_ToCString(ctx, v);
        let out = CStr::from_ptr(s).to_string_lossy().into_owned();
        JS_FreeCString(ctx, s);
        JS_FreeValue(ctx, v);
        out
    }
}

#[test]
fn char_code_at() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        assert_eq!(result(ctx, eval(ctx, SOURCE, 0)), "ok");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

#[test]
fn char_code_at_bytecode_round_trip() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let func = eval(ctx, SOURCE, JS_EVAL_FLAG_COMPILE_ONLY);
        assert_ne!(func.tag(), JS_TAG_EXCEPTION);
        let mut size = 0;
        let buf = JS_WriteObject(ctx, &mut size, func, JS_WRITE_OBJ_BYTECODE as c_int);
        assert!(!buf.is_null());
        JS_FreeValue(ctx, func);
        // read into a fresh runtime, where the atoms get other numbers
        let rt2 = JS_NewRuntime();
        let ctx2 = JS_NewContext(rt2);
        let read = JS_ReadObject(ctx2, buf, size, JS_READ_OBJ_BYTECODE as c_int);
        assert_ne!(read.tag(), JS_TAG_EXCEPTION);
        assert_eq!(result(ctx2, JS_EvalFunction(ctx2, read)), "ok");
        js_free(ctx, buf as *mut _);
        JS_FreeContext(ctx2);
        JS_FreeRuntime(rt2);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

static INTERRUPT_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Interrupts at its second call (the first comes at the first poll).
unsafe extern "C" fn interrupt_second(_rt: *mut JSRuntime, _opaque: *mut c_void) -> c_int {
    (INTERRUPT_CALLS.fetch_add(1, Ordering::SeqCst) == 1) as c_int
}

/// The statements that run before the interrupt handler stops 30000 of them, each `c++; call;`,
/// without a loop.
fn statements_before_interrupt(call: &str) -> u32 {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        INTERRUPT_CALLS.store(0, Ordering::SeqCst);
        JS_SetInterruptHandler(rt, Some(interrupt_second), std::ptr::null_mut());
        let src = format!(
            "var c = 0, s = 'abc', o = new String('abc'); (0, eval)('c++; {call};\\n'.repeat(30000));"
        );
        let v = eval(ctx, &src, 0);
        assert_eq!(v.tag(), JS_TAG_EXCEPTION);
        assert_eq!(result(ctx, v), "InternalError: interrupted");
        let run = result(ctx, eval(ctx, "c", 0)).parse().unwrap();
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        run
    }
}

#[test]
fn char_code_at_polls_interrupts() {
    // each call polls once, as a call of another native function does
    let run = statements_before_interrupt("s.charCodeAt(1)");
    assert!(run > 0 && run < 30000, "{run} statements run");
    assert_eq!(run, statements_before_interrupt("s.codePointAt(1)"));
    assert_eq!(
        statements_before_interrupt("o.charCodeAt(1)"),
        statements_before_interrupt("o.codePointAt(1)")
    );
}

#[cfg(feature = "debugger")]
static NATIVE_CALLS: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "debugger")]
unsafe extern "C" fn count_native_calls(
    _ctx: *mut JSContext,
    _func: JSValue,
    _opaque: *mut c_void,
) -> c_int {
    NATIVE_CALLS.fetch_add(1, Ordering::SeqCst);
    0
}

#[cfg(feature = "debugger")]
unsafe extern "C" fn fail_native_calls(
    ctx: *mut JSContext,
    _func: JSValue,
    _opaque: *mut c_void,
) -> c_int {
    unsafe { JS_ThrowRangeError(ctx, c"hook".as_ptr()) };
    -1
}

#[cfg(feature = "debugger")]
#[test]
fn char_code_at_native_call_hook() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        JS_SetNativeCallHook(rt, Some(count_native_calls), std::ptr::null_mut());
        let src = "let s = 'abc', n = 0; for (let i = 0; i < 100; i++) n += s.charCodeAt(i % 3); n";
        assert_eq!(result(ctx, eval(ctx, src, 0)), "9799");
        assert_eq!(NATIVE_CALLS.load(Ordering::SeqCst), 100);
        JS_SetNativeCallHook(rt, Some(fail_native_calls), std::ptr::null_mut());
        let v = eval(ctx, "'abc'.charCodeAt(1)", 0);
        // converting the error to a string calls a native function too
        JS_SetNativeCallHook(rt, None, std::ptr::null_mut());
        assert_eq!(result(ctx, v), "RangeError: hook");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// The calls a debugger finds in the code of the function `src` evaluates to: the kind and number
/// of arguments of each.
#[cfg(feature = "debugger")]
unsafe fn script_calls(ctx: *mut JSContext, src: &str) -> Vec<(JSCallKind, c_int)> {
    unsafe {
        let func = eval(ctx, src, 0);
        let script = JS_GetFunctionScript(func);
        let mut info = std::mem::MaybeUninit::<JSScriptInfo>::zeroed();
        assert_eq!(JS_GetScriptInfo(script, info.as_mut_ptr()), 0);
        let mut calls = Vec::new();
        for pc in 0..info.assume_init().byte_code_len {
            let mut argc = 0;
            let kind = JS_GetScriptCall(JS_GetRuntime(ctx), script, pc, &mut argc);
            if kind != JS_CALL_NONE {
                calls.push((kind, argc));
            }
        }
        JS_FreeValue(ctx, func);
        calls
    }
}

#[cfg(feature = "debugger")]
#[test]
fn char_code_at_calls_for_debuggers() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        // a method call with one argument, as that of another method
        let calls = script_calls(
            ctx,
            "(function (s) { const c = s.charCodeAt(1); return c; })",
        );
        assert_eq!(calls, [(JS_CALL_METHOD, 1)]);
        let other = script_calls(
            ctx,
            "(function (s) { const c = s.codePointAt(1); return c; })",
        );
        assert_eq!(calls, other);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
