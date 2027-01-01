//! for-of loops and array destructuring over Arrays without an iterator object (Q98): the same
//! observable iteration as with the iterator protocol, also across realms, with as many interrupt
//! polls and native-call hook calls, and no iterator object where the path applies.

use std::ffi::{c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};

use servo_quickjs::*;

const SOURCE: &str = include_str!("array_iteration.js");

unsafe fn eval(ctx: *mut JSContext, src: &str) -> JSValue {
    let src = CString::new(src).unwrap();
    unsafe {
        JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"array_iteration.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        )
    }
}

/// The string of the value of `src` after the jobs ran, or of the exception that it or a job
/// threw.
unsafe fn run(ctx: *mut JSContext, src: &str) -> String {
    unsafe {
        let mut v = eval(ctx, src);
        let mut job_ctx = std::ptr::null_mut();
        loop {
            let r = JS_ExecutePendingJob(JS_GetRuntime(ctx), &mut job_ctx);
            if r <= 0 {
                if r < 0 {
                    JS_FreeValue(ctx, v);
                    v = JS_EXCEPTION;
                }
                break;
            }
        }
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
fn array_iteration() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        // the value of the source, before the jobs of its async case ran
        assert_eq!(run(ctx, SOURCE), "pending");
        assert_eq!(run(ctx, "report()"), "ok");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

#[test]
fn array_iteration_other_realm() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let other = JS_NewContext(rt);
        // a first loop makes the realm's %ArrayIteratorPrototype%.next, without which every
        // loop keeps the iterator
        let setup = "for (const x of [0]); \
                     globalThis.AIP = Object.getPrototypeOf([][Symbol.iterator]()); \
                     globalThis.log = ''; \
                     AIP.return = function () { log += name + this.next().value + ' '; return {}; }; \
                     'set'";
        assert_eq!(run(ctx, &format!("var name = 'A'; {setup}")), "set");
        assert_eq!(run(other, &format!("var name = 'B'; {setup}")), "set");
        let global = JS_GetGlobalObject(ctx);
        let other_global = JS_GetGlobalObject(other);
        JS_SetPropertyStr(ctx, global, c"b".as_ptr(), JS_DupValue(ctx, other_global));
        JS_FreeValue(other, other_global);
        JS_FreeValue(ctx, global);
        // an Array of the other realm iterates with its realm's iterator; with this realm's
        // Array.prototype, with this realm's; another realm's built-in next works the same
        let src = "const a = b.eval('[1, 2, 3]'); \
                   for (const x of a) break; \
                   const [p] = a; \
                   Object.setPrototypeOf(a, Array.prototype); \
                   for (const x of a) break; \
                   const [q] = a; \
                   AIP.next = b.AIP.next; \
                   let s = ''; for (const x of a) s += x; \
                   const [r] = a; \
                   log + b.log + s";
        assert_eq!(run(ctx, src), "A2 A2 A2 B2 B2 123");
        JS_FreeContext(other);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

static INTERRUPT_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Interrupts at its second call (the first comes at the first poll).
unsafe extern "C" fn interrupt_second(_rt: *mut JSRuntime, _opaque: *mut c_void) -> c_int {
    (INTERRUPT_CALLS.fetch_add(1, Ordering::SeqCst) == 1) as c_int
}

/// The statements that run before the interrupt handler stops 30000 of them, each `c++; stmt;`,
/// without a loop around them.
fn statements_before_interrupt(stmt: &str) -> u32 {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        INTERRUPT_CALLS.store(0, Ordering::SeqCst);
        JS_SetInterruptHandler(rt, Some(interrupt_second), std::ptr::null_mut());
        let src = format!(
            "var c = 0, a = [1], b = new Uint8Array(1); (0, eval)('c++; {stmt};\\n'.repeat(30000));"
        );
        assert_eq!(run(ctx, &src), "InternalError: interrupted");
        let count = run(ctx, "c").parse().unwrap();
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        count
    }
}

#[test]
fn array_iteration_polls_interrupts() {
    // starting an iteration polls once, as the call of a values() method does
    let run = statements_before_interrupt("for (const x of a);");
    assert!(run > 0 && run < 30000, "{run} statements run");
    assert_eq!(run, statements_before_interrupt("for (const x of b);"));
    assert_eq!(
        statements_before_interrupt("var [x] = a"),
        statements_before_interrupt("var [x] = b")
    );
}

#[cfg(feature = "debugger")]
static NATIVE_CALLS: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "debugger")]
unsafe extern "C" fn count_native_calls(
    _ctx: *mut JSContext,
    _func: JSValue,
    _opaque: *mut c_void,
) -> c_int {
    NATIVE_CALLS.fetch_add(1, Ordering::SeqCst);
    0
}

