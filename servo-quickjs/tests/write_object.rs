//! A write of bytecode is all or nothing (Q90): under a memory limit, `JS_WriteObject` gives the
//! bytes it gives without one, or nothing and an exception, never what it wrote around the parts
//! it could not allocate.

use std::ffi::{c_int, c_void, CStr, CString};

use servo_quickjs::*;

/// Compiles `source` as a global script or a module named `name`.
unsafe fn compile(ctx: *mut JSContext, name: &CStr, source: &str, module: bool) -> JSValue {
    let source = CString::new(source).unwrap();
    let kind = if module {
        JS_EVAL_TYPE_MODULE
    } else {
        JS_EVAL_TYPE_GLOBAL
    };
    unsafe {
        let code = JS_Eval(
            ctx,
            source.as_ptr(),
            source.as_bytes().len(),
            name.as_ptr(),
            (kind | JS_EVAL_FLAG_COMPILE_ONLY) as c_int,
        );
        assert_ne!(code.tag(), JS_TAG_EXCEPTION);
        code
    }
}

unsafe fn write(ctx: *mut JSContext, code: JSValue) -> Option<Vec<u8>> {
    unsafe {
        let mut size = 0;
        let buf = JS_WriteObject(ctx, &mut size, code, JS_WRITE_OBJ_BYTECODE as c_int);
        if buf.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(buf, size).to_vec();
        js_free(ctx, buf as *mut c_void);
        Some(bytes)
    }
}

unsafe fn malloc_size(rt: *mut JSRuntime) -> usize {
    unsafe {
        let mut usage = std::mem::zeroed::<JSMemoryUsage>();
        JS_ComputeMemoryUsage(rt, &mut usage);
        usage.malloc_size as usize
    }
}

/// Writes `code` with `extra` bytes of memory left, and checks that it gives `expected` and no
/// exception, or nothing and an exception. Returns whether it gave the bytes.
unsafe fn write_with_limit(
    rt: *mut JSRuntime,
    ctx: *mut JSContext,
    code: JSValue,
    extra: usize,
    expected: &[u8],
    case: &str,
) -> bool {
    unsafe {
        JS_SetMemoryLimit(rt, malloc_size(rt) + extra);
        let written = write(ctx, code);
        JS_SetMemoryLimit(rt, usize::MAX);
        let pending = JS_HasException(ctx) != 0;
        JS_FreeValue(ctx, JS_GetException(ctx));
        match written {
            Some(bytes) => {
                assert_eq!(bytes.len(), expected.len(), "{case} +{extra}");
                assert!(bytes == expected, "{case} +{extra}");
                assert!(!pending, "{case} +{extra}: exception after a whole write");
                true
            }
            None => {
                assert!(
                    pending,
                    "{case} +{extra}: no exception after a failed write"
                );
                false
            }
        }
    }
}

#[test]
fn writes_under_a_memory_limit_are_whole_or_fail() {
    let big = format!("globalThis.value = '{}';", "a".repeat(1 << 20));
    let cases = [
        ("string", c"string.js", big.as_str(), false),
        ("atoms", c"word49999", "1;", false),
        ("string module", c"string.mjs", big.as_str(), true),
        ("atoms module", c"word49999", "export const x = 1;", true),
    ];
    for (case, name, source, module) in cases {
        unsafe {
            let rt = JS_NewRuntime();
            let ctx = JS_NewContext(rt);
            if case.starts_with("atoms") {
                let made = c"globalThis.a = {}; for (let i = 0; i < 50000; i++) a['word' + i] = i;";
                let v = JS_Eval(
                    ctx,
                    made.as_ptr(),
                    made.to_bytes().len(),
                    c"atoms.js".as_ptr(),
                    JS_EVAL_TYPE_GLOBAL as c_int,
                );
                assert_ne!(v.tag(), JS_TAG_EXCEPTION);
                JS_FreeValue(ctx, v);
            }
            let code = compile(ctx, name, source, module);
            let expected = write(ctx, code).expect("write without a limit");
            assert!(!write_with_limit(rt, ctx, code, 0, &expected, case));
            let mut failing = 0;
            let mut extra = 1024;
            while !write_with_limit(rt, ctx, code, extra, &expected, case) {
                failing = extra;
                extra *= 2;
                assert!(extra < 1 << 26, "{case}: no write under 64 MiB");
            }
            let mut succeeding = extra;
            while succeeding - failing > 1 {
                let middle = failing + (succeeding - failing) / 2;
                if write_with_limit(rt, ctx, code, middle, &expected, case) {
                    succeeding = middle;
                } else {
                    failing = middle;
                }
            }
            JS_FreeValue(ctx, code);
            JS_FreeContext(ctx);
            JS_FreeRuntime(rt);
        }
    }
}
