/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the compiler's switches of a runtime (call inlining, patch Q85; native kernels,
//! patch Q86) also hold for code compiled for it in a runtime of its own: a script compiled outside
//! a realm, a module, a frontend context created on the runtime's thread. A frontend context
//! created on a thread without a runtime takes those a new runtime starts with
//! (`QJS_CALL_INLINING`, `QJS_NATIVE_KERNELS`). A native kernel is chosen when the code is compiled
//! and runs only while the switch is on.

use std::mem::MaybeUninit;
use std::process::Command;
use std::ptr;
use std::sync::OnceLock;

use mozjs::context::JSContext;
use mozjs::glue::CompileGlobalScriptToStencil_C;
use mozjs::jsapi::{InstantiateOptions, OnNewGlobalHookOption};
use mozjs::jsval::UndefinedValue;
use mozjs::offthread::FrontendContext;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CompileGlobalScriptToStencil, CompileModuleScriptToStencil, CurrentGlobalOrNull,
    InstantiateGlobalStencil, InstantiateModuleStencil, JS_ExecuteScript, JS_NewGlobalObject,
    ModuleEvaluate, ModuleLink,
};
use mozjs::rust::{
    evaluate_script, transform_str_to_source_text, CompileOptionsWrapper, JSEngine, JSEngineHandle,
    OwningCompileOptionsWrapper, RealmOptions, Runtime, Stencil, SIMPLE_GLOBAL_CLASS,
};

/// Sets `result` to whether the call of `mix` was inlined: its frame is missing from the stack.
const INLINING: &str = "globalThis.result = (function () {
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
})();";

/// The SHA-256 of servo-quickjs's kernel test, whose value is `|<results>` here (the results the
/// same with the kernel or without).
const KERNEL: &str = include_str!("../../servo-quickjs/tests/native_kernels.js");

#[derive(Clone, Copy, Debug)]
enum Path {
    /// `CompileGlobalScriptToStencil` in a realm: compiled in the runtime itself.
    ScriptInRealm,
    /// `CompileGlobalScriptToStencil` before any realm is entered.
    ScriptOutsideRealm,
    /// `CompileModuleScriptToStencil`.
    Module,
    /// `CompileGlobalScriptToStencil_C` with a frontend context created on the runtime's thread.
    FrontendContext,
}

const PATHS: [Path; 4] = [
    Path::ScriptInRealm,
    Path::ScriptOutsideRealm,
    Path::Module,
    Path::FrontendContext,
];

#[derive(Clone, Copy)]
struct Switches {
    inlining: bool,
    kernels: bool,
}

fn engine() -> JSEngineHandle {
    static ENGINE: OnceLock<JSEngineHandle> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let engine = JSEngine::init().unwrap();
            let handle = engine.handle();
            std::mem::forget(engine);
            handle
        })
        .clone()
}

fn instantiate_options(options: &CompileOptionsWrapper) -> InstantiateOptions {
    let base = unsafe { &(*options.ptr)._base };
    InstantiateOptions {
        skipFilenameValidation: base.skipFilenameValidation_,
        hideScriptFromDebugger: base.hideScriptFromDebugger_,
        deferDebugMetadata: base.deferDebugMetadata_,
        eagerDelazificationStrategy_: base.eagerDelazificationStrategy_,
        eagerBaselineStrategy_: base.eagerBaselineStrategy_,
    }
}

unsafe fn set(cx: &mut JSContext, switches: Switches) {
    mozjs::quickjs::set_call_inlining(cx.raw_cx(), switches.inlining);
    mozjs::quickjs::set_native_kernels(cx.raw_cx(), switches.kernels);
}

unsafe fn compile(cx: &mut JSContext, path: Path, source: &str) -> Stencil {
    let options = CompileOptionsWrapper::new(cx, c"switches.js".to_owned(), 1);
    let mut text = transform_str_to_source_text(source);
    let raw = match path {
        Path::ScriptInRealm | Path::ScriptOutsideRealm => {
            CompileGlobalScriptToStencil(cx, options.ptr, &mut text)
        }
        Path::Module => CompileModuleScriptToStencil(cx, options.ptr, &mut text),
        Path::FrontendContext => {
            let fc = mozjs::offthread::FrontendContext::new();
            let mut stencil = MaybeUninit::uninit();
            CompileGlobalScriptToStencil_C(*fc, options.ptr, &mut text, stencil.as_mut_ptr());
            stencil.assume_init()
        }
    };
    let stencil = Stencil::from_raw(raw);
    assert!(!stencil.is_null(), "{path:?}: compiling failed");
    stencil
}

