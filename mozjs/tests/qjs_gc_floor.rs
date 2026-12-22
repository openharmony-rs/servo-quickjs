/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! `JSGC_ALLOCATION_THRESHOLD` asks QuickJS for a start-up phase in which the heap triggers no
//! cycle collection below that many MiB, and `JS_MaybeGC` ends it (patch Q76). A runtime has none
//! unless the embedder asks for it.

use std::ptr;
use std::sync::LazyLock;

use mozjs::context::JSContext;
use mozjs::jsapi::{JSGCParamKey, OnNewGlobalHookOption};
use mozjs::jsval::UndefinedValue;
use mozjs::quickjs::{sys, GC_STARTUP_FLOOR_MIB};
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    JS_GetGCParameter, JS_GetRuntime, JS_MaybeGC, JS_NewGlobalObject, JS_ResetGCParameter,
    JS_SetGCParameter,
};
use mozjs::rust::{
    evaluate_script, CompileOptionsWrapper, HandleObject, JSEngine, JSEngineHandle, RealmOptions,
    Runtime, SIMPLE_GLOBAL_CLASS,
};

static ENGINE: LazyLock<JSEngineHandle> = LazyLock::new(|| {
    let engine = JSEngine::init().unwrap();
    let handle = engine.handle();
    std::mem::forget(engine);
    handle
});

const THRESHOLD: JSGCParamKey = JSGCParamKey::JSGC_ALLOCATION_THRESHOLD;

fn collections(cx: &JSContext) -> u32 {
    let mut n = 0;
    unsafe { sys::JS_GetGCPass(JS_GetRuntime(cx).cast(), &mut n) };
    n
}

/// Makes about `mib` MiB of objects in reference cycles and returns the collections it caused.
unsafe fn collections_for_cycles(cx: &mut JSContext, global: HandleObject, mib: usize) -> u32 {
    let before = collections(cx);
    let n = mib * 5090;
    let src =
        format!("for (let i = 0; i < {n}; i++) {{ const a = {{}}; const b = {{ a }}; a.b = b; }}");
    rooted!(&in(cx) let mut rval = UndefinedValue());
    let options = CompileOptionsWrapper::new(cx, c"gc_floor.js".to_owned(), 1);
    evaluate_script(cx, global, &src, rval.handle_mut(), options).unwrap();
    collections(cx) - before
}

fn with_global(f: impl FnOnce(&mut JSContext, HandleObject)) {
    let mut runtime = Runtime::new(ENGINE.clone());
    let cx = runtime.cx();
    unsafe {
        rooted!(&in(cx) let global = JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        let mut realm = AutoRealm::new_from_handle(cx, global.handle());
        let (global, cx) = realm.global_and_reborrow();
        f(cx, global);
    }
}

#[test]
fn no_start_up_floor_by_default() {
    with_global(|cx, global| unsafe {
        assert_eq!(JS_GetGCParameter(cx, THRESHOLD), 0);
        assert!(collections_for_cycles(cx, global, 8) > 0);
    });
}

#[test]
fn the_allocation_threshold_is_a_start_up_floor() {
    with_global(|cx, global| unsafe {
        JS_SetGCParameter(cx, THRESHOLD, 48);
        assert_eq!(JS_GetGCParameter(cx, THRESHOLD), 48);
        assert_eq!(collections_for_cycles(cx, global, 8), 0);
        let before = collections(cx);
        JS_MaybeGC(cx);
        assert_eq!(collections(cx), before + 1);
        assert!(collections_for_cycles(cx, global, 8) > 0);
    });
}

#[test]
fn resetting_the_allocation_threshold_removes_the_floor() {
    with_global(|cx, global| unsafe {
        JS_SetGCParameter(cx, THRESHOLD, 48);
        JS_ResetGCParameter(cx, THRESHOLD);
        assert_eq!(JS_GetGCParameter(cx, THRESHOLD), 0);
        assert!(collections_for_cycles(cx, global, 8) > 0);
    });
}

#[test]
fn the_start_up_floor_for_pages_bounds_their_garbage() {
    with_global(|cx, global| unsafe {
        JS_SetGCParameter(cx, THRESHOLD, GC_STARTUP_FLOOR_MIB);
        assert!(collections_for_cycles(cx, global, 64) > 0);
    });
}
