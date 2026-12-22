/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the compiler's switches of a runtime (call inlining, patch Q85) hold for all code
//! compiled for it: in its realms when the code is compiled (stencils, eval and `Function`), in a
//! runtime of its own (stencils compiled outside a realm, frontend contexts created on its thread,
//! also when they compile on another thread), and a stencil's source compiled again takes the
//! switches of its first compilation. The bytecode keeps the decision. A frontend context created
//! on a thread without a runtime takes those a new runtime starts with (`QJS_CALL_INLINING`).

use std::mem::MaybeUninit;
use std::process::Command;
use std::ptr;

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

unsafe fn set(cx: &mut JSContext, inlining: bool) {
    mozjs::quickjs::set_call_inlining(cx.raw_cx(), inlining);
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

/// Compiles `source` along `path` in a new runtime whose call inlining is `compiled`, runs it with
/// the switch `running`, and returns `globalThis.result`.
fn compile_and_run(path: Path, source: &str, compiled: bool, running: bool) -> String {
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
    run(cx, stencil, path)
}

fn inlining_source() -> String {
    format!("globalThis.result = {PROBE};")
}

/// The bytecode of every path is compiled with the switch the runtime had when the stencil was
/// compiled, also when its source is compiled again after the switch changed, and keeps it.
#[test]
fn every_stencil_follows_the_call_inlining_switch_it_was_compiled_with() {
    let source = inlining_source();
    for path in PATHS {
        for compiled in [true, false] {
            for running in [true, false] {
                assert_eq!(
                    compile_and_run(path, &source, compiled, running),
                    compiled.to_string(),
                    "{path:?}, compiled {compiled}, run {running}"
                );
            }
        }
    }
}

/// A stencil compiled with a context while a breakpoint is kept on a script after the last debuggee
/// went, in which QuickJS inlines nothing, has the bytecode that compiling its source again gives.
#[cfg(feature = "debugger")]
#[test]
fn stencils_compiled_while_a_breakpoint_is_kept() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe { set(cx, true) };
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
    let source = inlining_source();
    for module in [false, true] {
        let stencil = compile(cx, &options, &source, module);
        let live = encode(cx, *stencil).unwrap();
        let again = encode(cx, *compile_in_own_runtime(&options, &source, module)).unwrap();
        let sizes = format!("module={module}: {} and {} bytes", live.len(), again.len());
        assert!(live == again, "{sizes}");
    }
}

/// A frontend context takes the switch of its thread's runtime when it is created.
#[test]
fn frontend_contexts_take_the_switch_they_were_created_with() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    let options = options(cx);
    let source = inlining_source();
    for inlining in [true, false] {
        unsafe { set(cx, inlining) };
        let fc = FrontendContext::new();
        unsafe { set(cx, !inlining) };
        let mut text = transform_str_to_source_text(&source);
        let stencil = unsafe {
            let mut stencil = MaybeUninit::uninit();
            CompileGlobalScriptToStencil_C(*fc, options.ptr, &mut text, stencil.as_mut_ptr());
            Stencil::from_raw(stencil.assume_init())
        };
        assert!(!stencil.is_null());
        assert_eq!(
            run(cx, stencil, Path::FrontendContext),
            inlining.to_string()
        );
    }
}

/// Code that indirect eval and `Function` compile follows the switch when they run, whatever the
/// code that calls them was compiled with.
#[test]
fn eval_and_function_follow_the_switch_when_they_run() {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    unsafe { set(cx, true) };
    evaluate(
        cx,
        &format!(
            "globalThis.viaEval = () => (0, eval)({PROBE:?});
             globalThis.viaFunction = () => Function('return ' + {PROBE:?})();"
        ),
    );
    for inlining in [false, true] {
        unsafe { set(cx, inlining) };
        for call in ["viaEval()", "viaFunction()"] {
            let result = evaluate(cx, &format!("String({call})"));
            assert_eq!(to_string(cx, result), inlining.to_string(), "{call}");
        }
    }
}

/// Compiles `PROBE` with a frontend context created and used on a thread without a runtime, runs it
/// in a runtime with inlining on, and returns whether the call was inlined.
fn inlined_without_runtime() -> String {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe { set(cx, true) };
    let options = options(cx);
    let owning = OwningCompileOptionsWrapper::new_for_fc(&FrontendContext::new(), options.ptr);
    let stencil = std::thread::spawn(move || unsafe {
        let fc = FrontendContext::new();
        let source = inlining_source();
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
    run(&mut realm, stencil, Path::FrontendContext)
}

/// Runs the ignored test `name` in a child process with `var` set to `value`, which must get to
/// its end (`passed`).
fn run_child(name: &str, var: &str, value: &str) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env(var, value)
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

fn starts_with_call_inlining() -> bool {
    let mut runtime = Runtime::new(engine());
    unsafe { mozjs::quickjs::call_inlining(runtime.cx().raw_cx()) }
}

/// A new runtime starts with inlining off, or on with `QJS_CALL_INLINING=1`, and a frontend
/// context on a thread without a runtime compiles as a new runtime would, whatever the runtime
/// that runs the code does.
#[test]
fn new_runtimes_and_frontend_contexts_without_runtime_take_qjs_call_inlining() {
    let on = std::env::var_os("QJS_CALL_INLINING").is_some_and(|v| v == "1");
    assert_eq!(starts_with_call_inlining(), on);
    assert_eq!(inlined_without_runtime(), on.to_string());
    run_child("call_inlining_child", "QJS_CALL_INLINING", "1");
}

#[test]
#[ignore = "run by new_runtimes_and_frontend_contexts_without_runtime_take_qjs_call_inlining with QJS_CALL_INLINING=1"]
fn call_inlining_child() {
    assert!(starts_with_call_inlining());
    assert_eq!(inlined_without_runtime(), "true");
    passed("call_inlining_child");
}
