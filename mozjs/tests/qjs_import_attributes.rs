/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the type of a module's import is that of its attributes as compiled, also for a
//! module instantiated from a stencil or a decoded stencil, whose attributes QuickJS reads from
//! bytecode (patch Q91): a getter for `type` on `Object.prototype` neither runs nor decides it.

use std::ffi::c_char;
use std::ptr;

use mozjs::context::JSContext;
use mozjs::glue::{DecodeStencil_C, EncodeStencil_C, FreeTranscodeBuffer, SetBuildId};
use mozjs::jsapi::JS::{ModuleType, TranscodeResult};
use mozjs::jsapi::{
    already_AddRefed, BuildIdCharVector, InstantiateOptions, OnNewGlobalHookOption,
    SetProcessBuildIdOp,
};
use mozjs::jsval::{JSVal, UndefinedValue};
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CompileModule1, CompileModuleScriptToStencil, CurrentGlobalOrNull, GetRequestedModuleType,
    InstantiateModuleStencil, JS_NewGlobalObject,
};
use mozjs::rust::{
    evaluate_script, transform_str_to_source_text, CompileOptionsWrapper, JSEngine, RealmOptions,
    Runtime, Stencil, SIMPLE_GLOBAL_CLASS,
};

unsafe extern "C" fn build_id(id: *mut BuildIdCharVector) -> bool {
    let bytes = b"qjs-import-attributes";
    unsafe { SetBuildId(id, bytes.as_ptr() as *const c_char, bytes.len()) }
}

fn evaluate(cx: &mut JSContext, source: &str) -> JSVal {
    let options = CompileOptionsWrapper::new(cx, c"evaluate.js".to_owned(), 1);
    unsafe {
        rooted!(&in(cx) let global = CurrentGlobalOrNull(cx));
        rooted!(&in(cx) let mut rval = UndefinedValue());
        evaluate_script(cx, global.handle(), source, rval.handle_mut(), options).unwrap();
        rval.get()
    }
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

/// A module compiled with an import without a `type` attribute, and instantiated from its
/// stencil twice and from a decoded copy, imports a JavaScript module each time, with a getter for
/// `type` on `Object.prototype` that never runs.
#[test]
fn import_types_of_modules_from_stencils_are_as_compiled() {
    let engine = JSEngine::init().unwrap();
    unsafe { SetProcessBuildIdOp(Some(build_id)) };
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
    evaluate(
        cx,
        "globalThis.seen = 0;\n\
         Object.defineProperty(Object.prototype, 'type', {\n\
           configurable: true, get() { seen++; return 'json'; } });",
    );
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/a.js".to_owned(), 1);
    let source = "import x from './data' with { extra: 'other' };";
    let mut text = transform_str_to_source_text(source);
    let stencil =
        unsafe { Stencil::from_raw(CompileModuleScriptToStencil(cx, options.ptr, &mut text)) };
    assert!(!stencil.is_null());
    let (mut data, mut len) = (ptr::null_mut(), 0);
    let encoded = unsafe { EncodeStencil_C(cx.raw_cx(), *stencil, &mut data, &mut len) };
    assert_eq!(encoded, TranscodeResult::Ok);
    let mut decoded = ptr::null_mut();
    let result = unsafe { DecodeStencil_C(cx.raw_cx(), options.ptr, data, len, &mut decoded) };
    assert_eq!(result, TranscodeResult::Ok);
    unsafe { FreeTranscodeBuffer(data, len) };
    let decoded = unsafe {
        Stencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: decoded,
        })
    };
    let instantiate = instantiate_options(&options);
    for how in ["compiled", "first", "second", "decoded"] {
        let module = unsafe {
            match how {
                "compiled" => {
                    let mut text = transform_str_to_source_text(source);
                    CompileModule1(cx, options.ptr, &mut text)
                }
                "decoded" => InstantiateModuleStencil(cx, &instantiate, *decoded, ptr::null_mut()),
                _ => InstantiateModuleStencil(cx, &instantiate, *stencil, ptr::null_mut()),
            }
        };
        assert!(!module.is_null(), "{how}");
        rooted!(&in(cx) let module = module);
        let module_type = unsafe { GetRequestedModuleType(cx, module.handle(), 0) };
        assert_eq!(module_type, ModuleType::JavaScript, "{how}");
        assert_eq!(evaluate(cx, "seen").to_int32(), 0, "{how}");
    }
}
