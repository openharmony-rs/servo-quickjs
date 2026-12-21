//! After a collection that the heap triggered, the next one runs when the heap has doubled (Q70):
//! a runtime with a steady live heap collects its cyclic garbage about once per live heap made.

use std::ffi::{c_int, CString};

use servo_quickjs::*;

unsafe fn eval(ctx: *mut JSContext, src: &str) {
    let src = CString::new(src).unwrap();
    unsafe {
        let v = JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"gc_doubling.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        assert_ne!(v.tag(), JS_TAG_EXCEPTION);
        JS_FreeValue(ctx, v);
    }
}

unsafe fn gc_number(rt: *mut JSRuntime) -> u32 {
    let mut n = 0;
    unsafe { JS_GetGCPass(rt, &mut n) };
    n
}

#[test]
fn collections_when_the_heap_has_doubled() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        // About 8 MiB of live objects, then about 64 MiB of objects in reference cycles.
        eval(
            ctx,
            "globalThis.live = []; \
             for (let i = 0; i < 35200; i++) live.push({ i, next: null, data: [i, i + 1, i + 2] });",
        );
        let before = gc_number(rt);
        eval(
            ctx,
            "for (let i = 0; i < 325760; i++) { const a = { i }; const b = { a, s: 'x' }; a.b = b; }",
        );
        let collections = gc_number(rt) - before;
        // Each collection frees about the live heap's size of garbage: 8 collections, where growth
        // by half would take 16.
        assert!(
            (4..=11).contains(&collections),
            "{collections} collections for 8 times the live heap in garbage"
        );
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
