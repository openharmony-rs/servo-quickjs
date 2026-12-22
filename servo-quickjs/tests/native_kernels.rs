//! The SHA-256 kernel (Q86) gives the digests, the state and the schedule the bytecode gives, runs
//! only when it is on, was on when the code was compiled and no debugger is active, and leaves
//! every input it does not expect to the bytecode; with call inlining (Q85) on and off.

use std::ffi::{c_int, CStr, CString};

use servo_quickjs::*;

const SOURCE: &str = include_str!("native_kernels.js");

unsafe extern "C" fn kernel_runs(
    ctx: *mut JSContext,
    _this: JSValue,
    _argc: c_int,
    _argv: *mut JSValue,
) -> JSValue {
    unsafe { JS_NewFloat64(ctx, JS_GetNativeKernelRuns(JS_GetRuntime(ctx)) as f64) }
}

/// The runtime's stack size, which is QuickJS's default.
const STACK_SIZE: usize = 1 << 20;

/// `withStackLimit(n, f)`: f() with the stack size `n`.
unsafe extern "C" fn with_stack_limit(
    ctx: *mut JSContext,
    _this: JSValue,
    _argc: c_int,
    argv: *mut JSValue,
) -> JSValue {
    unsafe {
        let rt = JS_GetRuntime(ctx);
        let mut n = 0;
        JS_ToInt32(ctx, &mut n, *argv);
        JS_SetMaxStackSize(rt, n as usize);
        let ret = JS_Call(ctx, *argv.add(1), JS_UNDEFINED, 0, std::ptr::null_mut());
        JS_SetMaxStackSize(rt, STACK_SIZE);
        ret
    }
}

#[cfg(feature = "debugger")]
mod debugger {
    use super::*;

    pub unsafe extern "C" fn breakpoint_handler(
        _ctx: *mut JSContext,
        _script: JSValue,
        _pc: u32,
        _opaque: *mut std::ffi::c_void,
    ) -> c_int {
        0
    }

    unsafe fn pc_arg(ctx: *mut JSContext, argv: *mut JSValue) -> u32 {
        let mut pc = 0;
        unsafe { JS_ToInt32(ctx, &mut pc, *argv.add(1)) };
        pc as u32
    }

    /// `setBreakpoint(f, pc)`
    pub unsafe extern "C" fn set_breakpoint(
        ctx: *mut JSContext,
        _this: JSValue,
        _argc: c_int,
        argv: *mut JSValue,
    ) -> JSValue {
        unsafe {
            let script = JS_GetFunctionScript(*argv);
            assert_eq!(JS_SetBreakpoint(ctx, script, pc_arg(ctx, argv)), 0);
        }
        JS_UNDEFINED
    }

    /// `clearBreakpoint(f, pc)`
    pub unsafe extern "C" fn clear_breakpoint(
        ctx: *mut JSContext,
        _this: JSValue,
        _argc: c_int,
        argv: *mut JSValue,
    ) -> JSValue {
        unsafe {
            let script = JS_GetFunctionScript(*argv);
            assert_eq!(
                JS_ClearBreakpoint(JS_GetRuntime(ctx), script, pc_arg(ctx, argv)),
                0
            );
        }
        JS_UNDEFINED
    }

    unsafe extern "C" fn frame_enter_hook(
        _ctx: *mut JSContext,
        _opaque: *mut std::ffi::c_void,
    ) -> c_int {
        0
    }

    unsafe extern "C" fn frame_exit_hook(
        _ctx: *mut JSContext,
        _kind: JSFrameExitKind,
        _value: JSValue,
        _opaque: *mut std::ffi::c_void,
    ) -> c_int {
        0
    }

    /// `frameHooks(on)`
    pub unsafe extern "C" fn frame_hooks(
        ctx: *mut JSContext,
        _this: JSValue,
        _argc: c_int,
        argv: *mut JSValue,
    ) -> JSValue {
        unsafe {
            let rt = JS_GetRuntime(ctx);
            if JS_ToBool(ctx, *argv) != 0 {
                JS_SetFrameHooks(
                    rt,
                    Some(frame_enter_hook),
                    Some(frame_exit_hook),
                    std::ptr::null_mut(),
                );
            } else {
                JS_SetFrameHooks(rt, None, None, std::ptr::null_mut());
            }
        }
        JS_UNDEFINED
    }
}

