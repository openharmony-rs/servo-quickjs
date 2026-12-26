/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: a compilation or an instantiation that fails under the runtime's memory limit
//! leaves nothing behind. A module is on its context's list of modules from the start of its
//! compilation or read, which kept a module dropped before it was linked until the context went
//! (patch Q92).

use std::ffi::c_char;
use std::ptr;
use std::sync::OnceLock;

use mozjs::context::JSContext;
use mozjs::glue::{
    CompileGlobalScriptToStencil_C, DecodeStencil_C, EncodeStencil_C, FreeTranscodeBuffer,
    SetBuildId,
};
use mozjs::jsapi::JS::TranscodeResult;
use mozjs::jsapi::{
    self, already_AddRefed, BuildIdCharVector, InstantiateOptions, OnNewGlobalHookOption,
    SetProcessBuildIdOp,
};
use mozjs::qjs;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CompileModule1, InstantiateGlobalStencil, InstantiateModuleStencil, JS_ClearPendingException,
    JS_IsExceptionPending, JS_NewGlobalObject,
};
use mozjs::rust::{
    transform_str_to_source_text, CompileOptionsWrapper, JSEngine, JSEngineHandle, RealmOptions,
    Runtime, Stencil, SIMPLE_GLOBAL_CLASS,
};

unsafe extern "C" fn build_id(id: *mut BuildIdCharVector) -> bool {
    let bytes = b"qjs-failed-instantiations";
    unsafe { SetBuildId(id, bytes.as_ptr() as *const c_char, bytes.len()) }
}

/// The engine can be initialized once per process; the tests share it and never shut it down.
fn engine() -> JSEngineHandle {
    static ENGINE: OnceLock<JSEngineHandle> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let engine = JSEngine::init().unwrap();
            let handle = engine.handle();
            std::mem::forget(engine);
            unsafe { SetProcessBuildIdOp(Some(build_id)) };
            handle
        })
        .clone()
}

/// Runs `f` in a new global's realm, in a runtime of its own.
fn with_realm(f: impl FnOnce(&mut JSContext)) {
    let mut runtime = Runtime::new(engine());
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
    f(&mut realm);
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

fn runtime(cx: &mut JSContext) -> *mut qjs::JSRuntime {
    unsafe { jsapi::JS_GetRuntime(cx.raw_cx()) as *mut qjs::JSRuntime }
}

fn usage(rt: *mut qjs::JSRuntime) -> qjs::JSMemoryUsage {
    unsafe {
        let mut usage = std::mem::zeroed::<qjs::JSMemoryUsage>();
        qjs::JS_ComputeMemoryUsage(rt, &mut usage);
        usage
    }
}

/// Drops what the autorelease pool holds and collects, without a JSAPI call.
fn collect(rt: *mut qjs::JSRuntime) {
    mozjs::quickjs::drain_autorelease_pool();
    unsafe { qjs::JS_RunGC(rt) };
}

/// A script or a module with a function whose text is long, so that compiling and reading it
/// allocate that much.
fn source(module: bool) -> String {
    format!(
        "{} function f() {{ /*{}*/ return 1; }}",
        if module { "export" } else { "" },
        "x".repeat(200_000)
    )
}

/// Makes `attempt` with `extra` bytes of memory left. If it fails, it leaves an exception, which
/// this clears, and after a collection the runtime holds what it held before. Returns whether
/// `attempt` worked.
fn under_limit(
    cx: &mut JSContext,
    extra: usize,
    case: &str,
    attempt: impl FnOnce(&mut JSContext) -> bool,
) -> bool {
    let rt = runtime(cx);
    collect(rt);
    let before = usage(rt);
    unsafe { qjs::JS_SetMemoryLimit(rt, before.malloc_size as usize + extra) };
    let worked = attempt(cx);
    unsafe { qjs::JS_SetMemoryLimit(rt, usize::MAX) };
    if worked {
        return true;
    }
    assert!(unsafe { JS_IsExceptionPending(cx) }, "{case} +{extra}");
    unsafe { JS_ClearPendingException(cx) };
    collect(rt);
    let after = usage(rt);
    assert_eq!(after.js_func_count, before.js_func_count, "{case} +{extra}");
    assert_eq!(
        after.memory_used_size, before.memory_used_size,
        "{case} +{extra}"
    );
    false
}

/// Calls `under_limit` with limits bisected from one at which `attempt` fails at once to one at
/// which it works, and then with every limit 8 bytes apart in the 8 KiB below that one, where the
/// last allocations of `attempt` fail.
fn bisect(cx: &mut JSContext, case: &str, attempt: impl Fn(&mut JSContext) -> bool) {
    assert!(!under_limit(cx, 0, case, &attempt), "{case}");
    let (mut failing, mut working) = (0, 1024);
    while !under_limit(cx, working, case, &attempt) {
        failing = working;
        working *= 2;
        assert!(working < 1 << 26, "{case}: nothing works under 64 MiB");
    }
    while working - failing > 16 {
        let middle = failing + (working - failing) / 2;
        if under_limit(cx, middle, case, &attempt) {
            working = middle;
        } else {
            failing = middle;
        }
    }
    for extra in (working.saturating_sub(8192)..working).step_by(8) {
        under_limit(cx, extra, case, &attempt);
    }
}

/// `CompileModule1` that fails under a memory limit, in the compiler or when it makes the module
/// record, leaves nothing behind.
#[test]
fn failed_module_compilations_leave_nothing() {
    with_realm(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/c.js".to_owned(), 1);
        let source = source(true);
        bisect(cx, "compile", |cx| {
            let mut text = transform_str_to_source_text(&source);
            !unsafe { CompileModule1(cx, options.ptr, &mut text) }.is_null()
        });
    });
}

