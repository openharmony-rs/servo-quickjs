//! A runtime tells and takes its native stack limit as an address (Q94): `JS_SetMaxStackSize` puts
//! it the size below the stack top, `JS_SetStackLimit` sets it, and 0 is no limit.

use std::ffi::{c_int, CStr};

use servo_quickjs::*;

/// `1 + 1` evaluated under `limit`, as its string, or the string of what it threw.
unsafe fn eval_under(ctx: *mut JSContext, limit: usize) -> String {
    unsafe {
        let rt = JS_GetRuntime(ctx);
        let before = JS_GetStackLimit(rt);
        JS_SetStackLimit(rt, limit);
        let mut v = JS_Eval(
            ctx,
            c"1 + 1".as_ptr(),
            5,
            c"limit.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        JS_SetStackLimit(rt, before);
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
fn stack_limits_are_addresses() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        JS_SetMaxStackSize(rt, 1 << 20);
        let wide = JS_GetStackLimit(rt);
        assert_ne!(wide, 0);
        JS_SetMaxStackSize(rt, 65_536);
        assert_eq!(JS_GetStackLimit(rt), wide + (1 << 20) - 65_536);
        JS_SetMaxStackSize(rt, 0);
        assert_eq!(JS_GetStackLimit(rt), 0);
        JS_SetStackLimit(rt, wide);
        assert_eq!(JS_GetStackLimit(rt), wide);
        assert_eq!(eval_under(ctx, wide), "2");
        assert_eq!(eval_under(ctx, usize::MAX), "SyntaxError: stack overflow");
        assert_eq!(eval_under(ctx, 0), "2");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
