/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: decoding real `JS_WriteObject` bytecode back into stencils.

use std::ffi::{c_void, CString};
use std::ptr;
use std::sync::OnceLock;

use mozjs::context::JSContext;
use mozjs::jsapi::{self, JSScript, OnNewGlobalHookOption, Value};
use mozjs::jsval::UndefinedValue;
use mozjs::rust::wrappers2::{
    DecodeStencil, GetModuleScript, InstantiateGlobalStencil, InstantiateModuleStencil,
    JS_ExecuteScript,
};
use mozjs::rust::{
    CompileOptionsWrapper, HandleObject as SafeHandleObject, JSEngine, JSEngineHandle,
    OwningCompileOptionsWrapper, RealmOptions, Runtime, SIMPLE_GLOBAL_CLASS,
};
use mozjs::{qjs, rooted};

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

fn with_global(f: impl FnOnce(&mut JSContext, SafeHandleObject)) {
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let options = RealmOptions::default();
    unsafe {
        rooted!(&in(cx) let global = jsapi::JS_NewGlobalObject(
            cx.raw_cx(),
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*options,
        ));
        let mut realm = mozjs::realm::AutoRealm::new_from_handle(cx, global.handle());
        let cx = &mut *realm;
        f(cx, global.handle());
    }
}

/// Compiles `source` to QuickJS bytecode without instantiating it.
fn bytecode(source: &str, kind: Kind) -> Vec<u8> {
    unsafe {
        let rt = qjs::JS_NewRuntime();
        assert!(!rt.is_null());
        let ctx = qjs::JS_NewContext(rt);
        assert!(!ctx.is_null());
        let source = CString::new(source).unwrap();
        let flags = match kind {
            Kind::Script => qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY,
            Kind::Module => {
                qjs::JS_EVAL_TYPE_MODULE
                    | qjs::JS_EVAL_FLAG_COMPILE_ONLY
                    | qjs::JS_EVAL_FLAG_NO_RESOLVE
            }
        } as i32;
        let compiled = qjs::JS_Eval(
            ctx,
            source.as_ptr(),
            source.as_bytes().len(),
            c"decode-bytecode.js".as_ptr(),
            flags,
        );
        assert_eq!(qjs::JS_IsException(compiled), 0);
        let mut len = 0;
        let buffer =
            qjs::JS_WriteObject(ctx, &mut len, compiled, qjs::JS_WRITE_OBJ_BYTECODE as i32);
        qjs::JS_FreeValue(ctx, compiled);
        assert!(!buffer.is_null());
        let bytes = std::slice::from_raw_parts(buffer, len).to_vec();
        qjs::js_free(ctx, buffer as *mut c_void);
        qjs::JS_FreeContext(ctx);
        qjs::JS_FreeRuntime(rt);
        bytes
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Script,
    Module,
}

unsafe fn decode(cx: &mut JSContext, bytes: &mut [u8]) -> *mut jsapi::Stencil {
    let options: jsapi::ReadOnlyDecodeOptions = std::mem::zeroed();
    let range = jsapi::TranscodeRange {
        _phantom_0: std::marker::PhantomData,
        mStart: jsapi::mozilla::RangedPtr {
            _phantom_0: std::marker::PhantomData,
            mPtr: bytes.as_mut_ptr(),
        },
        mEnd: jsapi::mozilla::RangedPtr {
            _phantom_0: std::marker::PhantomData,
            mPtr: bytes.as_mut_ptr().add(bytes.len()),
        },
    };
    let mut stencil = ptr::null_mut();
    assert_eq!(
        DecodeStencil(cx, &options, &range, &mut stencil),
        jsapi::TranscodeResult::Ok
    );
    assert!(!stencil.is_null());
    stencil
}

#[test]
fn decodes_a_script_stencil_and_runs_it() {
    with_global(|cx, _| unsafe {
        let mut bytes = bytecode("6 * 7", Kind::Script);
        let stencil = decode(cx, &mut bytes);
        let options = CompileOptionsWrapper::new(cx, c"decoded.js".to_owned(), 1);
        let fc = mozjs::offthread::FrontendContext::new();
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let instantiate_options = (&owning).into();
        let script = InstantiateGlobalStencil(cx, &instantiate_options, stencil, ptr::null_mut());
        assert!(!script.is_null());
        assert_eq!(execute(cx, script).to_int32(), 42);
        jsapi::StencilRelease(stencil);
    });
}

#[test]
fn decodes_a_module_stencil() {
    with_global(|cx, _| unsafe {
        let mut bytes = bytecode("export const answer = 42;", Kind::Module);
        let stencil = decode(cx, &mut bytes);
        let options = CompileOptionsWrapper::new(cx, c"decoded-module.js".to_owned(), 1);
        let fc = mozjs::offthread::FrontendContext::new();
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let instantiate_options = (&owning).into();
        let module = InstantiateModuleStencil(cx, &instantiate_options, stencil, ptr::null_mut());
        assert!(!module.is_null());
        rooted!(&in(cx) let module_handle = module);
        assert!(!GetModuleScript(module_handle.handle()).is_null());
        jsapi::StencilRelease(stencil);
    });
}

unsafe fn execute(cx: &mut JSContext, script: *mut JSScript) -> Value {
    rooted!(&in(cx) let script = script);
    rooted!(&in(cx) let mut rval = UndefinedValue());
    assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
    rval.get()
}