/// Runs the stencil in the current realm and returns `String(globalThis.result)`.
unsafe fn run(cx: &mut JSContext, stencil: &Stencil, path: Path) -> String {
    let options = CompileOptionsWrapper::new(cx, c"switches.js".to_owned(), 1);
    let instantiate = instantiate_options(&options);
    if let Path::Module = path {
        rooted!(&in(cx) let module = InstantiateModuleStencil(cx, &instantiate, **stencil, ptr::null_mut()));
        assert!(!module.is_null());
        assert!(ModuleLink(cx, module.handle()));
        rooted!(&in(cx) let mut promise = UndefinedValue());
        assert!(ModuleEvaluate(cx, module.handle(), promise.handle_mut()));
    } else {
        rooted!(&in(cx) let script = InstantiateGlobalStencil(cx, &instantiate, **stencil, ptr::null_mut()));
        assert!(!script.is_null());
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
    }
    rooted!(&in(cx) let global = CurrentGlobalOrNull(cx));
    rooted!(&in(cx) let mut rval = UndefinedValue());
    let check = CompileOptionsWrapper::new(cx, c"check".to_owned(), 1);
    evaluate_script(
        cx,
        global.handle(),
        "String(globalThis.result)",
        rval.handle_mut(),
        check,
    )
    .unwrap();
    mozjs::conversions::jsstr_to_string(cx, ptr::NonNull::new(rval.get().to_string()).unwrap())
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
    unsafe {
        set(cx, compiled);
        let outside = matches!(path, Path::ScriptOutsideRealm).then(|| compile(cx, path, source));
        rooted!(&in(cx) let global = JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        let mut realm = AutoRealm::new_from_handle(cx, global.handle());
        let cx = &mut *realm;
        let stencil = match outside {
            Some(stencil) => stencil,
            None => compile(cx, path, source),
        };
        set(cx, running);
        let result = run(cx, &stencil, path);
        (result, mozjs::quickjs::native_kernel_runs(cx.raw_cx()))
    }
}

fn kernel_source() -> String {
    format!("globalThis.result = {KERNEL}")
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
        let off = Switches {
            inlining: true,
            kernels: false,
        };
        let (result, _) = compile_and_run(Path::ScriptInRealm, &kernel_source(), off, off);
        kernel_results(&result).to_owned()
    })
}

