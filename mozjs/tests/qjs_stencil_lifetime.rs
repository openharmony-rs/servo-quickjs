/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: stencils compiled with a context that outlive their runtime. A test binary of its
//! own, as it counts the process's Rust allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use mozjs::jsapi::AbortCollectingDelazifications1;
use mozjs::jsapi::JS::CollectDelazificationsResult;
use mozjs::jsval::UndefinedValue;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    InstantiateGlobalStencil, InstantiateModuleStencil, ModuleEvaluate, ModuleLink,
    StartCollectingDelazifications, StartCollectingDelazifications1,
};
use mozjs::rust::{CompileOptionsWrapper, Runtime, Stencil as OwnedStencil};

mod stencil_common;
use stencil_common::{
    compile, encode, encode_on_another_thread, engine, instantiate_options, new_global, with_realm,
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

/// The tests count the process's allocations, so they take turns.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stencils of `source` compiled with a context in a runtime that is gone when they are returned:
/// one that still had its code then, never instantiated, one whose script collected into it, and
/// one that the runtime's thread gave its code up for after another thread encoded it.
fn kept_past_their_runtime(source: &str, module: bool) -> Vec<OwnedStencil> {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let cx = &mut *realm;
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/k.js".to_owned(), 1);
    let kept: Vec<_> = (0..3)
        .map(|_| compile(cx, &options, source, module))
        .collect();
    encode_on_another_thread(&kept[2]);
    unsafe { mozjs::rust::wrappers2::JS_MaybeGC(cx) };
    let instantiate_options = instantiate_options(&options);
    let mut collecting = CollectDelazificationsResult::NotSupported;
    if module {
        rooted!(&in(cx) let record = unsafe {
            InstantiateModuleStencil(cx, &instantiate_options, *kept[1], ptr::null_mut())
        });
        assert!(!record.is_null());
        assert!(unsafe {
            StartCollectingDelazifications1(cx, record.handle(), *kept[1], &mut collecting)
        });
    } else {
        rooted!(&in(cx) let script = unsafe {
            InstantiateGlobalStencil(cx, &instantiate_options, *kept[1], ptr::null_mut())
        });
        assert!(!script.is_null());
        assert!(unsafe {
            StartCollectingDelazifications(cx, script.handle(), *kept[1], &mut collecting)
        });
    }
    assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
    kept
}

/// Destroying a runtime frees the code that stencils compiled in it still have, so that a stencil
/// released afterwards, on a thread without a runtime, is freed with all it holds, as is one whose
/// code the runtime's thread gave up when another thread encoded it, with the reference it got.
#[test]
fn stencils_kept_past_their_runtime_are_freed() {
    let _serial = serial();
    drop(kept_past_their_runtime("1", false));
    drop(kept_past_their_runtime("1", true));
    for (module, source) in [
        (
            false,
            format!(
                "var keep = function keep() {{ return 1; }};\n/*{}*/\nkeep;",
                "x".repeat(1 << 20)
            ),
        ),
        (
            true,
            format!(
                "export function keep() {{ return 1; }}\n/*{}*/",
                "x".repeat(1 << 20)
            ),
        ),
    ] {
        let before = ALLOCATED.load(Ordering::Relaxed);
        drop(kept_past_their_runtime(&source, module));
        let left = ALLOCATED.load(Ordering::Relaxed) - before;
        assert!(left < 64 * 1024, "{left} bytes left");
    }
}

/// When the collection of a module compiled in its realm ends after the module was linked and
/// evaluated, as Servo's bytecode cache ends it before it encodes after the load, the stencil's
/// bytecode is written from that module (patch Q89), which an encoding then only copies: it is
/// allocated when the collection ends, not compiled again from the source for the encoding.
#[test]
fn ending_a_module_collection_writes_its_bytecode() {
    let _serial = serial();
    let source: String = (0..4000)
        .map(|i| format!("export function f{i}(a) {{ return a + {i}; }}\n"))
        .collect();
    with_realm(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/w.js".to_owned(), 1);
        let stencil = compile(cx, &options, &source, true);
        rooted!(&in(cx) let record = InstantiateModuleStencil(cx, &instantiate_options(&options), *stencil, ptr::null_mut()));
        assert!(!record.is_null());
        let mut collecting = CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications1(
            cx,
            record.handle(),
            *stencil,
            &mut collecting
        ));
        assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
        assert!(ModuleLink(cx, record.handle()));
        rooted!(&in(cx) let mut promise = UndefinedValue());
        assert!(ModuleEvaluate(cx, record.handle(), promise.handle_mut()));
        let before = ALLOCATED.load(Ordering::Relaxed);
        AbortCollectingDelazifications1(record.get());
        let written = ALLOCATED.load(Ordering::Relaxed) - before;
        assert!(written > 100_000, "{written} bytes written");
    });
}

/// A stencil decoded without copying (`decode_stencil_borrowing`, or the JSAPI's `DecodeStencil`
/// with `borrowBuffer`) reads its bytecode from the caller's buffer: decoding it allocates less
/// than a decoding that copies, by about the size of the bytecode.
#[test]
fn borrowing_decodes_copy_no_bytecode() {
    let _serial = serial();
    let source: String = (0..4000)
        .map(|i| format!("function f{i}(a) {{ return a + {i}; }}\n"))
        .collect();
    with_realm(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/b.js".to_owned(), 1);
        let stencil = compile(cx, &options, &source, false);
        let mut bytes = encode(cx, *stencil).unwrap();
        let bytecode = (bytes.len() - source.len()) as isize;
        let mut allocated = |jsapi: bool, borrow: bool| {
            let before = ALLOCATED.load(Ordering::Relaxed);
            let mut decoded = ptr::null_mut();
            let result = match (jsapi, borrow) {
                (false, true) => mozjs::quickjs::decode_stencil_borrowing(
                    cx.raw_cx(),
                    options.ptr,
                    bytes.as_ptr(),
                    bytes.len(),
                    None,
                    &mut decoded,
                ),
                (false, false) => mozjs::glue::DecodeStencil_C(
                    cx.raw_cx(),
                    options.ptr,
                    bytes.as_ptr(),
                    bytes.len(),
                    &mut decoded,
                ),
                (true, _) => {
                    let mut options: mozjs::jsapi::ReadOnlyDecodeOptions = std::mem::zeroed();
                    options.borrowBuffer = borrow;
                    let range = mozjs::jsapi::TranscodeRange {
                        _phantom_0: std::marker::PhantomData,
                        mStart: mozjs::jsapi::mozilla::RangedPtr {
                            _phantom_0: std::marker::PhantomData,
                            mPtr: bytes.as_mut_ptr(),
                        },
                        mEnd: mozjs::jsapi::mozilla::RangedPtr {
                            _phantom_0: std::marker::PhantomData,
                            mPtr: bytes.as_mut_ptr().add(bytes.len()),
                        },
                    };
                    mozjs::rust::wrappers2::DecodeStencil(cx, &options, &range, &mut decoded)
                }
            };
            assert_eq!(result, mozjs::jsapi::JS::TranscodeResult::Ok);
            let allocated = ALLOCATED.load(Ordering::Relaxed) - before;
            mozjs::jsapi::StencilRelease(decoded);
            allocated
        };
        for jsapi in [false, true] {
            let (copied, borrowed) = (allocated(jsapi, false), allocated(jsapi, true));
            assert!(
                copied - borrowed > bytecode / 2,
                "jsapi={jsapi}: copied {copied}, borrowed {borrowed}, bytecode about {bytecode}"
            );
        }
    });
}
