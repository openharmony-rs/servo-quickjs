/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the state of collecting delazifications lives with the script or module, as on
//! SpiderMonkey's `ScriptSourceObject`, in the embedder data of its [[ScriptOrModule]] record
//! (patch Q59). Under `just test-asan`, LeakSanitizer also checks that Finish and Abort give up
//! the record's reference and that a script freed while collecting releases its stencil.

use std::ffi::CString;
use std::ptr;
use std::sync::OnceLock;

use mozjs::context::JSContext;
use mozjs::jsapi::{
    self, AbortCollectingDelazifications, AbortCollectingDelazifications1,
    CollectDelazificationsResult, JSObject, JSScript, OnNewGlobalHookOption, Stencil,
};
use mozjs::jsval::UndefinedValue;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CompileGlobalScriptToStencil, CompileModuleScriptToStencil, FinishCollectingDelazifications,
    FinishCollectingDelazifications1, InstantiateGlobalStencil, InstantiateModuleStencil,
    JS_ClearPendingException, JS_ExecuteScript, JS_NewGlobalObject, StartCollectingDelazifications,
    StartCollectingDelazifications1,
};
use mozjs::rust::{
    transform_str_to_source_text, CompileOptionsWrapper, JSEngine, JSEngineHandle,
    OwningCompileOptionsWrapper, RealmOptions, Runtime, SIMPLE_GLOBAL_CLASS,
};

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

