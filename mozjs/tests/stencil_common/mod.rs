/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! What the QuickJS shim's stencil tests share: the engine, realms, and compiling, instantiating,
//! encoding and decoding stencils.

#![allow(dead_code)]

use std::ffi::c_char;
use std::ptr;
use std::sync::OnceLock;

use mozjs::context::JSContext;
use mozjs::glue::{
    CompileGlobalScriptToStencil_C, DecodeStencil_C, EncodeStencilOffThread_C, EncodeStencil_C,
    FreeTranscodeBuffer, SetBuildId,
};
use mozjs::jsapi::JS::TranscodeResult;
use mozjs::jsapi::{
    self, already_AddRefed, BuildIdCharVector, GCReason, InstantiateOptions, JSObject,
    OnNewGlobalHookOption, SetProcessBuildIdOp,
};
use mozjs::jsval::{JSVal, UndefinedValue};
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CompileGlobalScriptToStencil, CompileModuleScriptToStencil, CurrentGlobalOrNull,
    JS_NewGlobalObject,
};
use mozjs::rust::{
    evaluate_script, transform_str_to_source_text, CompileOptionsWrapper, JSEngine, JSEngineHandle,
    RealmOptions, Runtime, Stencil, SIMPLE_GLOBAL_CLASS,
};

unsafe extern "C" fn build_id(id: *mut BuildIdCharVector) -> bool {
    let bytes = b"qjs-stencil-tests";
    unsafe { SetBuildId(id, bytes.as_ptr() as *const c_char, bytes.len()) }
}

/// The engine can be initialized once per process; the tests share it and never shut it down. It
/// sets a build id for encoding stencils.
pub fn engine() -> JSEngineHandle {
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

pub fn new_global(cx: &mut JSContext) -> *mut JSObject {
    unsafe {
        JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        )
    }
}

/// Runs `f` in a new global's realm, in a runtime of its own.
pub fn with_realm(f: impl FnOnce(&mut JSContext)) {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    f(&mut realm);
}

/// Evaluates `source` in the current realm: its completion value.
pub fn evaluate(cx: &mut JSContext, source: &str) -> JSVal {
    let options = CompileOptionsWrapper::new(cx, c"evaluate.js".to_owned(), 1);
    unsafe {
        rooted!(&in(cx) let global = CurrentGlobalOrNull(cx));
        rooted!(&in(cx) let mut rval = UndefinedValue());
        evaluate_script(cx, global.handle(), source, rval.handle_mut(), options).unwrap();
        rval.get()
    }
}

/// Evaluates `source` in the realm of `global`.
pub fn evaluate_in(cx: &mut JSContext, global: *mut JSObject, source: &str) {
    let mut realm = AutoRealm::new(cx, ptr::NonNull::new(global).unwrap());
    evaluate(&mut realm, source);
}

/// A new global with the `Debugger` constructor, which keeps it alive with its runtime.
#[cfg(feature = "debugger")]
pub fn new_debugger_global(cx: &mut JSContext) -> *mut JSObject {
    rooted!(&in(cx) let global = new_global(cx));
    let mut realm = AutoRealm::new_from_handle(cx, global.handle());
    let (global, cx) = realm.global_and_reborrow();
    assert!(unsafe { mozjs::rust::wrappers2::JS_DefineDebuggerObject(cx, global) });
    global.get()
}

/// Makes a `Debugger` in `debugger` (`new_debugger_global`) that debugs the global `debuggee`, with
/// an `onNewScript` hook; `UNDEBUG` evaluated there removes it.
#[cfg(feature = "debugger")]
pub fn debug(cx: &mut JSContext, debugger: *mut JSObject, debuggee: *mut JSObject) {
    let mut realm = AutoRealm::new(cx, ptr::NonNull::new(debugger).unwrap());
    let (global, cx) = realm.global_and_reborrow();
    rooted!(&in(cx) let debuggee = mozjs::jsval::ObjectValue(debuggee));
    let name = c"debuggee".as_ptr();
    assert!(unsafe { mozjs::rust::wrappers2::JS_SetProperty(cx, global, name, debuggee.handle()) });
    evaluate(
        cx,
        "var dbg = new Debugger(debuggee); dbg.onNewScript = function () {};",
    );
}

pub const UNDEBUG: &str =
    "dbg.onNewScript = undefined; dbg.removeAllDebuggees(); dbg = null; debuggee = null;";