/// A stencil compiled by a frontend context, as off the main thread, decoded again.
fn decoded_stencil(cx: &mut JSContext, options: &CompileOptionsWrapper, module: bool) -> Stencil {
    let fc = mozjs::offthread::FrontendContext::new();
    let source = source(module);
    let mut text = transform_str_to_source_text(&source);
    unsafe {
        let compiled = if module {
            Stencil::from_raw(jsapi::CompileModuleScriptToStencil2(
                *fc,
                options.ptr,
                &mut text,
            ))
        } else {
            let mut stencil = std::mem::MaybeUninit::uninit();
            CompileGlobalScriptToStencil_C(*fc, options.ptr, &mut text, stencil.as_mut_ptr());
            Stencil::from_raw(stencil.assume_init())
        };
        assert!(!compiled.is_null());
        let (mut data, mut len) = (ptr::null_mut(), 0);
        let encoded = EncodeStencil_C(cx.raw_cx(), *compiled, &mut data, &mut len);
        assert_eq!(encoded, TranscodeResult::Ok);
        let mut decoded = ptr::null_mut();
        let result = DecodeStencil_C(cx.raw_cx(), options.ptr, data, len, &mut decoded);
        assert_eq!(result, TranscodeResult::Ok);
        FreeTranscodeBuffer(data, len);
        Stencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: decoded,
        })
    }
}

/// Instantiating a decoded stencil of a script or a module that fails under a memory limit, when
/// its bytecode is read, its functions are given their text or the module record is made, leaves
/// nothing behind.
#[test]
fn failed_instantiations_of_decoded_stencils_leave_nothing() {
    for module in [false, true] {
        with_realm(|cx| {
            let options = CompileOptionsWrapper::new(cx, c"https://example.com/i.js".to_owned(), 1);
            let stencil = decoded_stencil(cx, &options, module);
            let instantiate = instantiate_options(&options);
            bisect(cx, &format!("instantiate module={module}"), |cx| unsafe {
                if module {
                    !InstantiateModuleStencil(cx, &instantiate, *stencil, ptr::null_mut()).is_null()
                } else {
                    !InstantiateGlobalStencil(cx, &instantiate, *stencil, ptr::null_mut()).is_null()
                }
            });
        });
    }
}
