//! Functions keep ranges of one copy of their script's text (Q81), the part from the first
//! function to the end of the last one: `toString` gives each one's source, also after the
//! bytecode is written with the text and read, or written without it, read, and given the text
//! back.

use std::ffi::{c_int, CStr, CString};

use servo_quickjs::*;

const SOURCE: &str = include_str!("function_source.js");

unsafe fn compile(ctx: *mut JSContext, src: &CStr) -> JSValue {
    unsafe {
        JS_Eval(
            ctx,
            src.as_ptr(),
            src.to_bytes().len(),
            c"function_source.js".as_ptr(),
            (JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY) as c_int,
        )
    }
}

/// Runs `code` (a script's code, which it frees) and returns its completion value as a string.
unsafe fn run(ctx: *mut JSContext, code: JSValue) -> String {
    unsafe {
        let mut v = JS_EvalFunction(ctx, code);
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

unsafe fn write(ctx: *mut JSContext, code: JSValue, flags: u32) -> Vec<u8> {
    unsafe {
        let mut size = 0;
        let buf = JS_WriteObject(
            ctx,
            &mut size,
            code,
            (JS_WRITE_OBJ_BYTECODE | flags) as c_int,
        );
        assert!(!buf.is_null());
        let bytes = std::slice::from_raw_parts(buf, size).to_vec();
        js_free(ctx, buf as *mut _);
        bytes
    }
}

unsafe fn read(ctx: *mut JSContext, bytes: &[u8]) -> JSValue {
    unsafe {
        let code = JS_ReadScript(ctx, bytes.as_ptr(), bytes.len(), 0);
        assert_ne!(code.tag(), JS_TAG_EXCEPTION);
        code
    }
}

/// Runs `f` with a fresh context of `rt`, as the script declares global constants.
unsafe fn with_context<T>(rt: *mut JSRuntime, f: impl FnOnce(*mut JSContext) -> T) -> T {
    unsafe {
        let ctx = JS_NewContext(rt);
        let result = f(ctx);
        JS_FreeContext(ctx);
        result
    }
}

/// Takes the pending exception of `ctx`, which there must be.
unsafe fn take_exception(ctx: *mut JSContext) {
    unsafe {
        assert_ne!(JS_HasException(ctx), 0);
        JS_FreeValue(ctx, JS_GetException(ctx));
    }
}

#[test]
fn function_source() {
    // From the first function to the end of the last one, `check`.
    let first = SOURCE.find("function plain").unwrap();
    let last = SOURCE.rfind("}\ncheck();").unwrap() + 1;
    unsafe {
        let rt = JS_NewRuntime();
        // As compiled at line 1001, padded the way the shim pads.
        for padding in [0, 1000] {
            let input = format!("{}{SOURCE}", "\n".repeat(padding));
            let src = CString::new(input.as_str()).unwrap();
            with_context(rt, |ctx| assert_eq!(run(ctx, compile(ctx, &src)), "ok"));
            let with_text = with_context(rt, |ctx| {
                let code = compile(ctx, &src);
                let bytes = write(ctx, code, 0);
                JS_FreeValue(ctx, code);
                bytes
            });
            let without = with_context(rt, |ctx| {
                let code = compile(ctx, &src);
                let bytes = write(ctx, code, JS_WRITE_OBJ_NO_SOURCE_TEXT);
                JS_FreeValue(ctx, code);
                bytes
            });
            assert_eq!(with_text.len() - without.len(), last - first);
            let body = b"Function.prototype.toString.call(f)";
            assert!(with_text.windows(body.len()).any(|w| w == body));
            assert!(!without.windows(body.len()).any(|w| w == body));

            with_context(rt, |ctx| assert_eq!(run(ctx, read(ctx, &with_text)), "ok"));
            // functions without source until the text is given back
            with_context(rt, |ctx| {
                assert!(run(ctx, read(ctx, &without)).contains("[native code]"))
            });
            with_context(rt, |ctx| {
                let code = read(ctx, &without);
                assert_eq!(
                    JS_SetScriptSourceText(ctx, code, c"too short".as_ptr(), 9),
                    -1
                );
                take_exception(ctx);
                assert_eq!(
                    JS_SetScriptSourceText(ctx, code, src.as_ptr(), SOURCE.len()),
                    if padding == 0 { 0 } else { -1 }
                );
                if padding != 0 {
                    take_exception(ctx);
                }
                assert_eq!(
                    JS_SetScriptSourceText(ctx, code, src.as_ptr(), input.len()),
                    0
                );
                assert_eq!(JS_HasException(ctx), 0);
                assert_eq!(run(ctx, code), "ok");
            });
        }
        with_context(rt, |ctx| {
            assert_eq!(
                JS_SetScriptSourceText(ctx, JS_UNDEFINED, c"".as_ptr(), 0),
                -1
            );
            take_exception(ctx);
        });
        JS_FreeRuntime(rt);
    }
}
