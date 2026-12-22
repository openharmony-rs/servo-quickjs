/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the compiler's switches of a runtime (call inlining, patch Q85; native kernels,
//! patch Q86) hold for all code compiled for it: in its realms when the code is compiled (stencils,
//! eval and `Function`), in a runtime of its own (stencils compiled outside a realm, frontend
//! contexts created on its thread, also when they compile on another thread), and a stencil's
//! source compiled again takes the switches of its first compilation. The bytecode keeps the
//! decision; a native kernel runs only while the switch is on. A frontend context created on a
//! thread without a runtime takes those a new runtime starts with (`QJS_CALL_INLINING`,
//! `QJS_NATIVE_KERNELS`).

use std::mem::MaybeUninit;
use std::process::Command;
use std::ptr;
use std::sync::OnceLock;

use mozjs::context::JSContext;
use mozjs::glue::CompileGlobalScriptToStencil_C;
use mozjs::jsval::{JSVal, UndefinedValue};
use mozjs::offthread::FrontendContext;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    InstantiateGlobalStencil, InstantiateModuleStencil, JS_ExecuteScript, ModuleEvaluate,
    ModuleLink,
};
use mozjs::rust::{
    transform_str_to_source_text, CompileOptionsWrapper, OwningCompileOptionsWrapper, Runtime,
    Stencil,
};

mod stencil_common;
use stencil_common::{
    compile, compile_in_own_runtime, decode, encode, encode_on_another_thread, engine, evaluate,
    instantiate_options, new_global,
};
#[cfg(feature = "debugger")]
use stencil_common::{debug, evaluate_in, new_debugger_global};

/// Whether the call of `mix` was inlined: its frame is missing from the stack.
const PROBE: &str = "(function () {
  'use strict';
  function mix(a, b) {
    return a + b;
  }
  try {
    mix(1n, 1);
  } catch (e) {
    return !e.stack.includes('at mix');
  }
  return 'no exception';
})()";

/// The SHA-256 of servo-quickjs's kernel test, whose value is `|<results>` here (the results the
/// same with the kernel or without).
const KERNEL: &str = include_str!("../../servo-quickjs/tests/native_kernels.js");

#[derive(Clone, Copy, Debug)]
enum Path {
    /// `CompileGlobalScriptToStencil` in a realm: compiled there at once.
    ScriptInRealm,
    /// `CompileModuleScriptToStencil` in a realm.
    ModuleInRealm,
    /// `CompileGlobalScriptToStencil` before any realm is entered: in a runtime of its own.
    ScriptOutsideRealm,
    /// `CompileModuleScriptToStencil` before any realm is entered.
    ModuleOutsideRealm,
    /// `CompileGlobalScriptToStencil_C` with a frontend context created on the runtime's thread.
    FrontendContext,
    /// The same, compiling on another thread, as `mozjs::offthread` does.
    FrontendContextOffThread,
    /// A script compiled in a realm, encoded from its code, decoded and instantiated.
    ScriptEncoded,
    /// A script compiled in a realm, encoded on another thread, which compiles its source again.
    ScriptRecompiled,
    /// The same for a module.
    ModuleRecompiled,
}

const PATHS: [Path; 9] = [
    Path::ScriptInRealm,
    Path::ModuleInRealm,
    Path::ScriptOutsideRealm,
    Path::ModuleOutsideRealm,
    Path::FrontendContext,
    Path::FrontendContextOffThread,
    Path::ScriptEncoded,
    Path::ScriptRecompiled,
    Path::ModuleRecompiled,
];

