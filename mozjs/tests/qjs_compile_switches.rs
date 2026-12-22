/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the compiler's switches of a runtime (call inlining, patch Q85) also hold for
//! code compiled for it in a runtime of its own: a script compiled outside a realm, a module, a
//! frontend context created on the runtime's thread. A frontend context created on a thread
//! without a runtime takes those a new runtime starts with (`QJS_CALL_INLINING`).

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

/// Sets `inlined` to whether the call of `mix` was inlined: its frame is missing from the stack.
const SOURCE: &str = "globalThis.inlined = (function () {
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

unsafe fn compile(cx: &mut JSContext, path: Path) -> Stencil {
    let options = CompileOptionsWrapper::new(cx, c"switches.js".to_owned(), 1);
    let mut text = transform_str_to_source_text(SOURCE);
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

/// Runs the stencil in the current realm and returns `globalThis.inlined`.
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
        "String(globalThis.inlined)",
        rval.handle_mut(),
        check,
    )
    .unwrap();
    mozjs::conversions::jsstr_to_string(cx, ptr::NonNull::new(rval.get().to_string()).unwrap())
}

/// Compiles `SOURCE` along `path` in a runtime whose inlining is `inlining`, runs it, and returns
/// whether the call was inlined.
fn inlined(inlining: bool, path: Path) -> String {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe {
        mozjs::quickjs::set_call_inlining(cx.raw_cx(), inlining);
        let outside = matches!(path, Path::ScriptOutsideRealm).then(|| compile(cx, path));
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
            None => compile(cx, path),
        };
        run(cx, &stencil, path)
    }
}

/// Compiles `SOURCE` with a frontend context created and used on a thread without a runtime, runs
/// it, and returns whether the call was inlined.
fn inlined_without_runtime() -> String {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe {
        mozjs::quickjs::set_call_inlining(cx.raw_cx(), true);
        let options = CompileOptionsWrapper::new(cx, c"switches.js".to_owned(), 1);
        let owning = OwningCompileOptionsWrapper::new_for_fc(&FrontendContext::new(), options.ptr);
        let stencil = std::thread::spawn(move || {
            let fc = FrontendContext::new();
            let mut text = transform_str_to_source_text(SOURCE);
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
        run(cx, &stencil, Path::FrontendContext)
    }
}

/// On a thread without a runtime, a frontend context compiles as a new runtime would: with
/// inlining on, or off with `QJS_CALL_INLINING=0`, whatever the runtime that runs the code does.
#[test]
fn frontend_context_without_runtime_takes_a_new_runtimes_switch() {
    let on = std::env::var_os("QJS_CALL_INLINING").is_none_or(|v| v != "0");
    assert_eq!(inlined_without_runtime(), on.to_string());
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "frontend_context_without_runtime_child",
            "--ignored",
            "--nocapture",
        ])
        .env("QJS_CALL_INLINING", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "run by frontend_context_without_runtime_takes_a_new_runtimes_switch with QJS_CALL_INLINING=0"]
fn frontend_context_without_runtime_child() {
    assert_eq!(inlined_without_runtime(), "false");
}

#[test]
fn compiles_in_runtimes_of_their_own_take_the_call_inlining_switch() {
    for path in [
        Path::ScriptInRealm,
        Path::ScriptOutsideRealm,
        Path::Module,
        Path::FrontendContext,
    ] {
        assert_eq!(inlined(true, path), "true", "{path:?}, inlining on");
        assert_eq!(inlined(false, path), "false", "{path:?}, inlining off");
    }
}