/// Defines `name` on the global object of `ctx`.
unsafe fn define(ctx: *mut JSContext, name: &CStr, f: JSCFunction, length: c_int) {
    unsafe {
        let global = JS_GetGlobalObject(ctx);
        let f = JS_NewCFunction2(ctx, f, name.as_ptr(), length, JS_CFUNC_generic, 0);
        JS_SetPropertyStr(ctx, global, name.as_ptr(), f);
        JS_FreeValue(ctx, global);
    }
}

/// A runtime with the switches set, and a context with the test's host functions; the test expects
/// the kernel to run where it can if `applies`.
unsafe fn new_runtime(
    inlining: bool,
    kernels: bool,
    applies: bool,
) -> (*mut JSRuntime, *mut JSContext) {
    unsafe {
        let rt = JS_NewRuntime();
        JS_SetCallInlining(rt, inlining as c_int);
        JS_SetNativeKernels(rt, kernels as c_int);
        let ctx = JS_NewContext(rt);
        define(ctx, c"kernelRuns", Some(kernel_runs), 0);
        define(ctx, c"withStackLimit", Some(with_stack_limit), 2);
        #[cfg(feature = "debugger")]
        {
            JS_SetBreakpointHandler(rt, Some(debugger::breakpoint_handler), std::ptr::null_mut());
            define(ctx, c"setBreakpoint", Some(debugger::set_breakpoint), 2);
            define(ctx, c"clearBreakpoint", Some(debugger::clear_breakpoint), 2);
            define(ctx, c"frameHooks", Some(debugger::frame_hooks), 1);
        }
        let global = JS_GetGlobalObject(ctx);
        JS_SetPropertyStr(
            ctx,
            global,
            c"KERNEL_APPLIES".as_ptr(),
            JS_NewBool(ctx, applies as c_int),
        );
        JS_FreeValue(ctx, global);
        (rt, ctx)
    }
}