impl Path {
    fn module(self) -> bool {
        matches!(
            self,
            Path::ModuleInRealm | Path::ModuleOutsideRealm | Path::ModuleRecompiled
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct Switches {
    inlining: bool,
    kernels: bool,
}

/// Call inlining as given, the native kernels off.
fn inlining(on: bool) -> Switches {
    Switches {
        inlining: on,
        kernels: false,
    }
}

/// Call inlining on, the native kernels as given.
fn kernels(on: bool) -> Switches {
    Switches {
        inlining: true,
        kernels: on,
    }
}

unsafe fn set(cx: &mut JSContext, switches: Switches) {
    mozjs::quickjs::set_call_inlining(cx.raw_cx(), switches.inlining);
    mozjs::quickjs::set_native_kernels(cx.raw_cx(), switches.kernels);
}

fn options(cx: &mut JSContext) -> CompileOptionsWrapper {
    CompileOptionsWrapper::new(cx, c"switches.js".to_owned(), 1)
}

/// Compiles `source` on another thread with a frontend context created on this one.
fn compile_off_thread(options: &CompileOptionsWrapper, source: &str) -> Stencil {
    let fc = FrontendContext::new();
    let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
    let source = source.to_owned();
    let stencil = std::thread::spawn(move || unsafe {
        let mut text = transform_str_to_source_text(&source);
        let mut stencil = MaybeUninit::uninit();
        CompileGlobalScriptToStencil_C(*fc, owning.read_only(), &mut text, stencil.as_mut_ptr());
        Stencil::from_raw(stencil.assume_init())
    })
    .join()
    .unwrap();
    assert!(!stencil.is_null(), "compiling failed");
    stencil
}

fn compile_along(cx: &mut JSContext, path: Path, source: &str) -> Stencil {
    let options = options(cx);
    match path {
        Path::FrontendContext => compile_in_own_runtime(&options, source, false),
        Path::FrontendContextOffThread => compile_off_thread(&options, source),
        _ => compile(cx, &options, source, path.module()),
    }
}

fn to_string(cx: &mut JSContext, value: JSVal) -> String {
    unsafe {
        mozjs::conversions::jsstr_to_string(cx, ptr::NonNull::new(value.to_string()).unwrap())
    }
}

/// Instantiates the stencil in the current realm, through an encoding where `path` says so, runs
/// it and returns `String(globalThis.result)`.
fn run(cx: &mut JSContext, stencil: Stencil, path: Path) -> String {
    let options = options(cx);
    let stencil = match path {
        Path::ScriptEncoded => {
            let bytes = encode(cx, *stencil).unwrap();
            decode(cx, &options, &bytes).unwrap()
        }
        Path::ScriptRecompiled | Path::ModuleRecompiled => {
            decode(cx, &options, &encode_on_another_thread(&stencil)).unwrap()
        }
        _ => stencil,
    };
    let instantiate = instantiate_options(&options);
    unsafe {
        if path.module() {
            rooted!(&in(cx) let module = InstantiateModuleStencil(cx, &instantiate, *stencil, ptr::null_mut()));
            assert!(!module.is_null());
            assert!(ModuleLink(cx, module.handle()));
            rooted!(&in(cx) let mut promise = UndefinedValue());
            assert!(ModuleEvaluate(cx, module.handle(), promise.handle_mut()));
        } else {
            rooted!(&in(cx) let script = InstantiateGlobalStencil(cx, &instantiate, *stencil, ptr::null_mut()));
            assert!(!script.is_null());
            rooted!(&in(cx) let mut rval = UndefinedValue());
            assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
        }
    }
    let result = evaluate(cx, "String(globalThis.result)");
    to_string(cx, result)
}

/// Compiles `source` along `path` in a new runtime with the switches `compiled`, runs it with the
/// switches `running`, and returns `globalThis.result` and how many times a kernel ran.
fn compile_and_run(
    path: Path,
    source: &str,
    compiled: Switches,
    running: Switches,
) -> (String, u64) {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe { set(cx, compiled) };
    let outside = matches!(path, Path::ScriptOutsideRealm | Path::ModuleOutsideRealm)
        .then(|| compile_along(cx, path, source));
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    let stencil = match outside {
        Some(stencil) => stencil,
        None => compile_along(cx, path, source),
    };
    unsafe { set(cx, running) };
    let result = run(cx, stencil, path);
    (result, unsafe {
        mozjs::quickjs::native_kernel_runs(cx.raw_cx())
    })
}

fn inlining_source() -> String {
    format!("globalThis.result = {PROBE};")
}

fn kernel_source() -> String {
    format!("globalThis.result = {KERNEL}")
}

/// The kernel test's library alone, as `NK`; `globalThis.result` is "library".
fn library_source() -> String {
    format!("globalThis.NK_LIBRARY_ONLY = true; {}", kernel_source())
}

/// How many times a kernel ran hashing one block with the library compiled last.
fn block_runs(cx: &mut JSContext) -> u64 {
    let before = unsafe { mozjs::quickjs::native_kernel_runs(cx.raw_cx()) };
    evaluate(cx, "new NK.Sha256().process(NK.createView(NK.block), 0)");
    unsafe { mozjs::quickjs::native_kernel_runs(cx.raw_cx()) - before }
}

/// The results of the kernel test, which are the same with the kernel or without.
fn kernel_results(result: &str) -> &str {
    result
        .strip_prefix('|')
        .unwrap_or_else(|| panic!("{}", &result[..result.len().min(200)]))
}

/// The results of the kernel test compiled and run in a realm with the kernels off.
fn kernel_base() -> &'static str {
    static BASE: OnceLock<String> = OnceLock::new();
    BASE.get_or_init(|| {
        let off = kernels(false);
        let (result, _) = compile_and_run(Path::ScriptInRealm, &kernel_source(), off, off);
        kernel_results(&result).to_owned()
    })
}

/// The bytecode of every path is compiled with the switch the runtime had when the stencil was
/// compiled, also when its source is compiled again after the switch changed, and keeps it.
#[test]
fn every_stencil_follows_the_call_inlining_switch_it_was_compiled_with() {
    let source = inlining_source();
    for path in PATHS {
        for compiled in [true, false] {
            for running in [true, false] {
                let (inlined, _) =
                    compile_and_run(path, &source, inlining(compiled), inlining(running));
                assert_eq!(
                    inlined,
                    compiled.to_string(),
                    "{path:?}, compiled {compiled}, run {running}"
                );
            }
        }
    }
}

/// A kernel is matched when the code is compiled, as every path compiles it, with the switch the
/// runtime had then, and runs only while the switch is on.
#[test]
fn every_stencil_follows_the_native_kernels_switch_it_was_compiled_with() {
    let source = kernel_source();
    for path in PATHS {
        for compiled in [true, false] {
            for running in [true, false] {
                let (result, runs) =
                    compile_and_run(path, &source, kernels(compiled), kernels(running));
                let what = format!("{path:?}, compiled {compiled}, run {running}");
                assert_eq!(kernel_results(&result), kernel_base(), "{what}");
                assert_eq!(runs > 0, compiled && running, "{what}: {runs} runs");
            }
        }
    }
}

/// A stencil compiled with a context while a breakpoint is kept on a script after the last debuggee
/// went, in which QuickJS inlines nothing and matches no kernel, has the bytecode that compiling
/// its source again gives.
#[cfg(feature = "debugger")]
#[test]
fn stencils_compiled_while_a_breakpoint_is_kept() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe { set(cx, kernels(true)) };
    let debugger = new_debugger_global(cx);
    rooted!(&in(cx) let debuggee = new_global(cx));
    debug(cx, debugger, debuggee.get());
    evaluate_in(
        cx,
        debugger,
        "var held; dbg.onNewScript = (s) => { held = s; };
         dbg.addDebuggee(debuggee).executeInGlobal('1 + 1');
         dbg.removeAllDebuggees();
         held.setBreakpoint(0, {});",
    );
    let mut realm = AutoRealm::new_from_handle(cx, debuggee.handle());
    let cx = &mut *realm;
    let options = options(cx);
    for source in [inlining_source(), library_source()] {
        for module in [false, true] {
            let stencil = compile(cx, &options, &source, module);
            let live = encode(cx, *stencil).unwrap();
            let again = encode(cx, *compile_in_own_runtime(&options, &source, module)).unwrap();
            let sizes = format!("module={module}: {} and {} bytes", live.len(), again.len());
            assert!(live == again, "{sizes}");
        }
    }
}

fn compile_with(fc: &FrontendContext, options: &CompileOptionsWrapper, source: &str) -> Stencil {
    let mut text = transform_str_to_source_text(source);
    let stencil = unsafe {
        let mut stencil = MaybeUninit::uninit();
        CompileGlobalScriptToStencil_C(**fc, options.ptr, &mut text, stencil.as_mut_ptr());
        Stencil::from_raw(stencil.assume_init())
    };
    assert!(!stencil.is_null());
    stencil
}

/// A frontend context takes the switches of its thread's runtime when it is created.
#[test]
fn frontend_contexts_take_the_switches_they_were_created_with() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    let options = options(cx);
    for on in [true, false] {
        unsafe { set(cx, inlining(on)) };
        let fc = FrontendContext::new();
        unsafe { set(cx, inlining(!on)) };
        let stencil = compile_with(&fc, &options, &inlining_source());
        assert_eq!(run(cx, stencil, Path::FrontendContext), on.to_string());
        unsafe { set(cx, kernels(on)) };
        let fc = FrontendContext::new();
        unsafe { set(cx, kernels(!on)) };
        let stencil = compile_with(&fc, &options, &library_source());
        unsafe { set(cx, kernels(true)) };
        assert_eq!(run(cx, stencil, Path::FrontendContext), "library");
        assert_eq!(block_runs(cx), on as u64, "kernels {on}");
    }
}

