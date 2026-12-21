//! Fused case tests of switch statements (Q75): strict equality against int and string
//! constants for every kind of value, also after the bytecode is written and read again.

use std::ffi::{c_int, CStr, CString};

use servo_quickjs::*;

const SOURCE: &str = include_str!("switch_cases.js");

unsafe fn eval(ctx: *mut JSContext, src: &str, flags: u32) -> JSValue {
    let src = CString::new(src).unwrap();
    unsafe {
        JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"switch_cases.js".as_ptr(),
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
fn switch_cases() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        assert_eq!(result(ctx, eval(ctx, SOURCE, 0)), "ok");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

#[test]
fn switch_cases_bytecode_round_trip() {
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
