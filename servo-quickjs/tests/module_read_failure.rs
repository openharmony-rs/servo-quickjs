//! A module whose read from bytecode fails after the module was made is taken off its context's
//! list of modules (Q92), which kept it, and what was read of it, until the context was freed. Also
//! what `JS_DetachModule` does and leaves alone.

use std::ffi::{c_int, c_void, CStr, CString};

use servo_quickjs::*;

unsafe fn usage(rt: *mut JSRuntime) -> JSMemoryUsage {
    unsafe {
        let mut usage = std::mem::zeroed::<JSMemoryUsage>();
        JS_ComputeMemoryUsage(rt, &mut usage);
        usage
    }
}

/// A module with requests, import attributes, local, indirect and star exports, and imports.
const ENTRIES: &str = "import a, { b } from 'one';\n\
                       import * as c from 'two' with { type: 'json' };\n\
                       export { b as d, c };\n\
                       export { e } from 'one';\n\
                       export * from 'three';\n\
                       export const f = a;";

/// The bytecode of the module `source`, named `read.mjs`.
fn bytecode_of(source: &str) -> Vec<u8> {
    let source = CString::new(source).unwrap();
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let module = JS_Eval(
            ctx,
            source.as_ptr(),
            source.as_bytes().len(),
            c"read.mjs".as_ptr(),
            (JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY | JS_EVAL_FLAG_NO_RESOLVE) as c_int,
        );
        assert_ne!(module.tag(), JS_TAG_EXCEPTION);
        let mut size = 0;
        let buf = JS_WriteObject(ctx, &mut size, module, JS_WRITE_OBJ_BYTECODE as c_int);
        assert!(!buf.is_null());
        let bytes = std::slice::from_raw_parts(buf, size).to_vec();
        js_free(ctx, buf as *mut c_void);
        JS_FreeValue(ctx, module);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        bytes
    }
}

unsafe fn read(ctx: *mut JSContext, bytes: &[u8]) -> JSValue {
    unsafe {
        JS_ReadObject(
            ctx,
            bytes.as_ptr(),
            bytes.len(),
            JS_READ_OBJ_BYTECODE as c_int,
        )
    }
}

/// The module named `name` on the list of `ctx`, or null.
unsafe fn find_module(ctx: *mut JSContext, name: &CStr) -> *mut JSModuleDef {
    unsafe {
        let atom = JS_NewAtom(ctx, name.as_ptr());
        let module = JS_FindLoadedModule(ctx, atom);
        JS_FreeAtom(ctx, atom);
        module
    }
}

/// The bytecode of a module cut off at any length fails to read, and leaves no module on the
/// context's list; the whole bytecode reads.
#[test]
fn reads_of_cut_module_bytecode_leave_no_module() {
    let bytes = bytecode_of(ENTRIES);
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        for len in 0..bytes.len() {
            let cut = format!("{len} of {} bytes", bytes.len());
            assert_eq!(read(ctx, &bytes[..len]).tag(), JS_TAG_EXCEPTION, "{cut}");
            JS_FreeValue(ctx, JS_GetException(ctx));
            assert!(find_module(ctx, c"read.mjs").is_null(), "{cut}");
        }
        let module = read(ctx, &bytes);
        assert_eq!(module.tag(), JS_TAG_MODULE);
        let m = module.ptr() as *mut JSModuleDef;
        assert_eq!(find_module(ctx, c"read.mjs"), m);
        JS_FreeValue(ctx, module);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// A module that its host read and drops before linking it is freed, with its functions, once it is
/// detached from its context's list (`JS_DetachModule`).
#[test]
fn detached_modules_go_with_their_last_reference() {
    let bytes = bytecode_of("export function f() { return 1; }\nexport const g = () => f();");
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        JS_RunGC(rt);
        let functions = usage(rt).js_func_count;
        let module = read(ctx, &bytes);
        assert_eq!(module.tag(), JS_TAG_MODULE);
        assert!(usage(rt).js_func_count > functions);
        JS_DetachModule(ctx, module.ptr() as *mut JSModuleDef);
        assert!(find_module(ctx, c"read.mjs").is_null());
        JS_FreeValue(ctx, module);
        JS_RunGC(rt);
        assert_eq!(usage(rt).js_func_count, functions);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// Compiles the module `source` named `name` without resolving its requests.
unsafe fn compile_module(ctx: *mut JSContext, name: &CStr, source: &CStr) -> JSValue {
    unsafe {
        let module = JS_Eval(
            ctx,
            source.as_ptr(),
            source.to_bytes().len(),
            name.as_ptr(),
            (JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY | JS_EVAL_FLAG_NO_RESOLVE) as c_int,
        );
        assert_eq!(module.tag(), JS_TAG_MODULE);
        module
    }
}

/// Resolves every request to the module `opaque`.
unsafe extern "C" fn resolve_to(
    _ctx: *mut JSContext,
    _module: *mut JSModuleDef,
    _idx: c_int,
    opaque: *mut c_void,
) -> *mut JSModuleDef {
    opaque as *mut JSModuleDef
}

/// `JS_DetachModule` leaves a linked module on its context's list, which holds its only
/// reference once its host dropped its own, as the requests of the modules that import it hold
/// none: the importer still runs with it. A second call on a detached module that is still alive
/// does nothing.
#[test]
fn detach_leaves_linked_modules_and_detached_ones_alone() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let dependency = compile_module(ctx, c"dependency.mjs", c"export const answer = 42;");
        let importer = compile_module(
            ctx,
            c"importer.mjs",
            c"import { answer } from 'dependency.mjs'; globalThis.result = answer;",
        );
        let d = dependency.ptr() as *mut JSModuleDef;
        assert_eq!(
            JS_LinkModule(
                ctx,
                importer.ptr() as *mut JSModuleDef,
                Some(resolve_to),
                d as *mut c_void
            ),
            0
        );
        JS_FreeValue(ctx, dependency);
        JS_DetachModule(ctx, d);
        JS_RunGC(rt);
        assert_eq!(find_module(ctx, c"dependency.mjs"), d);
        let promise = JS_EvalFunction(ctx, importer);
        assert_eq!(promise.tag(), JS_TAG_OBJECT);
        JS_FreeValue(ctx, promise);
        let result = c"result";
        let result = JS_Eval(
            ctx,
            result.as_ptr(),
            result.to_bytes().len(),
            c"result.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        assert_eq!((result.tag(), result.int()), (JS_TAG_INT, 42));

        JS_RunGC(rt);
        let functions = usage(rt).js_func_count;
        let module = compile_module(ctx, c"alone.mjs", c"export const answer = 42;");
        let m = module.ptr() as *mut JSModuleDef;
        let other = JS_DupValue(ctx, module);
        JS_DetachModule(ctx, m);
        assert!(find_module(ctx, c"alone.mjs").is_null());
        JS_DetachModule(ctx, m);
        JS_FreeValue(ctx, module);
        JS_RunGC(rt);
        let name = JS_GetModuleName(ctx, m);
        let text = JS_AtomToCString(ctx, name);
        assert_eq!(CStr::from_ptr(text), c"alone.mjs");
        JS_FreeCString(ctx, text);
        JS_FreeAtom(ctx, name);
        JS_FreeValue(ctx, other);
        JS_RunGC(rt);
        assert_eq!(usage(rt).js_func_count, functions);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
