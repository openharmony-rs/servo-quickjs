//! Chains of hashed shapes for objects built alike (Q65): each object keeps its own properties,
//! attributes and prototype; key sequences built a few times keep the shapes they had; and the
//! ring of shapes delays no weak reference by a GC.

use std::ffi::{c_int, CStr, CString};
use std::mem::MaybeUninit;

use servo_quickjs::*;

const SOURCE: &str = include_str!("shape_chains.js");

unsafe fn eval(ctx: *mut JSContext, src: &str) -> JSValue {
    let src = CString::new(src).unwrap();
    unsafe {
        JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"shape_chains.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        )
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

unsafe extern "C" fn gc(
    ctx: *mut JSContext,
    _this: JSValue,
    _argc: c_int,
    _argv: *mut JSValue,
) -> JSValue {
    unsafe { JS_RunGC(JS_GetRuntime(ctx)) };
    JS_UNDEFINED
}

/// A runtime and context with a global `gc()`.
unsafe fn new_context() -> (*mut JSRuntime, *mut JSContext) {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let global = JS_GetGlobalObject(ctx);
        let f = JS_NewCFunction2(ctx, Some(gc), c"gc".as_ptr(), 0, JS_CFUNC_generic, 0);
        JS_SetPropertyStr(ctx, global, c"gc".as_ptr(), f);
        JS_FreeValue(ctx, global);
        (rt, ctx)
    }
}

unsafe fn usage(rt: *mut JSRuntime) -> JSMemoryUsage {
    unsafe {
        let mut u = MaybeUninit::<JSMemoryUsage>::zeroed();
        JS_ComputeMemoryUsage(rt, u.as_mut_ptr());
        u.assume_init()
    }
}

fn run_jobs(rt: *mut JSRuntime) {
    let mut ctx = std::ptr::null_mut();
    while unsafe { JS_ExecutePendingJob(rt, &mut ctx) } > 0 {}
}

#[test]
fn objects_built_alike() {
    unsafe {
        let (rt, ctx) = new_context();
        assert_eq!(result(ctx, eval(ctx, SOURCE)), "ok");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// Shapes left after building 2000 dictionaries of 32 keys of their own, each built `builds`
/// times (the dictionary and copies of it, all kept).
unsafe fn dictionary_shapes(builds: u32) -> (i64, i64) {
    unsafe {
        let (rt, ctx) = new_context();
        let src = format!(
            "var keep = [];
             for (let i = 0; i < 2000; i++) {{
                 const d = {{}};
                 for (let j = 0; j < 32; j++) d['k' + i + '_' + j] = j;
                 keep.push(d);
                 for (let c = 1; c < {builds}; c++) keep.push(Object.assign({{}}, d));
             }}
             keep.length"
        );
        JS_RunGC(rt);
        let before = usage(rt);
        assert_eq!(result(ctx, eval(ctx, &src)), (2000 * builds).to_string());
        JS_RunGC(rt);
        let after = usage(rt);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        (
            after.shape_count - before.shape_count,
            after.shape_size - before.shape_size,
        )
    }
}

#[test]
fn copied_dictionaries_keep_their_shapes() {
    unsafe {
        let (count, size) = dictionary_shapes(1);
        assert!(count >= 2000, "{count} shapes");
        for builds in [2, 5] {
            let (c, s) = dictionary_shapes(builds);
            assert!(
                c <= count + 16 && s <= size + size / 50,
                "built {builds} times: {c} shapes of {s} bytes, built once: {count} of {size}"
            );
        }
    }
}

#[test]
fn objects_built_alike_share_a_chain() {
    unsafe {
        let (rt, ctx) = new_context();
        assert_eq!(
            result(
                ctx,
                eval(ctx, "function P(i) { this.a = i; this.b = i; }; 0")
            ),
            "0"
        );
        JS_RunGC(rt);
        let before = usage(rt);
        let src = "var keep = [];
            for (let i = 0; i < 1000; i++) {
                const o = new P(i);
                o.c = i; o.d = i; o.e = i; o.f = i; o.g = i; o.h = i;
                keep.push(o);
            }
            keep.length";
        assert_eq!(result(ctx, eval(ctx, src)), "1000");
        JS_RunGC(rt);
        let after = usage(rt);
        // one shape for each of the 9 steps from the empty shape, not just the complete one
        let shapes = after.shape_count - before.shape_count;
        assert!((9..=16).contains(&shapes), "{shapes} shapes");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

#[test]
fn ring_delays_no_weak_reference() {
    unsafe {
        let (rt, ctx) = new_context();
        let setup = "var log = [];
            var registry = new FinalizationRegistry(held => log.push(held));
            var map = new WeakMap();
            var protoRef, valueRef, heldRef, held;
            (function () {
                const proto = { tag: 1 };
                const value = { big: [1, 2, 3] };
                const o = Object.create(proto);
                o.x = 1;
                protoRef = new WeakRef(proto);
                valueRef = new WeakRef(value);
                map.set(proto, value);
                registry.register(proto, 'proto');
                held = { tag: 2 };
                const p = Object.create(held);
                p.y = 1;
                heldRef = new WeakRef(held);
                registry.register(held, 'held');
            })();
            held = undefined;
            0";
        assert_eq!(result(ctx, eval(ctx, setup)), "0");
        run_jobs(rt);
        // a prototype held by nothing but the shape of its freed object is freed with it
        assert_eq!(
            result(ctx, eval(ctx, "protoRef.deref() === undefined")),
            "true"
        );
        JS_RunGC(rt);
        run_jobs(rt);
        // after one GC, as when the shapes are freed with their objects: the WeakMap value is
        // gone and both registry callbacks ran, also for the prototype that the ring kept alive
        // until the GC
        assert_eq!(
            result(
                ctx,
                eval(
                    ctx,
                    "[valueRef.deref() === undefined, heldRef.deref() === undefined, log.sort().join()].join()"
                )
            ),
            "true,true,held,proto"
        );
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