/// Runs `f` in a new global's realm, in a runtime of its own.
fn with_global<R>(f: impl FnOnce(&mut JSContext) -> R) -> R {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    unsafe {
        rooted!(&in(cx) let global = JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        let mut realm = mozjs::realm::AutoRealm::new_from_handle(cx, global.handle());
        f(&mut realm)
    }
}

/// Compiles `source` to a stencil (a reference the caller owns) and instantiates it as a script
/// or, with `module`, as a module.
unsafe fn compile(
    cx: &mut JSContext,
    source: &str,
    module: bool,
) -> (*mut Stencil, *mut JSScript, *mut JSObject) {
    let options = CompileOptionsWrapper::new(cx, CString::new("delazify.js").unwrap(), 1);
    let fc = mozjs::offthread::FrontendContext::new();
    let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
    let mut text = transform_str_to_source_text(source);
    let stencil = if module {
        CompileModuleScriptToStencil(cx, options.ptr, &mut text)
    } else {
        CompileGlobalScriptToStencil(cx, options.ptr, &mut text)
    }
    .mRawPtr;
    assert!(!stencil.is_null());
    let instantiate_options = (&owning).into();
    if module {
        let module = InstantiateModuleStencil(cx, &instantiate_options, stencil, ptr::null_mut());
        assert!(!module.is_null());
        (stencil, ptr::null_mut(), module)
    } else {
        let script = InstantiateGlobalStencil(cx, &instantiate_options, stencil, ptr::null_mut());
        assert!(!script.is_null());
        (stencil, script, ptr::null_mut())
    }
}

/// Every script starts collecting anew and finishes with its own stencil, although QuickJS gives
/// the scripts of this loop the same few addresses and each is freed while still collecting.
#[test]
fn a_freed_script_takes_its_state_along() {
    with_global(|cx| unsafe {
        for i in 0..300 {
            let (stencil, script, _) = compile(cx, &format!("(function () {{ {i}; }})"), false);
            {
                rooted!(&in(cx) let script = script);
                let mut result = CollectDelazificationsResult::NotSupported;
                assert!(StartCollectingDelazifications(
                    cx,
                    script.handle(),
                    stencil,
                    &mut result
                ));
                assert_eq!(result, CollectDelazificationsResult::NewlyStarted);
                let mut finished = ptr::null_mut();
                assert!(FinishCollectingDelazifications(
                    cx,
                    script.handle(),
                    &mut finished
                ));
                assert_eq!(finished, stencil);
                jsapi::StencilRelease(finished);
                assert!(StartCollectingDelazifications(
                    cx,
                    script.handle(),
                    stencil,
                    &mut result
                ));
            }
            jsapi::StencilRelease(stencil);
            mozjs::quickjs::drain_pool_and_gc();
        }
    });
}

/// A script freed while collecting, with no Abort or Finish, releases the stencil.
#[test]
fn a_script_freed_while_collecting_releases_the_stencil() {
    with_global(|cx| unsafe {
        for i in 0..20 {
            let (stencil, script, _) = compile(cx, &format!("{i}"), false);
            rooted!(&in(cx) let script = script);
            let mut result = CollectDelazificationsResult::NotSupported;
            assert!(StartCollectingDelazifications(
                cx,
                script.handle(),
                stencil,
                &mut result
            ));
            jsapi::StencilRelease(stencil);
        }
        mozjs::quickjs::drain_pool_and_gc();
    });
}

/// As in SpiderMonkey, Finish and Abort end the collection and give up the script's reference to
/// the stencil, Finish to the caller, and a new collection keeps the stencil it is given. Under
/// LeakSanitizer, a reference that Finish or Abort kept would leak.
#[test]
fn finish_and_abort_end_the_collection() {
    with_global(|cx| unsafe {
        let (first, script, _) = compile(cx, "6 * 7", false);
        let (second, _, _) = compile(cx, "6 * 7", false);
        rooted!(&in(cx) let script = script);
        let mut result = CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications(
            cx,
            script.handle(),
            first,
            &mut result
        ));
        AbortCollectingDelazifications(script.get());
        AbortCollectingDelazifications(ptr::null_mut());
        let mut finished = ptr::null_mut();
        assert!(!FinishCollectingDelazifications(
            cx,
            script.handle(),
            &mut finished
        ));
        assert!(finished.is_null());
        JS_ClearPendingException(cx);

        assert!(StartCollectingDelazifications(
            cx,
            script.handle(),
            second,
            &mut result
        ));
        assert_eq!(result, CollectDelazificationsResult::NewlyStarted);
        assert!(FinishCollectingDelazifications(
            cx,
            script.handle(),
            &mut finished
        ));
        assert_eq!(finished, second);
        jsapi::StencilRelease(finished);
        assert!(!FinishCollectingDelazifications(
            cx,
            script.handle(),
            &mut finished
        ));
        JS_ClearPendingException(cx);

        let fc = mozjs::offthread::FrontendContext::new();
        let options = CompileOptionsWrapper::new(cx, c"again.js".to_owned(), 1);
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        rooted!(&in(cx) let again = InstantiateGlobalStencil(
            cx,
            &(&owning).into(),
            second,
            ptr::null_mut(),
        ));
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, again.handle(), rval.handle_mut()));
        assert_eq!(rval.get().to_int32(), 42);
        jsapi::StencilRelease(first);
        jsapi::StencilRelease(second);
    });
}

#[test]
fn modules_collect_like_scripts() {
    with_global(|cx| unsafe {
        let (first, _, module) = compile(cx, "export const answer = 42;", true);
        let (second, _, _) = compile(cx, "export const answer = 42;", true);
        rooted!(&in(cx) let module = module);
        let mut result = CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications1(
            cx,
            module.handle(),
            first,
            &mut result
        ));
        assert_eq!(result, CollectDelazificationsResult::NewlyStarted);
        assert!(StartCollectingDelazifications1(
            cx,
            module.handle(),
            second,
            &mut result
        ));
        assert_eq!(result, CollectDelazificationsResult::AlreadyStarted);
        AbortCollectingDelazifications1(module.get());
        assert!(StartCollectingDelazifications1(
            cx,
            module.handle(),
            second,
            &mut result
        ));
        assert_eq!(result, CollectDelazificationsResult::NewlyStarted);
        let mut finished = ptr::null_mut();
        assert!(FinishCollectingDelazifications1(
            cx,
            module.handle(),
            &mut finished
        ));
        assert_eq!(finished, second);
        jsapi::StencilRelease(finished);
        jsapi::StencilRelease(first);
        jsapi::StencilRelease(second);
    });
}