/// The string of `v`, or of the pending exception if `v` is one; frees `v`.
unsafe fn string_of(ctx: *mut JSContext, mut v: JSValue) -> String {
    unsafe {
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

/// Compiles the test, then runs `between(rt)`, then runs the test; returns the cases whose kernel
/// runs were not as expected, the results, and how many times a kernel ran.
unsafe fn run_with(
    rt: *mut JSRuntime,
    ctx: *mut JSContext,
    between: impl FnOnce(*mut JSRuntime),
) -> (String, String, u64) {
    let src = CString::new(SOURCE).unwrap();
    unsafe {
        let f = JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"native_kernels.js".as_ptr(),
            (JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY) as c_int,
        );
        assert_ne!(f.tag(), JS_TAG_EXCEPTION, "{}", string_of(ctx, f));
        between(rt);
        let out = string_of(ctx, JS_EvalFunction(ctx, f));
        let runs = JS_GetNativeKernelRuns(rt);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        let (unexpected, results) = out.split_once('|').unwrap_or_else(|| panic!("{out}"));
        (unexpected.to_owned(), results.to_owned(), runs)
    }
}

unsafe fn run(inlining: bool, kernels: bool, applies: bool) -> (String, String, u64) {
    unsafe {
        let (rt, ctx) = new_runtime(inlining, kernels, applies);
        run_with(rt, ctx, |_| ())
    }
}

/// The kernel takes only code whose calls of the helpers were inlined: with call inlining off it
/// never runs.
#[test]
fn native_kernels() {
    for inlining in [true, false] {
        // inlined calls give process() other variables, and a frame of another size
        let (_, base, _) = unsafe { run(inlining, false, false) };
        for kernels in [true, false] {
            let applies = inlining && kernels;
            let (unexpected, results, runs) = unsafe { run(inlining, kernels, applies) };
            assert_eq!(unexpected, "", "inlining {inlining}, kernels {kernels}");
            assert_eq!(results, base, "inlining {inlining}, kernels {kernels}");
            assert_eq!(runs > 0, applies, "inlining {inlining}: {runs} runs");
        }
    }
}

/// The kernel is chosen when the code is compiled, and runs only while the switch is on.
#[test]
fn native_kernels_switch_at_run_time() {
    // one way of calling for all runs: the stack limits of the test count from the frame that
    // made the runtime
    let run = |compiled: bool, running: bool| unsafe {
        let (rt, ctx) = new_runtime(true, compiled, false);
        run_with(rt, ctx, |rt| JS_SetNativeKernels(rt, running as c_int))
    };
    let (_, base, _) = run(false, false);
    for (compiled, running) in [(true, false), (false, true)] {
        let (unexpected, results, runs) = run(compiled, running);
        assert_eq!(unexpected, "", "compiled {compiled}, running {running}");
        assert_eq!(results, base, "compiled {compiled}, running {running}");
        assert_eq!(runs, 0, "compiled {compiled}, running {running}");
    }
}

/// While a debugger records statement positions, no kernel is chosen.
#[cfg(feature = "debugger")]
#[test]
fn native_kernels_debugger() {
    let [(_, base, _), (unexpected, results, runs)] = [false, true].map(|kernels| unsafe {
        let (rt, ctx) = new_runtime(true, kernels, false);
        JS_SetDebuggerPositions(rt, 1);
        run_with(rt, ctx, |_| ())
    });
    assert_eq!(unexpected, "");
    assert_eq!(results, base);
    assert_eq!(runs, 0);
}

/// The string of what `src` gives, or of the exception it throws.
unsafe fn eval(ctx: *mut JSContext, src: &str) -> String {
    let src = CString::new(src).unwrap();
    unsafe {
        let v = JS_Eval(
            ctx,
            src.as_ptr(),
            src.as_bytes().len(),
            c"driver.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        string_of(ctx, v)
    }
}

/// What the interrupt handler does at the poll `at` after `arm()`: terminate the script, make
/// the stack limit unreachable until the next poll, or turn the kernels off.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Terminate,
    Overflow,
    SwitchOff,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// The handler is called every 10000 polls and does nothing.
    Off,
    /// The handler asks to be called again at the next poll, so that it is called at every one.
    Waiting,
    /// As `Waiting`, counting the polls since `arm()`.
    Counting,
}

struct Polls {
    phase: std::cell::Cell<Phase>,
    count: std::cell::Cell<u32>,
    at: std::cell::Cell<u32>,
    action: std::cell::Cell<Action>,
    fired: std::cell::Cell<bool>,
}

thread_local! {
    static POLLS: Polls = const {
        Polls {
            phase: std::cell::Cell::new(Phase::Off),
            count: std::cell::Cell::new(0),
            at: std::cell::Cell::new(0),
            action: std::cell::Cell::new(Action::Terminate),
            fired: std::cell::Cell::new(false),
        }
    };
}

unsafe extern "C" fn interrupt_handler(
    rt: *mut JSRuntime,
    _opaque: *mut std::ffi::c_void,
) -> c_int {
    POLLS.with(|p| match p.phase.get() {
        Phase::Off => 0,
        Phase::Waiting => -1,
        Phase::Counting => {
            let n = p.count.get() + 1;
            p.count.set(n);
            if n == p.at.get() {
                p.fired.set(true);
                match p.action.get() {
                    Action::Terminate => {
                        p.phase.set(Phase::Off);
                        return 1;
                    }
                    Action::Overflow => unsafe { JS_SetMaxStackSize(rt, 1) },
                    Action::SwitchOff => unsafe { JS_SetNativeKernels(rt, 0) },
                }
            } else if n > p.at.get() {
                unsafe { JS_SetMaxStackSize(rt, STACK_SIZE) };
                p.phase.set(Phase::Waiting);
            }
            -1
        }
    })
}

/// `counted(f, this, ...args)`: the call, its polls counted.
unsafe extern "C" fn counted(
    ctx: *mut JSContext,
    _this: JSValue,
    argc: c_int,
    argv: *mut JSValue,
) -> JSValue {
    POLLS.with(|p| {
        p.phase.set(Phase::Counting);
        p.count.set(0);
    });
    unsafe {
        let ret = JS_Call(ctx, *argv, *argv.add(1), argc - 2, argv.add(2));
        POLLS.with(|p| {
            if p.phase.get() == Phase::Counting {
                p.phase.set(Phase::Waiting);
            }
        });
        JS_SetMaxStackSize(JS_GetRuntime(ctx), STACK_SIZE);
        ret
    }
}

/// `pollCount()`: the polls of the last `counted()` call.
unsafe extern "C" fn poll_count(
    ctx: *mut JSContext,
    _this: JSValue,
    _argc: c_int,
    _argv: *mut JSValue,
) -> JSValue {
    unsafe { JS_NewInt32(ctx, POLLS.with(|p| p.count.get()) as i32) }
}

/// `repeat` first calls of process() with `action` at their poll `at`, then another call: the last
/// first call's state or exception, the kernel runs of the other call and its state; and whether
/// the action was taken. The first calls are the first the kernel can take in the runtime, so it
/// checks itself in them until a check passes.
fn first_call_with(action: Action, at: u32, repeat: u32) -> (String, bool) {
    let (out, fired, _) = first_calls(action, at, repeat);
    (out, fired)
}

/// As `first_call_with`, and the kernel runs of the first calls.
fn first_calls(action: Action, at: u32, repeat: u32) -> (String, bool, String) {
    const DRIVER: &str = "(function () {
      const { Sha256, createView, state, block } = globalThis.NK;
      const view = createView(block);
      let first;
      for (let i = 0; i < REPEAT; i++) {
        try {
          const h = new Sha256();
          counted(h.process, h, view, 0);
          first = state(h);
        } catch (e) {
          first = 'threw ' + e;
        }
      }
      const before = kernelRuns();
      globalThis.FIRST_RUNS = before;
      const h = new Sha256();
      h.process(view, 0);
      return first + '|' + (kernelRuns() - before) + '|' + state(h);
    })()";
    unsafe {
        let (rt, ctx) = new_runtime(true, true, true);
        JS_SetMaxStackSize(rt, STACK_SIZE);
        define(ctx, c"counted", Some(counted), 4);
        define(ctx, c"pollCount", Some(poll_count), 0);
        POLLS.with(|p| {
            p.phase.set(Phase::Waiting);
            p.at.set(at);
            p.action.set(action);
            p.fired.set(false);
        });
        JS_SetInterruptHandler(rt, Some(interrupt_handler), std::ptr::null_mut());
        assert_eq!(eval(ctx, "globalThis.NK_LIBRARY_ONLY = true"), "true");
        assert_eq!(eval(ctx, SOURCE), "library");
        eval(ctx, &format!("globalThis.REPEAT = {repeat}"));
        let out = eval(ctx, DRIVER);
        let first_runs = eval(ctx, "globalThis.FIRST_RUNS");
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        (out, POLLS.with(|p| p.fired.get()), first_runs)
    }
}

