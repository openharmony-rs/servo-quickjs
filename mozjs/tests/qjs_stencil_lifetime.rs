/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: stencils compiled with a context that outlive their runtime. A test binary of its
//! own, as it counts the process's Rust allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};

use mozjs::jsapi::JS::CollectDelazificationsResult;
use mozjs::jsapi::{InstantiateOptions, OnNewGlobalHookOption};
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CompileGlobalScriptToStencil, InstantiateGlobalStencil, JS_NewGlobalObject,
    StartCollectingDelazifications,
};
use mozjs::rust::{
    transform_str_to_source_text, CompileOptionsWrapper, JSEngine, RealmOptions, Runtime,
    Stencil as OwnedStencil, SIMPLE_GLOBAL_CLASS,
};

/// The bytes the process's Rust code has allocated and not freed.
static ALLOCATED: AtomicIsize = AtomicIsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            ALLOCATED.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            ALLOCATED.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        ALLOCATED.fetch_sub(layout.size() as isize, Ordering::Relaxed);
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, new_size) };
        if !q.is_null() {
            ALLOCATED.fetch_add(
                new_size as isize - layout.size() as isize,
                Ordering::Relaxed,
            );
        }
        q
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Stencils of `source` compiled with a context in a runtime that is gone when they are returned:
/// one that still had its code then, never instantiated, and one whose script collected into it.
fn kept_past_their_runtime(engine: &JSEngine, source: &str) -> Vec<OwnedStencil> {
    let mut runtime = Runtime::new(engine.handle());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = unsafe {
        JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        )
    });
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/k.js".to_owned(), 1);
    let compile = |cx: &mut mozjs::context::JSContext| {
        let mut text = transform_str_to_source_text(source);
        let stencil = unsafe {
            OwnedStencil::from_raw(CompileGlobalScriptToStencil(cx, options.ptr, &mut text))
        };
        assert!(!stencil.is_null());
        stencil
    };
    let kept = vec![compile(cx), compile(cx)];
    let base = unsafe { &(*options.ptr)._base };
    let instantiate_options = InstantiateOptions {
        skipFilenameValidation: base.skipFilenameValidation_,
        hideScriptFromDebugger: base.hideScriptFromDebugger_,
        deferDebugMetadata: base.deferDebugMetadata_,
        eagerDelazificationStrategy_: base.eagerDelazificationStrategy_,
        eagerBaselineStrategy_: base.eagerBaselineStrategy_,
    };
    rooted!(&in(cx) let script = unsafe {
        InstantiateGlobalStencil(cx, &instantiate_options, *kept[1], ptr::null_mut())
    });
    assert!(!script.is_null());
    let mut collecting = CollectDelazificationsResult::NotSupported;
    assert!(unsafe {
        StartCollectingDelazifications(cx, script.handle(), *kept[1], &mut collecting)
    });
    assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
    kept
}

/// Destroying a runtime frees the code that stencils compiled in it still have, so that a stencil
/// released afterwards, on a thread without a runtime, is freed with all it holds.
#[test]
fn stencils_kept_past_their_runtime_are_freed() {
    let engine = JSEngine::init().unwrap();
    drop(kept_past_their_runtime(&engine, "1"));
    let source = format!(
        "var keep = function keep() {{ return 1; }};\n/*{}*/\nkeep;",
        "x".repeat(1 << 20)
    );
    let before = ALLOCATED.load(Ordering::Relaxed);
    drop(kept_past_their_runtime(&engine, &source));
    let left = ALLOCATED.load(Ordering::Relaxed) - before;
    assert!(left < 64 * 1024, "{left} bytes left");
}