/// Compiles `source` with a frontend context created and used on a thread without a runtime, runs
/// it in a new runtime with the switches `running`, and returns `globalThis.result` and how many
/// times a kernel ran.
fn compile_and_run_without_runtime(source: &str, running: Switches) -> (String, u64) {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe {
        set(cx, running);
        let options = CompileOptionsWrapper::new(cx, c"switches.js".to_owned(), 1);
        let owning = OwningCompileOptionsWrapper::new_for_fc(&FrontendContext::new(), options.ptr);
        let source = source.to_owned();
        let stencil = std::thread::spawn(move || {
            let fc = FrontendContext::new();
            let mut text = transform_str_to_source_text(&source);
            let mut stencil = MaybeUninit::uninit();
            CompileGlobalScriptToStencil_C(
                *fc,
                owning.read_only(),
                &mut text,
                stencil.as_mut_ptr(),
            );
            Stencil::from_raw(stencil.assume_init())
        })
        .join()
        .unwrap();
        assert!(!stencil.is_null(), "compiling failed");
        rooted!(&in(cx) let global = JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        let mut realm = AutoRealm::new_from_handle(cx, global.handle());
        let cx = &mut *realm;
        let result = run(cx, &stencil, Path::FrontendContext);
        (result, mozjs::quickjs::native_kernel_runs(cx.raw_cx()))
    }
}

/// Whether the call of `mix` was inlined, compiled on a thread without a runtime and run with
/// inlining on.
fn inlined_without_runtime() -> String {
    let running = Switches {
        inlining: true,
        kernels: false,
    };
    compile_and_run_without_runtime(INLINING, running).0
}

/// Whether the kernel ran, compiled on a thread without a runtime and run with the kernels on.
fn kernel_without_runtime() -> bool {
    let running = Switches {
        inlining: true,
        kernels: true,
    };
    let (result, runs) = compile_and_run_without_runtime(&kernel_source(), running);
    assert_eq!(kernel_results(&result), kernel_base());
    runs > 0
}

/// Runs the ignored test `name` in a child process with `var` set to `value`.
fn run_child(name: &str, var: &str, value: &str) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env(var, value)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// On a thread without a runtime, a frontend context compiles as a new runtime would: with
/// inlining on, or off with `QJS_CALL_INLINING=0`, whatever the runtime that runs the code does.
#[test]
fn frontend_context_without_runtime_takes_a_new_runtimes_call_inlining_switch() {
    let on = std::env::var_os("QJS_CALL_INLINING").is_none_or(|v| v != "0");
    assert_eq!(inlined_without_runtime(), on.to_string());
    run_child(
        "frontend_context_without_runtime_call_inlining_child",
        "QJS_CALL_INLINING",
        "0",
    );
}

#[test]
#[ignore = "run by frontend_context_without_runtime_takes_a_new_runtimes_call_inlining_switch with QJS_CALL_INLINING=0"]
fn frontend_context_without_runtime_call_inlining_child() {
    assert_eq!(inlined_without_runtime(), "false");
}

/// On a thread without a runtime, a frontend context compiles as a new runtime would: with the
/// native kernels off, or on with `QJS_NATIVE_KERNELS=1`, whatever the runtime that runs the code
/// does.
#[test]
fn frontend_context_without_runtime_takes_a_new_runtimes_native_kernels_switch() {
    let on = std::env::var_os("QJS_NATIVE_KERNELS").is_some_and(|v| v == "1");
    assert_eq!(kernel_without_runtime(), on);
    run_child(
        "frontend_context_without_runtime_native_kernels_child",
        "QJS_NATIVE_KERNELS",
        "1",
    );
}

#[test]
#[ignore = "run by frontend_context_without_runtime_takes_a_new_runtimes_native_kernels_switch with QJS_NATIVE_KERNELS=1"]
fn frontend_context_without_runtime_native_kernels_child() {
    assert!(kernel_without_runtime());
}

#[test]
fn compiles_in_runtimes_of_their_own_take_the_call_inlining_switch() {
    for path in PATHS {
        for inlining in [true, false] {
            let switches = Switches {
                inlining,
                kernels: false,
            };
            let (inlined, _) = compile_and_run(path, INLINING, switches, switches);
            assert_eq!(
                inlined,
                inlining.to_string(),
                "{path:?}, inlining {inlining}"
            );
        }
    }
}

#[test]
fn compiles_in_runtimes_of_their_own_take_the_native_kernels_switch() {
    let source = kernel_source();
    for path in PATHS {
        for kernels in [true, false] {
            let switches = Switches {
                inlining: true,
                kernels,
            };
            let (result, runs) = compile_and_run(path, &source, switches, switches);
            assert_eq!(
                kernel_results(&result),
                kernel_base(),
                "{path:?}, kernels {kernels}"
            );
            assert_eq!(
                runs > 0,
                kernels,
                "{path:?}, kernels {kernels}: {runs} runs"
            );
        }
    }
}

/// The kernel is chosen when the code is compiled, and runs only while the switch is on.
#[test]
fn native_kernels_are_matched_at_compile_time_and_gated_at_run_time() {
    let source = kernel_source();
    let on = Switches {
        inlining: true,
        kernels: true,
    };
    let off = Switches {
        inlining: true,
        kernels: false,
    };
    for path in [Path::ScriptInRealm, Path::Module] {
        let (result, runs) = compile_and_run(path, &source, on, off);
        assert_eq!(
            kernel_results(&result),
            kernel_base(),
            "{path:?}, compiled on, run off"
        );
        assert_eq!(runs, 0, "{path:?}, compiled on, run off");
        let (result, runs) = compile_and_run(path, &source, off, on);
        assert_eq!(
            kernel_results(&result),
            kernel_base(),
            "{path:?}, compiled off, run on"
        );
        assert_eq!(runs, 0, "{path:?}, compiled off, run on");
    }
}
