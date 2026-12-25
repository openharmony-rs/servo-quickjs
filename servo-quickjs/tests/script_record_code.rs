//! The [[ScriptOrModule]] record of a script knows the script's top-level code (Q93): a function
//! of the script, and eval and `Function` code it made, which share the record, give that code,
//! and once the top-level code is freed, they give undefined.

use std::cell::Cell;
use std::ffi::{c_int, c_void, CStr};

use servo_quickjs::*;

thread_local! {
    /// The script's top-level code.
    static TOP: Cell<*mut c_void> = const { Cell::new(std::ptr::null_mut()) };
}

/// `recordCode()`: what the record of the innermost running code gives, "top" for the script's
/// top-level code.
unsafe extern "C" fn record_code(
    ctx: *mut JSContext,
    _this: JSValue,
    _argc: c_int,
    _argv: *mut JSValue,
) -> JSValue {
    unsafe {
        let code = JS_GetActiveScript(ctx);
        let record_code = JS_GetScriptRecordCode(code);
        let answer = match record_code.tag() {
            JS_TAG_UNDEFINED => c"undefined",
            JS_TAG_FUNCTION_BYTECODE if record_code.ptr() == TOP.get() => c"top",
            _ => c"other",
        };
        JS_FreeValue(ctx, code);
        JS_NewAtomString(ctx, answer.as_ptr())
    }
}

unsafe fn eval(ctx: *mut JSContext, source: &CStr, flags: u32) -> JSValue {
    unsafe {
        let v = JS_Eval(
            ctx,
            source.as_ptr(),
            source.to_bytes().len(),
            c"record.js".as_ptr(),
            flags as c_int,
        );
        assert_ne!(v.tag(), JS_TAG_EXCEPTION);
        v
    }
}

unsafe fn string(ctx: *mut JSContext, v: JSValue) -> String {
    unsafe {
        let s = JS_ToCString(ctx, v);
        let out = CStr::from_ptr(s).to_string_lossy().into_owned();
        JS_FreeCString(ctx, s);
        JS_FreeValue(ctx, v);
        out
    }
}

#[test]
fn records_give_the_scripts_top_level_code() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let global = JS_GetGlobalObject(ctx);
        let f = JS_NewCFunction2(
            ctx,
            Some(record_code),
            c"recordCode".as_ptr(),
            0,
            JS_CFUNC_generic,
            0,
        );
        JS_SetPropertyStr(ctx, global, c"recordCode".as_ptr(), f);
        JS_FreeValue(ctx, global);

        let code = eval(
            ctx,
            c"globalThis.later = () => recordCode();\n\
              [recordCode(), (function () { return (() => recordCode())(); })(),\n\
               eval('recordCode()'), (0, eval)('recordCode()'),\n\
               Function('return recordCode()')()].join()",
            JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY,
        );
        assert_eq!(code.tag(), JS_TAG_FUNCTION_BYTECODE);
        assert_eq!(JS_GetScriptRecordCode(code).ptr(), code.ptr());
        TOP.set(code.ptr());
        // Running the code frees it.
        let ran = JS_EvalFunction(ctx, code);
        assert_eq!(string(ctx, ran), "top,top,top,top,top");
        let later = eval(ctx, c"later()", JS_EVAL_TYPE_GLOBAL);
        assert_eq!(string(ctx, later), "undefined");

        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