/// Code compiled with the kernels on keeps its match through an encoding written while they are
/// off: decoded and run with them on again, the kernel runs.
#[test]
fn a_match_written_with_the_switch_off_runs_when_it_is_on_again() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    let options = options(cx);
    unsafe { set(cx, kernels(true)) };
    let stencil = compile(cx, &options, &library_source(), false);
    unsafe { set(cx, kernels(false)) };
    let bytes = encode(cx, *stencil).unwrap();
    let stencil = decode(cx, &options, &bytes).unwrap();
    unsafe { set(cx, kernels(true)) };
    assert_eq!(run(cx, stencil, Path::ScriptInRealm), "library");
    assert_eq!(block_runs(cx), 1);
}

/// Code that indirect eval and `Function` compile follows the switches when they run, whatever the
/// code that calls them was compiled with.
#[test]
fn eval_and_function_follow_the_switch_when_they_run() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    unsafe { set(cx, inlining(true)) };
    evaluate(
        cx,
        &format!(
            "globalThis.viaEval = () => (0, eval)({PROBE:?});
             globalThis.viaFunction = () => Function('return ' + {PROBE:?})();"
        ),
    );
    for on in [false, true] {
        unsafe { set(cx, inlining(on)) };
        for call in ["viaEval()", "viaFunction()"] {
            let result = evaluate(cx, &format!("String({call})"));
            assert_eq!(to_string(cx, result), on.to_string(), "{call}");
        }
    }
    evaluate(
        cx,
        &format!(
            "globalThis.NK_LIBRARY_ONLY = true;
             globalThis.libraryViaEval = () => (0, eval)({KERNEL:?});
             globalThis.libraryViaFunction = () => Function({KERNEL:?})();"
        ),
    );
    for on in [false, true] {
        for call in ["libraryViaEval()", "libraryViaFunction()"] {
            unsafe { set(cx, kernels(on)) };
            evaluate(cx, call);
            unsafe { set(cx, kernels(true)) };
            assert_eq!(block_runs(cx), on as u64, "{call}");
        }
    }
}

