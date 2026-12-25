//! Local names of module exports in bytecode (Q88): two star exports of one name are ambiguous
//! when they resolve to different bindings of the same module, also when that module was written
//! as bytecode and read again.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

use servo_quickjs::*;

const MODULES: &[(&CStr, &str)] = &[
    (c"lib.js", "export const a = 1, b = 2;"),
    (c"a.js", "export { a as x } from './lib.js';"),
    (c"b.js", "export { b as x } from './lib.js';"),
    (c"a2.js", "export { a as x } from './lib.js';"),
    (
        c"different.js",
        "export * from './a.js';\nexport * from './b.js';\nexport const shared = 1;",
    ),
    (
        c"same.js",
        "export * from './a.js';\nexport * from './a2.js';\nexport const shared = 1;",
    ),
];

unsafe fn compile(ctx: *mut JSContext, name: &CStr, source: &str, flags: u32) -> JSValue {
    let source = CString::new(source).unwrap();
    unsafe {
        JS_Eval(
            ctx,
            source.as_ptr(),
            source.as_bytes().len(),
            name.as_ptr(),
            (JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY | flags) as c_int,
        )
    }
}

/// Compiles a module of `MODULES`, directly or, if `*opaque` is true, in another runtime whose
/// bytecode it reads.
unsafe extern "C" fn load(
    ctx: *mut JSContext,
    name: *const c_char,
    opaque: *mut c_void,
) -> *mut JSModuleDef {
    unsafe {
        let name = CStr::from_ptr(name);
        let Some((_, source)) = MODULES.iter().find(|(n, _)| *n == name) else {
            JS_ThrowReferenceError(ctx, c"no module %s".as_ptr(), name.as_ptr());
            return ptr::null_mut();
        };
        let module = if *(opaque as *const bool) {
            let rt2 = JS_NewRuntime();
            let ctx2 = JS_NewContext(rt2);
            let compiled = compile(ctx2, name, source, JS_EVAL_FLAG_NO_RESOLVE);
            assert_ne!(compiled.tag(), JS_TAG_EXCEPTION);
            let mut size = 0;
            let buf = JS_WriteObject(ctx2, &mut size, compiled, JS_WRITE_OBJ_BYTECODE as c_int);
            assert!(!buf.is_null());
            JS_FreeValue(ctx2, compiled);
            let module = JS_ReadObject(ctx, buf, size, JS_READ_OBJ_BYTECODE as c_int);
            js_free(ctx2, buf as *mut c_void);
            JS_FreeContext(ctx2);
            JS_FreeRuntime(rt2);
            module
        } else {
            compile(ctx, name, source, 0)
        };
        if module.tag() == JS_TAG_EXCEPTION {
            return ptr::null_mut();
        }
        let m = module.ptr() as *mut JSModuleDef;
        JS_FreeValue(ctx, module);
        m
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

/// Runs the module `source` and returns its `globalThis.result`, or the error that loading,
/// linking or evaluating it threw.
fn run(source: &str, through_bytecode: bool) -> String {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let mut through_bytecode = through_bytecode;
        JS_SetModuleLoaderFunc(
            rt,
            None,
            Some(load),
            &mut through_bytecode as *mut bool as *mut c_void,
        );
        let promise = compile(ctx, c"main.js", source, 0);
        let out = if promise.tag() == JS_TAG_EXCEPTION {
            result(ctx, promise)
        } else {
            let promise = JS_EvalFunction(ctx, promise);
            if promise.tag() == JS_TAG_EXCEPTION {
                result(ctx, promise)
            } else {
                JS_FreeValue(ctx, promise);
                let mut job_ctx = ptr::null_mut();
                while JS_ExecutePendingJob(rt, &mut job_ctx) > 0 {}
                let global = JS_GetGlobalObject(ctx);
                let value = JS_GetPropertyStr(ctx, global, c"result".as_ptr());
                JS_FreeValue(ctx, global);
                result(ctx, value)
            }
        };
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        out
    }
}

#[test]
fn star_exports_of_read_modules() {
    for through_bytecode in [false, true] {
        let keys = |module| {
            run(
                &format!("import * as ns from './{module}';\nglobalThis.result = Object.keys(ns).join();"),
                through_bytecode,
            )
        };
        let named = |module| {
            run(
                &format!("import {{ x }} from './{module}';\nglobalThis.result = x;"),
                through_bytecode,
            )
        };
        assert_eq!(keys("different.js"), "shared", "{through_bytecode}");
        assert_eq!(
            named("different.js"),
            "SyntaxError: export 'x' in module 'different.js' is ambiguous",
            "{through_bytecode}"
        );
        assert_eq!(keys("same.js"), "shared,x", "{through_bytecode}");
        assert_eq!(named("same.js"), "1", "{through_bytecode}");
    }
}
