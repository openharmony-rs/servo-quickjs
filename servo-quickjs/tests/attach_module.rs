//! `JS_AttachModule` puts a module that `JS_DetachModule` took off its context's list back on it
//! (Q89), once: a second call does nothing. The module then links and evaluates, and once linked
//! it is written as it was compiled.

use std::ffi::{c_int, CStr};

use servo_quickjs::*;

/// The module of `ctx`'s list named `name` (`JS_FindLoadedModule`), or null.
unsafe fn find_module(ctx: *mut JSContext, name: &CStr) -> *mut JSModuleDef {
    unsafe {
        let atom = JS_NewAtom(ctx, name.as_ptr());
        let m = JS_FindLoadedModule(ctx, atom);
        JS_FreeAtom(ctx, atom);
        m
    }
}

unsafe fn write(ctx: *mut JSContext, module: JSValue) -> Vec<u8> {
    unsafe {
        let mut size = 0;
        let buf = JS_WriteObject(ctx, &mut size, module, JS_WRITE_OBJ_BYTECODE as c_int);
        assert!(!buf.is_null());
        let bytes = std::slice::from_raw_parts(buf, size).to_vec();
        js_free(ctx, buf as *mut _);
        bytes
    }
}

#[test]
fn detached_modules_are_attached_once() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let source = c"export const answer = 42; globalThis.result = answer;";
        let module = JS_Eval(
            ctx,
            source.as_ptr(),
            source.to_bytes().len(),
            c"attach.mjs".as_ptr(),
            (JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY | JS_EVAL_FLAG_NO_RESOLVE) as c_int,
        );
        assert_eq!(module.tag(), JS_TAG_MODULE);
        let m = module.ptr() as *mut JSModuleDef;
        let compiled = write(ctx, module);
        JS_DetachModule(ctx, m);
        assert!(find_module(ctx, c"attach.mjs").is_null());
        JS_AttachModule(ctx, m);
        JS_AttachModule(ctx, m);
        assert_eq!(find_module(ctx, c"attach.mjs"), m);
        // One entry: once it is taken off again, none is left.
        JS_DetachModule(ctx, m);
        assert!(find_module(ctx, c"attach.mjs").is_null());
        JS_AttachModule(ctx, m);

        // Linked and evaluated with the list's reference.
        let promise = JS_EvalFunction(ctx, JS_DupValue(ctx, module));
        assert_eq!(promise.tag(), JS_TAG_OBJECT);
        JS_FreeValue(ctx, promise);
        assert_ne!(JS_IsModuleLinked(m), 0);
        let result = c"result";
        let result = JS_Eval(
            ctx,
            result.as_ptr(),
            result.to_bytes().len(),
            c"result.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        assert_eq!((result.tag(), result.int()), (JS_TAG_INT, 42));
        assert_eq!(write(ctx, module), compiled);
        JS_FreeValue(ctx, module);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