/// Compiles `source` with a frontend context created and used on a thread without a runtime, runs
/// it in a new runtime with the switches `running`, and returns `globalThis.result` and how many
/// times a kernel ran.
fn compile_and_run_without_runtime(source: &str, running: Switches) -> (String, u64) {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe { set(cx, running) };
    let options = options(cx);
    let owning = OwningCompileOptionsWrapper::new_for_fc(&FrontendContext::new(), options.ptr);
    let source = source.to_owned();
    let stencil = std::thread::spawn(move || unsafe {
        let fc = FrontendContext::new();
        let mut text = transform_str_to_source_text(&source);
        let mut stencil = MaybeUninit::uninit();
        CompileGlobalScriptToStencil_C(*fc, owning.read_only(), &mut text, stencil.as_mut_ptr());
        Stencil::from_raw(stencil.assume_init())
    })
    .join()
    .unwrap();
    assert!(!stencil.is_null(), "compiling failed");
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let result = run(&mut realm, stencil, Path::FrontendContext);
    (result, unsafe {
        mozjs::quickjs::native_kernel_runs(realm.raw_cx())
    })
}

/// Whether the call of `mix` was inlined, compiled on a thread without a runtime and run with
/// inlining on.
fn inlined_without_runtime() -> String {
    compile_and_run_without_runtime(&inlining_source(), inlining(true)).0
}

