//! A module whose read from bytecode fails is freed (Q92): it was on its context's list of
//! modules from the start of the read, which kept it, and what was read of it, until the context
//! was freed.

use std::ffi::{c_int, c_void, CString};

use servo_quickjs::*;

unsafe fn usage(rt: *mut JSRuntime) -> JSMemoryUsage {
    unsafe {
        let mut usage = std::mem::zeroed::<JSMemoryUsage>();
        JS_ComputeMemoryUsage(rt, &mut usage);
        usage
    }
}

/// The bytecode, with the text of its functions, of a module with a function whose text is
/// long, so that reading it allocates that much.
fn module_bytecode() -> Vec<u8> {
    bytecode_of(&format!(
        "export function f() {{ /*{}*/ return 1; }}\nexport const g = () => f();",
        "x".repeat(300_000)
    ))
}

/// A module with requests, local, indirect and star exports, and imports.
const ENTRIES: &str = "import a, { b } from 'one';\n\
                       import * as c from 'two' with { type: 'json' };\n\
                       export { b as d, c };\n\
                       export { e } from 'one';\n\
                       export * from 'three';\n\
                       export const f = a;";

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

/// Reads the module with `extra` bytes of memory left. A failed read leaves an exception, which
/// this clears, and after a collection the runtime holds what it held before. Returns whether the
/// read worked.
unsafe fn read_with_limit(
    rt: *mut JSRuntime,
    ctx: *mut JSContext,
    bytes: &[u8],
    extra: usize,
) -> bool {
    unsafe {
        JS_RunGC(rt);
        let before = usage(rt);
        JS_SetMemoryLimit(rt, before.malloc_size as usize + extra);
        let module = JS_ReadObject(
            ctx,
            bytes.as_ptr(),
            bytes.len(),
            JS_READ_OBJ_BYTECODE as c_int,
        );
        JS_SetMemoryLimit(rt, usize::MAX);
        if module.tag() != JS_TAG_EXCEPTION {
            JS_FreeValue(ctx, module);
            return true;
        }
        assert!(JS_HasException(ctx) != 0, "+{extra}");
        JS_FreeValue(ctx, JS_GetException(ctx));
        JS_RunGC(rt);
        let after = usage(rt);
        assert_eq!(after.js_func_count, before.js_func_count, "+{extra}");
        assert_eq!(after.memory_used_size, before.memory_used_size, "+{extra}");
        assert_eq!(after.malloc_count, before.malloc_count, "+{extra}");
        false
    }
}

/// Under memory limits bisected from one at which reading the module fails at once to one at
/// which it works, every failed read leaves nothing behind.
#[test]
fn failed_module_reads_leave_nothing() {
    let bytes = module_bytecode();
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        assert!(!read_with_limit(rt, ctx, &bytes, 0));
        let (mut failing, mut working) = (0, 1024);
        while !read_with_limit(rt, ctx, &bytes, working) {
            failing = working;
            working *= 2;
            assert!(working < 1 << 26, "no read under 64 MiB");
        }
        while working - failing > 16 {
            let middle = failing + (working - failing) / 2;
            if read_with_limit(rt, ctx, &bytes, middle) {
                working = middle;
            } else {
                failing = middle;
            }
        }
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// Under limits 8 bytes apart, from one at which reading a module with entries of each kind fails
/// at once to one at which it works, every failed read leaves nothing behind, also one that read
/// the number of entries of a kind but could not make their array. ASan builds, which allocate
/// every block on its own, fail each of the read's allocations at one of these limits.
#[test]
fn failed_reads_of_module_entries_leave_nothing() {
    let bytes = bytecode_of(ENTRIES);
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let mut extra = 0;
        while !read_with_limit(rt, ctx, &bytes, extra) {
            extra += 8;
            assert!(extra < 1 << 20, "no read under 1 MiB");
        }
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// A module that its host read and drops before linking it is freed once it is detached from its
/// context's list (`JS_DetachModule`).
#[test]
fn detached_modules_go_with_their_last_reference() {
    let bytes = module_bytecode();
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        JS_RunGC(rt);
        let before = usage(rt);
        let module = JS_ReadObject(
            ctx,
            bytes.as_ptr(),
            bytes.len(),
            JS_READ_OBJ_BYTECODE as c_int,
        );
        assert_eq!(module.tag(), JS_TAG_MODULE);
        assert!(usage(rt).js_func_count > before.js_func_count);
        JS_DetachModule(ctx, module.ptr() as *mut JSModuleDef);
        JS_FreeValue(ctx, module);
        JS_RunGC(rt);
        let after = usage(rt);
        assert_eq!(after.js_func_count, before.js_func_count);
        assert_eq!(after.memory_used_size, before.memory_used_size);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
