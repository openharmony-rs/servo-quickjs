//! The bit operators on numbers (Q80) give the same results as the generic conversion.

use std::ffi::{c_int, CStr, CString};

use servo_quickjs::*;

const SOURCE: &str = include_str!("bit_ops.js");

#[test]
fn bit_ops() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let src = CString::new(SOURCE).unwrap();
        let mut v = JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"bit_ops.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        if v.tag() == JS_TAG_EXCEPTION {
            v = JS_GetException(ctx);
        }
        let s = JS_ToCString(ctx, v);
        let out = CStr::from_ptr(s).to_string_lossy().into_owned();
        JS_FreeCString(ctx, s);
        JS_FreeValue(ctx, v);
        assert_eq!(out, "ok");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