#[cfg(feature = "debugger")]
#[test]
fn array_iteration_native_call_hook() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        JS_SetNativeCallHook(rt, Some(count_native_calls), std::ptr::null_mut());
        // the hook sees each call of Array.prototype.values
        let src = "let a = [1, 2], n = 0; \
                   for (let i = 0; i < 100; i++) { for (const x of a) n += x; const [p, q] = a; n += q; } n";
        assert_eq!(run(ctx, src), "500");
        assert_eq!(NATIVE_CALLS.load(Ordering::SeqCst), 200);
        JS_SetNativeCallHook(rt, None, std::ptr::null_mut());
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

static ARRAY_ITERATOR_CLASS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn live_iterators(
    ctx: *mut JSContext,
    _this: JSValue,
    _argc: c_int,
    _argv: *mut JSValue,
) -> JSValue {
    let class = ARRAY_ITERATOR_CLASS.load(Ordering::SeqCst);
    let mut counts = vec![0u32; class + 1];
    unsafe {
        JS_CountObjectsByClass(JS_GetRuntime(ctx), counts.as_mut_ptr(), counts.len() as u32);
        JS_NewUint32(ctx, counts[class])
    }
}

#[test]
fn array_iteration_without_iterator_objects() {
    unsafe {
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let it = eval(ctx, "[][Symbol.iterator]()");
        ARRAY_ITERATOR_CLASS.store(JS_GetClassID(it) as usize, Ordering::SeqCst);
        JS_FreeValue(ctx, it);
        let global = JS_GetGlobalObject(ctx);
        let f = JS_NewCFunction2(
            ctx,
            Some(live_iterators),
            c"live".as_ptr(),
            0,
            JS_CFUNC_generic,
            0,
        );
        JS_SetPropertyStr(ctx, global, c"live".as_ptr(), f);
        JS_FreeValue(ctx, global);
        // the live ArrayIterator objects while a loop or a pattern runs: none where the path
        // applies (once the first iteration of the realm made its lazy next); in a generator,
        // over a typed array and with another next, the iterator
        let src = r#"
            const AIP = Object.getPrototypeOf([][Symbol.iterator]());
            let s = "";
            for (const x of [1]) s += live();
            for (const x of [1]) s += live();
            const [a = live()] = [undefined];
            (async () => { for (const x of [1]) { await 0; s += live(); } })();
            function* g() { for (const x of [1]) s += live(); const [b = live()] = [undefined]; s += b; }
            [...g()];
            for (const x of new Uint8Array(1)) s += live();
            const next = AIP.next;
            AIP.next = function () { return next.call(this); };
            for (const x of [1]) s += live();
            AIP.next = next;
            AIP.return = function () { s += live(); return {}; };
            for (const x of [1]) break;
            Promise.resolve().then(() => { globalThis.out = s + a; });
        "#;
        assert_eq!(run(ctx, src), "[object Promise]");
        assert_eq!(run(ctx, "out"), "101111100");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}

static RELEASED: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn count_release(_rt: *mut JSRuntime, _opaque: *mut c_void, _ptr: *mut c_void) {
    RELEASED.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn array_iteration_releases_the_array_at_its_end() {
    unsafe {
        let mut byte = 0u8;
        let rt = JS_NewRuntime();
        let ctx = JS_NewContext(rt);
        let global = JS_GetGlobalObject(ctx);
        let buf = JS_NewArrayBuffer(
            ctx,
            &mut byte,
            1,
            Some(count_release),
            std::ptr::null_mut(),
            0,
        );
        JS_SetPropertyStr(ctx, global, c"buf".as_ptr(), buf);
        JS_FreeValue(ctx, global);
        // a pattern that ran past the end of the Array lets go of it, as the iterator does, here
        // while a default value waits: only the Array holds the buffer
        let src = r#"
            for (const x of [0]);
            var go;
            const gate = new Promise((r) => { go = r; });
            (async () => {
                const [, x = await gate] = (() => { const a = [buf]; delete globalThis.buf; return a; })();
            })();
            typeof buf
        "#;
        assert_eq!(run(ctx, src), "undefined");
        assert_eq!(RELEASED.load(Ordering::SeqCst), 1);
        assert_eq!(run(ctx, "go()"), "undefined");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