/// A termination requested at any poll of the first call, the kernel's check of itself included,
/// terminates the script.
#[test]
fn native_kernels_terminated_anywhere() {
    let (normal, _) = first_call_with(Action::Terminate, 0, 1);
    let mut at = 1;
    loop {
        let (out, fired) = first_call_with(Action::Terminate, at, 1);
        if !fired {
            assert_eq!(out, normal, "terminated at poll {at}");
            break;
        }
        assert_eq!(out, "InternalError: interrupted", "terminated at poll {at}");
        at += 1;
    }
    assert!(at > 200, "{at} polls");
}

/// A stack overflow at any poll of the first call leaves the kernel on for the next calls. In the
/// kernel's check of itself, it is dropped and the bytecode runs, so that the first call throws
/// only where its own frame or set() overflows.
#[test]
fn native_kernels_overflow_anywhere() {
    let (normal, _) = first_call_with(Action::Overflow, 0, 1);
    let (state, rest) = normal.split_once('|').unwrap();
    let mut thrown = 0;
    let mut at = 1;
    loop {
        let (out, fired) = first_call_with(Action::Overflow, at, 1);
        if !fired {
            break;
        }
        let (first, second) = out
            .split_once('|')
            .unwrap_or_else(|| panic!("overflow at poll {at}: {out}"));
        if first != state {
            assert_eq!(
                first, "threw InternalError: stack overflow",
                "overflow at poll {at}"
            );
            thrown += 1;
        }
        assert_eq!(second, rest, "overflow at poll {at}");
        at += 1;
    }
    assert!(at > 200, "{at} polls");
    assert!(thrown <= 2, "{thrown} first calls threw");
}

