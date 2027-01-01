//! A regexp search that skips to the positions of the pattern's first character (Q97): the same
//! matches as the search loop for every form of pattern, and an interrupt poll once per failed
//! attempt.

use std::ffi::{c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};

use servo_quickjs::*;

const SOURCE: &str = include_str!("regexp_first_char.js");

unsafe fn eval(ctx: *mut JSContext, src: &str) -> JSValue {
    let src = CString::new(src).unwrap();
    unsafe {
        JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"regexp_first_char.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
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
fn regexp_first_char() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        assert_eq!(result(ctx, eval(ctx, SOURCE)), "ok");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// Counts its calls, and interrupts if `interrupt` points to `true`.
unsafe extern "C" fn count_interrupts(_rt: *mut JSRuntime, interrupt: *mut c_void) -> c_int {
    INTERRUPT_CALLS.fetch_add(1, Ordering::SeqCst);
    unsafe { *(interrupt as *const bool) as c_int }
}

static INTERRUPT_CALLS: AtomicUsize = AtomicUsize::new(0);

/// The calls of the interrupt handler while `src` runs, and its result.
fn interrupts(src: &str, mut interrupt: bool) -> (usize, String) {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let text = eval(ctx, "var a = 'a'.repeat(1e6), x = 'x'.repeat(1e6);");
        JS_FreeValue(ctx, text);
        INTERRUPT_CALLS.store(0, Ordering::SeqCst);
        let interrupt = &mut interrupt as *mut bool as *mut c_void;
        JS_SetInterruptHandler(rt, Some(count_interrupts), interrupt);
        let out = result(ctx, eval(ctx, src));
        let calls = INTERRUPT_CALLS.load(Ordering::SeqCst);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        (calls, out)
    }
}

#[test]
fn regexp_first_char_polls() {
    // the search loop polls twice per position, the handler is called every 10000 polls
    let (loop_calls, out) = interrupts("/[a]b/.test(x)", false);
    assert_eq!(out, "false");
    assert!(loop_calls >= 150, "{loop_calls} calls");
    // skipping to the first character polls nothing where that character is not (which shows
    // that the skip is taken) ...
    let (skip_calls, out) = interrupts("/ab/.test(x)", false);
    assert_eq!(out, "false");
    assert!(skip_calls <= 1, "{skip_calls} calls");
    // ... and once for each position it tries: 1e6 polls
    let (tries_calls, out) = interrupts("/ab/.test(a)", false);
    assert_eq!(out, "false");
    assert!((95..=105).contains(&tries_calls), "{tries_calls} calls");
    let (_, out) = interrupts("/ab/.test(a)", true);
    assert_eq!(out, "InternalError: interrupted");
    // an interrupt inside an attempt ends the search too
    let (_, out) = interrupts("/a.{0,50}x/.test(a)", true);
    assert_eq!(out, "InternalError: interrupted");
}
