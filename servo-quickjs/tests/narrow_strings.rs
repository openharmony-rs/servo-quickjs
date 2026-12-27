//! A string whose characters all fit in a byte is written as an 8-bit string (Q95), also when it
//! is stored with 16-bit characters, as `RegExp.escape` makes it: the bytes do not depend on how
//! the string was made, as an atom of function bytecode or as a value, and read back equal.

use std::ffi::{c_int, CStr};

use servo_quickjs::*;

/// `\u2028`: six characters that fit in a byte, which `RegExp.escape` makes 16-bit ones.
const WIDE: &CStr = c"globalThis[RegExp.escape('\u{2028}')] = 17; RegExp.escape('\u{2028}')";
const NARROW: &CStr = c"'\\\\u2028'";
const SCRIPT: &CStr = c"globalThis['\\\\u2028']";

unsafe fn eval(ctx: *mut JSContext, source: &CStr, flags: u32) -> JSValue {
    unsafe {
        let v = JS_Eval(
            ctx,
            source.as_ptr(),
            source.to_bytes().len(),
            c"narrow.js".as_ptr(),
            flags as c_int,
        );
        assert_ne!(v.tag(), JS_TAG_EXCEPTION);
        v
    }
}

/// Whether `v`, a string, has 16-bit characters.
unsafe fn is_wide(v: JSValue) -> bool {
    let (mut data, mut wide) = (std::ptr::null(), 0);
    unsafe { JS_GetStringData(v, &mut data, &mut wide) };
    wide != 0
}

unsafe fn write(ctx: *mut JSContext, v: JSValue, flags: u32) -> Vec<u8> {
    unsafe {
        let mut size = 0;
        let buf = JS_WriteObject(ctx, &mut size, v, flags as c_int);
        assert!(!buf.is_null());
        let bytes = std::slice::from_raw_parts(buf, size).to_vec();
        js_free(ctx, buf as *mut _);
        bytes
    }
}

/// The bytes of `v`, which it frees, written as a value or (`flags`) as bytecode.
unsafe fn written(ctx: *mut JSContext, v: JSValue, flags: u32) -> Vec<u8> {
    unsafe {
        let bytes = write(ctx, v, flags);
        JS_FreeValue(ctx, v);
        bytes
    }
}

unsafe fn with_context<T>(f: impl FnOnce(*mut JSContext) -> T) -> T {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let result = f(ctx);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        result
    }
}

#[test]
fn strings_that_fit_in_a_byte_are_written_narrow() {
    const COMPILE: u32 = JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY;
    unsafe {
        let (narrow_value, narrow_code) = with_context(|ctx| {
            let narrow = eval(ctx, NARROW, JS_EVAL_TYPE_GLOBAL);
            assert!(!is_wide(narrow));
            let value = written(ctx, narrow, 0);
            let code = written(ctx, eval(ctx, SCRIPT, COMPILE), JS_WRITE_OBJ_BYTECODE);
            (value, code)
        });
        with_context(|ctx| {
            // The property key, an atom, has the 16-bit characters too, and the script's name is
            // that atom.
            let wide = eval(ctx, WIDE, JS_EVAL_TYPE_GLOBAL);
            assert!(is_wide(wide));
            let key = JS_ValueToAtom(ctx, wide);
            let name = JS_AtomToString(ctx, key);
            assert!(is_wide(name));
            JS_FreeValue(ctx, name);
            JS_FreeAtom(ctx, key);
            assert_eq!(write(ctx, wide, 0), narrow_value);
            let read = JS_ReadObject(ctx, narrow_value.as_ptr(), narrow_value.len(), 0);
            assert!(!is_wide(read));
            assert_eq!(JS_StrictEq(ctx, read, wide), 1);
            JS_FreeValue(ctx, read);
            JS_FreeValue(ctx, wide);

            let code = written(ctx, eval(ctx, SCRIPT, COMPILE), JS_WRITE_OBJ_BYTECODE);
            assert_eq!(code, narrow_code);
            let read = JS_ReadObject(
                ctx,
                code.as_ptr(),
                code.len(),
                JS_READ_OBJ_BYTECODE as c_int,
            );
            assert_ne!(read.tag(), JS_TAG_EXCEPTION);
            let result = JS_EvalFunction(ctx, read);
            let mut value = 0;
            assert_eq!(JS_ToInt32(ctx, &mut value, result), 0);
            assert_eq!(value, 17);
            JS_FreeValue(ctx, result);
        });
    }
}