/// Each function with the kernel is checked by itself: the first call of the library's
/// process(), and that of the same code compiled again, run the bytecode twice more, which
/// polls; their later calls poll a few times.
#[test]
fn native_kernels_checked_per_function() {
    const DRIVER: &str = "(function () {
      const { Sha256, createView, block, variant } = globalThis.NK;
      const view = createView(block);
      const polls = (h) => { counted(h.process, h, view, 0); return pollCount(); };
      const copy = variant({}).Hash;
      const before = kernelRuns();
      const counts = [polls(new Sha256()), polls(new Sha256()), polls(new copy()), polls(new copy())];
      return counts.join(',') + '|' + (kernelRuns() - before);
    })()";
    unsafe {
        let (rt, ctx) = new_runtime(true, true, true);
        define(ctx, c"counted", Some(counted), 4);
        define(ctx, c"pollCount", Some(poll_count), 0);
        POLLS.with(|p| {
            p.phase.set(Phase::Waiting);
            p.at.set(u32::MAX);
        });
        JS_SetInterruptHandler(rt, Some(interrupt_handler), std::ptr::null_mut());
        assert_eq!(eval(ctx, "globalThis.NK_LIBRARY_ONLY = true"), "true");
        assert_eq!(eval(ctx, SOURCE), "library");
        let out = eval(ctx, DRIVER);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        let (counts, runs) = out.split_once('|').unwrap_or_else(|| panic!("{out}"));
        assert_eq!(runs, "4", "{out}");
        let counts: Vec<u32> = counts.split(',').map(|n| n.parse().unwrap()).collect();
        assert!(counts[0] > 200 && counts[2] > 200, "first calls: {out}");
        assert!(counts[1] < 20 && counts[3] < 20, "later calls: {out}");
    }
}

/// The kernels turned off at a poll of the first call: the kernel does not run in that call if
/// it was still to run, also when the poll is one of its check of itself.
#[test]
fn native_kernels_switched_off_anywhere() {
    let (normal, _, runs) = first_calls(Action::SwitchOff, 0, 1);
    assert_eq!(runs, "1");
    let state = normal.split_once('|').unwrap().0;
    let mut ran = 0;
    let mut at = 1;
    loop {
        let (out, fired, runs) = first_calls(Action::SwitchOff, at, 1);
        if !fired {
            break;
        }
        assert_eq!(out.split_once('|').unwrap().0, state, "off at poll {at}");
        // only the polls after the kernel's work: those of the call of set()
        if runs != "0" {
            ran += 1;
        }
        at += 1;
    }
    assert!(at > 200, "{at} polls");
    assert!(ran <= 4, "the kernel ran in {ran} first calls");
}

/// After four checks that failed without a result (a stack overflow at the second poll, where the
/// check calls the bytecode), the kernel is off for the runtime.
#[test]
fn native_kernels_failed_checks_bounded() {
    let (normal, _) = first_call_with(Action::Overflow, 0, 1);
    let (state, rest) = normal.split_once('|').unwrap();
    let (out, _) = first_call_with(Action::Overflow, 2, 3);
    assert_eq!(out, normal);
    let (out, _) = first_call_with(Action::Overflow, 2, 4);
    assert_eq!(
        out,
        format!("{state}|0|{}", rest.split_once('|').unwrap().1)
    );
}

/// A debugger sees the kernel's instruction as one that changes state outside the frame (it writes
/// SHA256_W) and that calls nothing: the call of set() after it is the bytecode's.
#[cfg(feature = "debugger")]
#[test]
fn native_kernels_debugger_view() {
    unsafe extern "C" fn collect(opaque: *mut std::ffi::c_void, pc: u32) -> c_int {
        unsafe { (*(opaque as *mut Vec<u32>)).push(pc) };
        0
    }
    unsafe {
        let (rt, ctx) = new_runtime(true, true, true);
        assert_eq!(eval(ctx, "globalThis.NK_LIBRARY_ONLY = true"), "true");
        assert_eq!(eval(ctx, SOURCE), "library");
        let src = c"NK.Sha256.prototype.process";
        let f = JS_Eval(
            ctx,
            src.as_ptr(),
            src.count_bytes(),
            c"view.js".as_ptr(),
            JS_EVAL_TYPE_GLOBAL as c_int,
        );
        let script = JS_GetFunctionScript(f);
        let mut offsets: Vec<u32> = Vec::new();
        JS_IterateScriptEffectfulOffsets(
            rt,
            script,
            Some(collect),
            &mut offsets as *mut Vec<u32> as *mut std::ffi::c_void,
        );
        assert_eq!(offsets.first(), Some(&0));
        let mut argc = 0;
        assert_eq!(JS_GetScriptCall(rt, script, 0, &mut argc), JS_CALL_NONE);
        JS_FreeValue(ctx, f);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
    }
}
