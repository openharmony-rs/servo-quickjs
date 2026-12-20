//! Chains of hashed shapes for objects built alike (Q65): each object keeps its own properties,
//! attributes and prototype; key sequences built a few times keep the shapes they had, and a GC
//! releases the steps of chains that no object uses; and the ring of shapes delays no weak
//! reference by a GC.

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
/// times (the dictionary and copies of it, all kept): their number before a GC, and their number
/// and size after it.
unsafe fn dictionary_shapes(builds: u32) -> (i64, i64, i64) {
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
        let built = usage(rt);
        JS_RunGC(rt);
        let after = usage(rt);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        (
            built.shape_count - before.shape_count,
            after.shape_count - before.shape_count,
            after.shape_size - before.shape_size,
        )
    }
}

/// Built up to five times, a key sequence keeps the shapes it had. Built more often, it links a
/// chain, one step for each object beyond the fifth, whose steps no object uses once it is built:
/// a GC releases them.
#[test]
fn copied_dictionaries_keep_their_shapes() {
    unsafe {
        let (_, count, size) = dictionary_shapes(1);
        assert!(count >= 2000, "{count} shapes");
        for builds in [2, 5, 6, 20, 40] {
            let (b, c, s) = dictionary_shapes(builds);
            let steps = 2000 * i64::from(builds.saturating_sub(5).min(32));
            assert!(
                b <= count + steps + 16 && c <= count + 16 && s <= size + size / 50,
                "built {builds} times: {b} shapes, after a GC {c} of {s} bytes; built once: {count} of {size}"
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
        // one shape for each of the 9 steps from the empty shape, not just the complete one
        let shapes = usage(rt).shape_count - before.shape_count;
        assert!((9..=16).contains(&shapes), "{shapes} shapes");
        // a GC releases the steps that no object uses, and the next objects link them again
        JS_RunGC(rt);
        let shapes = usage(rt).shape_count - before.shape_count;
        assert!((1..=2).contains(&shapes), "{shapes} shapes after a GC");
        let src = "for (let i = 0; i < 1000; i++) {
                const o = new P(i);
                o.c = i; o.d = i; o.e = i; o.f = i; o.g = i; o.h = i;
                keep.push(o);
            }
            keep.length";
        assert_eq!(result(ctx, eval(ctx, src)), "2000");
        let shapes = usage(rt).shape_count - before.shape_count;
        assert!((9..=16).contains(&shapes), "{shapes} shapes built again");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// Chains stop at 32 properties: objects of 40 built alike share only their complete shape.
#[test]
fn chains_stop_at_32_properties() {
    unsafe {
        let (rt, ctx) = new_context();
        let src = "function Q(i) { for (let j = 0; j < 40; j++) this['p' + j] = i; }; 0";
        assert_eq!(result(ctx, eval(ctx, src)), "0");
        JS_RunGC(rt);
        let before = usage(rt);
        let src = "var keep = [];
            for (let i = 0; i < 100; i++) keep.push(new Q(i));
            keep.length";
        assert_eq!(result(ctx, eval(ctx, src)), "100");
        let shapes = usage(rt).shape_count - before.shape_count;
        assert!((1..=4).contains(&shapes), "{shapes} shapes");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// A cycle through a prototype and its objects is collected when an object uses a step of the
/// chain, which a GC keeps: the GC sees the step's reference from its child.
#[test]
fn cycles_through_chain_steps_are_collected() {
    unsafe {
        let (rt, ctx) = new_context();
        let src = "var ref;
            (function () {
                function C(all) { this.a = 1; this.b = 2; if (all) this.c = 3; }
                const keep = [];
                for (let i = 0; i < 10; i++) keep.push(new C(true));
                keep.push(new C(false));
                C.prototype.keep = keep;
                ref = new WeakRef(C.prototype);
            })();
            0";
        assert_eq!(result(ctx, eval(ctx, src)), "0");
        JS_RunGC(rt);
        assert_eq!(result(ctx, eval(ctx, "ref.deref() === undefined")), "true");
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

#[test]
fn ring_stays_empty_during_a_gc() {
    unsafe {
        let (rt, ctx) = new_context();
        // the GC frees the map's value, whose shape holds the class: a cycle that nothing else holds
        let setup = "var map = new WeakMap();
            var ref;
            (function () {
                class C { x = 1; }
                map.set({}, new C());
                ref = new WeakRef(C);
            })();
            0";
        assert_eq!(result(ctx, eval(ctx, setup)), "0");
        run_jobs(rt);
        JS_RunGC(rt);
        assert_eq!(result(ctx, eval(ctx, "ref.deref() === undefined")), "true");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

/// Bytes that 2000 kept objects with the first `keys` keys of a 28-key record take, with or
/// without 60 such records built before them, which link a chain, and no GC in between.
unsafe fn short_objects(keys: u32, records: bool) -> i64 {
    unsafe {
        let (rt, ctx) = new_context();
        let setup = "var K = Array.from({ length: 28 }, (_, i) => 'field' + i);
            var list = [], keep = [];
            function build(n, count, into) {
                for (let r = 0; r < count; r++) {
                    const o = {};
                    for (let j = 0; j < n; j++) o[K[j]] = r;
                    into.push(o);
                }
                return into.length;
            }
            0";
        assert_eq!(result(ctx, eval(ctx, setup)), "0");
        if records {
            assert_eq!(result(ctx, eval(ctx, "build(28, 60, list)")), "60");
        }
        let before = usage(rt);
        let src = format!("build({keys}, 2000, keep)");
        assert_eq!(result(ctx, eval(ctx, &src)), "2000");
        let after = usage(rt);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        after.malloc_size - before.malloc_size
    }
}

/// A step of a chain is sized for the complete object only when that is at most four times its
/// own properties, so objects that stop early on a long chain stay small.
#[test]
fn short_objects_on_a_long_chain_stay_small() {
    unsafe {
        for keys in [1, 2, 4, 6] {
            let alone = short_objects(keys, false);
            let after_records = short_objects(keys, true);
            assert!(
                after_records <= alone + alone / 2,
                "{keys} keys: {after_records} bytes after the records, {alone} alone"
            );
        }
    }
}
