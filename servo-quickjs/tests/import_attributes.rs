//! The import attributes of a module read from bytecode are made as the parser makes them (Q91):
//! an object without a prototype, so that a getter on `Object.prototype` cannot give a cached
//! module's import a type, with the same properties in the same order.

use std::ffi::{c_int, c_void, CStr, CString};

use servo_quickjs::*;

const SOURCE: &str = "import x from 'data' with { extra: 'other', mode: 'm' };\n\
                      import y from 'plain';\n\
                      export { x, y };";

/// What the script sees of the attributes of each import of `module`, and whether a getter on
/// `Object.prototype` ran.
unsafe fn describe(ctx: *mut JSContext, module: JSValue) -> String {
    unsafe {
        let m = module.ptr() as *mut JSModuleDef;
        let global = JS_GetGlobalObject(ctx);
        let mut out = String::new();
        for i in 0..2 {
            let attributes = JS_GetModuleRequestAttributes(ctx, m, i);
            JS_SetPropertyStr(ctx, global, c"attributes".as_ptr(), attributes);
            out += &eval(
                ctx,
                c"seen = 0;\n\
                  attributes === undefined ? 'none' : JSON.stringify([\n\
                    Object.getPrototypeOf(attributes) === null,\n\
                    Object.isExtensible(attributes),\n\
                    Object.entries(Object.getOwnPropertyDescriptors(attributes)).map(\n\
                      ([k, d]) => [k, d.value, d.writable, d.enumerable, d.configurable]),\n\
                    attributes.type, seen])",
            );
            out.push('\n');
        }
        JS_FreeValue(ctx, global);
        out
    }
}

unsafe fn eval(ctx: *mut JSContext, source: &CStr) -> String {
    unsafe {
        let mut v = JS_Eval(
            ctx,
            source.as_ptr(),
            source.to_bytes().len(),
            c"eval.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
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
fn attributes_read_from_bytecode_are_as_compiled() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        eval(
            ctx,
            c"globalThis.seen = 0;\n\
              Object.defineProperty(Object.prototype, 'type', {\n\
                configurable: true, get() { seen++; return 'json'; } });",
        );
        let source = CString::new(SOURCE).unwrap();
        let compiled = JS_Eval(
            ctx,
            source.as_ptr(),
            source.as_bytes().len(),
            c"attributes.js".as_ptr(),
            (JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY | JS_EVAL_FLAG_NO_RESOLVE) as c_int,
        );
        assert_ne!(compiled.tag(), JS_TAG_EXCEPTION);
        let expected = describe(ctx, compiled);
        assert_eq!(
            expected,
            "[true,true,[[\"extra\",\"other\",true,true,true],[\"mode\",\"m\",true,true,true]],null,0]\n\
             none\n",
        );
        let mut size = 0;
        let buf = JS_WriteObject(ctx, &mut size, compiled, JS_WRITE_OBJ_BYTECODE as c_int);
        assert!(!buf.is_null());
        let read = JS_ReadObject(ctx, buf, size, JS_READ_OBJ_BYTECODE as c_int);
        js_free(ctx, buf as *mut c_void);
        assert_ne!(read.tag(), JS_TAG_EXCEPTION);
        assert_eq!(describe(ctx, read), expected);
        JS_FreeValue(ctx, read);
        JS_FreeValue(ctx, compiled);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
