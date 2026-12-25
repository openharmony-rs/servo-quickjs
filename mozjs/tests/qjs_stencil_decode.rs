/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: decoding encoded stencils with the JSAPI `DecodeStencil`, and reading the
//! `JS_WriteObject` bytecode they hold.

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::OnceLock;

use mozjs::context::JSContext;
use mozjs::glue::{EncodeStencil_C, FreeTranscodeBuffer, SetBuildId};
use mozjs::jsapi::{self, JSScript, OnNewGlobalHookOption, Value};
use mozjs::jsval::UndefinedValue;
use mozjs::rust::wrappers2::{
    CompileGlobalScriptToStencil, CompileModuleScriptToStencil, DecodeStencil, GetModuleScript,
    InstantiateGlobalStencil, InstantiateModuleStencil, JS_ExecuteScript,
};
use mozjs::rust::{
    transform_str_to_source_text, CompileOptionsWrapper, HandleObject as SafeHandleObject,
    JSEngine, JSEngineHandle, OwningCompileOptionsWrapper, RealmOptions, Runtime,
    SIMPLE_GLOBAL_CLASS,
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

unsafe extern "C" fn build_id(build_id: *mut jsapi::BuildIdCharVector) -> bool {
    SetBuildId(build_id, c"decode-test".as_ptr() as *const c_char, 11)
}

/// Compiles `source` to a stencil and encodes it, as `EncodeStencil_C` does for a cache.
unsafe fn encoded(cx: &mut JSContext, source: &str, kind: Kind) -> Vec<u8> {
    jsapi::SetProcessBuildIdOp(Some(build_id));
    let options = CompileOptionsWrapper::new(cx, c"encoded.js".to_owned(), 1);
    let mut text = transform_str_to_source_text(source);
    let stencil = match kind {
        Kind::Script => CompileGlobalScriptToStencil(cx, options.ptr, &mut text),
        Kind::Module => CompileModuleScriptToStencil(cx, options.ptr, &mut text),
    }
    .mRawPtr;
    assert!(!stencil.is_null());
    let mut data = ptr::null_mut();
    let mut len = 0;
    assert_eq!(
        EncodeStencil_C(cx.raw_cx(), stencil, &mut data, &mut len),
        jsapi::TranscodeResult::Ok
    );
    let bytes = std::slice::from_raw_parts(data, len).to_vec();
    FreeTranscodeBuffer(data, len);
    jsapi::StencilRelease(stencil);
    bytes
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
        let mut bytes = encoded(cx, "6 * 7", Kind::Script);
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
        let mut bytes = encoded(cx, "export const answer = 42;", Kind::Module);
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

/// Reads bytecode as `JS_ReadScript` does for a script and `JS_ReadModule` does for a module.
unsafe fn read(ctx: *mut qjs::JSContext, bytes: &[u8], kind: Kind) -> qjs::JSValue {
    match kind {
        Kind::Script => qjs::JS_ReadScript(ctx, bytes.as_ptr(), bytes.len(), 0),
        Kind::Module => qjs::JS_ReadModule(ctx, bytes.as_ptr(), bytes.len(), 0),
    }
}

/// Runs `f` with a QuickJS runtime and context of their own.
fn with_context(f: impl FnOnce(*mut qjs::JSContext)) {
    unsafe {
        let rt = qjs::JS_NewRuntime();
        assert!(!rt.is_null());
        let ctx = qjs::JS_NewContext(rt);
        assert!(!ctx.is_null());
        f(ctx);
        qjs::JS_FreeContext(ctx);
        qjs::JS_FreeRuntime(rt);
    }
}

/// `JS_ReadScript` and `JS_ReadModule` (patches Q50 and Q58) throw a TypeError for bytes that
/// hold the other kind of code and an error for bytes they cannot read, and leave no module on the
/// context's list: a module read as a script goes with the error (patch Q92).
#[test]
fn read_script_and_module_reject_other_bytes() {
    with_context(|ctx| unsafe {
        let script = bytecode("6 * 7", Kind::Script);
        let module = bytecode("export const answer = 42;", Kind::Module);
        let name = qjs::JS_NewAtom(ctx, c"decode-bytecode.js".as_ptr());
        for (bytes, kind, thrown) in [
            (&module[..], Kind::Script, Some(c"TypeError: not a script")),
            (&script[..], Kind::Module, Some(c"TypeError: not a module")),
            (&script[..script.len() / 2], Kind::Script, None),
            (&module[..module.len() / 2], Kind::Module, None),
        ] {
            assert_eq!(read(ctx, bytes, kind).tag(), qjs::JS_TAG_EXCEPTION);
            assert_ne!(qjs::JS_HasException(ctx), 0);
            let exception = qjs::JS_GetException(ctx);
            assert_ne!(qjs::JS_IsError(ctx, exception), 0);
            if let Some(thrown) = thrown {
                let text = qjs::JS_ToCString(ctx, exception);
                assert_eq!(CStr::from_ptr(text), thrown);
                qjs::JS_FreeCString(ctx, text);
            }
            qjs::JS_FreeValue(ctx, exception);
            assert!(qjs::JS_FindLoadedModule(ctx, name).is_null());
        }
        qjs::JS_FreeAtom(ctx, name);
    });
}

/// Whether `JS_GetScriptInfo` reports code as top-level code, the code of a script or of a module.
#[cfg(feature = "debugger")]
unsafe fn is_toplevel(code: qjs::JSValue) -> i32 {
    let mut info: qjs::JSScriptInfo = std::mem::zeroed();
    qjs::JS_GetScriptInfo(code, &mut info);
    info.is_toplevel
}

/// `JS_GetScriptInfo` reports the code of a script and of a module as top-level code (Q47). The
/// bytecode does not carry the flag, so `JS_ReadScript` and `JS_ReadModule` (patches Q50 and Q58)
/// set it on the code they read, as `JS_Eval` does on the code it compiles.
#[cfg(feature = "debugger")]
#[test]
fn read_script_and_module_are_top_level_code() {
    with_context(|ctx| unsafe {
        let script = bytecode("6 * 7", Kind::Script);
        let module = bytecode("export const answer = 42;", Kind::Module);

        let code = read(ctx, &script, Kind::Script);
        assert_eq!(code.tag(), qjs::JS_TAG_FUNCTION_BYTECODE);
        assert_eq!(is_toplevel(code), 1);
        qjs::JS_FreeValue(ctx, code);
        let m = read(ctx, &module, Kind::Module);
        assert_eq!(m.tag(), qjs::JS_TAG_MODULE);
        let code = qjs::JS_GetModuleScript(ctx, m.ptr() as *mut qjs::JSModuleDef);
        assert_eq!(is_toplevel(code), 1);
        qjs::JS_FreeValue(ctx, code);
        qjs::JS_FreeValue(ctx, m);
    });
}