pub fn gc(cx: &mut JSContext) {
    unsafe { mozjs::rust::wrappers2::JS_GC(cx, GCReason::API) };
    mozjs::quickjs::drain_pool_and_gc();
    unsafe { mozjs::rust::wrappers2::JS_GC(cx, GCReason::API) };
}

pub fn instantiate_options(options: &CompileOptionsWrapper) -> InstantiateOptions {
    let base = unsafe { &(*options.ptr)._base };
    InstantiateOptions {
        skipFilenameValidation: base.skipFilenameValidation_,
        hideScriptFromDebugger: base.hideScriptFromDebugger_,
        deferDebugMetadata: base.deferDebugMetadata_,
        eagerDelazificationStrategy_: base.eagerDelazificationStrategy_,
        eagerBaselineStrategy_: base.eagerBaselineStrategy_,
    }
}

/// A stencil of a script, or of a module, compiled with the context, in its current realm.
pub fn compile(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    source: &str,
    module: bool,
) -> Stencil {
    let mut text = transform_str_to_source_text(source);
    let stencil = unsafe {
        Stencil::from_raw(if module {
            CompileModuleScriptToStencil(cx, options.ptr, &mut text)
        } else {
            CompileGlobalScriptToStencil(cx, options.ptr, &mut text)
        })
    };
    assert!(!stencil.is_null());
    stencil
}

/// A stencil compiled by a frontend context, as off the main thread.
pub fn compile_in_own_runtime(
    options: &CompileOptionsWrapper,
    source: &str,
    module: bool,
) -> Stencil {
    let fc = mozjs::offthread::FrontendContext::new();
    let mut text = transform_str_to_source_text(source);
    unsafe {
        let stencil = if module {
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
        assert!(!stencil.is_null());
        stencil
    }
}

/// The bytes of an encoding that `result` says was made, which this frees.
unsafe fn take_bytes(
    result: TranscodeResult,
    data: *mut u8,
    len: usize,
) -> Result<Vec<u8>, TranscodeResult> {
    if result != TranscodeResult::Ok {
        assert!(data.is_null());
        return Err(result);
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
    unsafe { FreeTranscodeBuffer(data, len) };
    Ok(bytes)
}

/// Encodes `stencil` on the runtime's thread with `cx`.
pub fn encode(
    cx: &mut JSContext,
    stencil: *mut jsapi::JS::Stencil,
) -> Result<Vec<u8>, TranscodeResult> {
    let (mut data, mut len) = (ptr::null_mut(), 0);
    unsafe {
        let result = EncodeStencil_C(cx.raw_cx(), stencil, &mut data, &mut len);
        take_bytes(result, data, len)
    }
}

/// Encodes `stencil` with a frontend context whose stack quota is too small for any compilation:
/// only the bytecode the stencil has.
pub fn encode_written(stencil: *mut jsapi::JS::Stencil) -> Result<Vec<u8>, TranscodeResult> {
    let fc = mozjs::offthread::FrontendContext::new();
    fc.set_stack_quota(4096);
    let (mut data, mut len) = (ptr::null_mut(), 0);
    unsafe {
        let result = EncodeStencilOffThread_C(*fc, stencil, &mut data, &mut len);
        take_bytes(result, data, len)
    }
}

/// A reference of its own to `stencil`.
pub fn held(stencil: *mut jsapi::JS::Stencil) -> Stencil {
    unsafe {
        jsapi::StencilAddRef(stencil);
        Stencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: stencil,
        })
    }
}

/// Encodes `stencil` on another thread, which holds a reference of its own meanwhile.
pub fn encode_on_another_thread(stencil: &Stencil) -> Vec<u8> {
    let held = held(**stencil);
    std::thread::spawn(move || {
        let fc = mozjs::offthread::FrontendContext::new();
        let (mut data, mut len) = (ptr::null_mut(), 0);
        unsafe {
            let result = EncodeStencilOffThread_C(*fc, *held, &mut data, &mut len);
            take_bytes(result, data, len).unwrap()
        }
    })
    .join()
    .unwrap()
}

pub fn decode(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    bytes: &[u8],
) -> Result<Stencil, TranscodeResult> {
    let mut stencil = ptr::null_mut();
    let result = unsafe {
        DecodeStencil_C(
            cx.raw_cx(),
            options.ptr,
            bytes.as_ptr(),
            bytes.len(),
            &mut stencil,
        )
    };
    if result != TranscodeResult::Ok {
        assert!(stencil.is_null());
        return Err(result);
    }
    Ok(unsafe {
        Stencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: stencil,
        })
    })
}