/// Whether the kernel ran, compiled on a thread without a runtime and run with the kernels on.
fn kernel_without_runtime() -> bool {
    let (result, runs) = compile_and_run_without_runtime(&kernel_source(), kernels(true));
    assert_eq!(kernel_results(&result), kernel_base());
    runs > 0
}

/// The switches a new runtime starts with: call inlining and native kernels.
fn new_runtimes_switches() -> (bool, bool) {
    let mut runtime = Runtime::new(engine());
    unsafe {
        let cx = runtime.cx().raw_cx();
        (
            mozjs::quickjs::call_inlining(cx),
            mozjs::quickjs::native_kernels(cx),
        )
    }
}

fn env_on(var: &str) -> bool {
    std::env::var_os(var).is_some_and(|v| v == "1")
}

/// Runs the ignored test `name` in a child process with, of the two variables, only `vars` set,
/// which must get to its end (`passed`).
fn run_child(name: &str, vars: &[(&str, &str)]) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env_remove("QJS_CALL_INLINING")
        .env_remove("QJS_NATIVE_KERNELS")
        .envs(vars.iter().copied())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(&format!("{name} passed")),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn passed(name: &str) {
    println!("{name} passed");
}

/// A new runtime starts with inlining off, or on with `QJS_CALL_INLINING=1`, and a frontend
/// context on a thread without a runtime compiles as a new runtime would, whatever the runtime
/// that runs the code does.
#[test]
fn new_runtimes_and_frontend_contexts_without_runtime_take_qjs_call_inlining() {
    let on = env_on("QJS_CALL_INLINING");
    assert_eq!(new_runtimes_switches().0, on);
    assert_eq!(inlined_without_runtime(), on.to_string());
    run_child("call_inlining_child", &[("QJS_CALL_INLINING", "1")]);
}

#[test]
#[ignore = "run by new_runtimes_and_frontend_contexts_without_runtime_take_qjs_call_inlining with QJS_CALL_INLINING=1"]
fn call_inlining_child() {
    assert_eq!(new_runtimes_switches(), (true, false));
    assert_eq!(inlined_without_runtime(), "true");
    assert!(!kernel_without_runtime());
    passed("call_inlining_child");
}

/// The same for the native kernels and `QJS_NATIVE_KERNELS=1`; the kernel also needs call inlining.
#[test]
fn new_runtimes_and_frontend_contexts_without_runtime_take_qjs_native_kernels() {
    let on = env_on("QJS_NATIVE_KERNELS");
    assert_eq!(new_runtimes_switches().1, on);
    assert_eq!(kernel_without_runtime(), on && env_on("QJS_CALL_INLINING"));
    run_child(
        "native_kernels_child",
        &[("QJS_NATIVE_KERNELS", "1"), ("QJS_CALL_INLINING", "1")],
    );
}

#[test]
#[ignore = "run by new_runtimes_and_frontend_contexts_without_runtime_take_qjs_native_kernels with QJS_NATIVE_KERNELS=1 and QJS_CALL_INLINING=1"]
fn native_kernels_child() {
    assert_eq!(new_runtimes_switches(), (true, true));
    assert!(kernel_without_runtime());
    passed("native_kernels_child");
}
