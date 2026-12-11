/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![allow(unsafe_op_in_unsafe_fn)]

//! Off-thread compilation, frontend errors and stencil ownership.

use std::mem::MaybeUninit;
use std::sync::Arc;

use js::glue::CompileGlobalScriptToStencil_C;
use js::jsapi::{
    self, CallArgs, CompileModuleScriptToStencil, CompileModuleScriptToStencil1,
    CompileModuleScriptToStencil2, CompileModuleScriptToStencil3, HadFrontendErrors, Handle,
    HandleObject, HandleValueArray, IsCallable, JS_ClearPendingException, JSPROP_ENUMERATE, Value,
};
use js::jsval::{Int32Value, ObjectValue, UndefinedValue};
use js::offthread::{CompilationResult, FrontendContext, compile_to_stencil_offthread};
use js::rooted;
use js::rust::wrappers2::{
    Call, ConvertFrontendErrorsToRuntimeErrors, DecodeStencil, FinishCollectingDelazifications,
    FinishCollectingDelazifications1, GetModuleNamespace, GetModuleScript,
    InstantiateGlobalStencil, InstantiateModuleStencil, JS_ExecuteScript, ModuleEvaluate,
    ModuleLink, StartCollectingDelazifications, StartCollectingDelazifications1,
};
use js::rust::{
    CompileOptionsWrapper, JSEngine, OwningCompileOptionsWrapper, transform_str_to_source_text,
    transform_u16_to_source_text,
};

use crate::support::{Value as Observed, observe_field, with_global};

fn decode_failure(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        // SpiderMonkey reads its build id before validating the rest of a stencil. Register the
        // callback first, as its own stencil tests do, so malformed input reaches the decoder
        // instead of dereferencing an unset callback.
        jsapi::SetProcessBuildIdOp(Some(stencil_build_id));

        // SpiderMonkey requires both ends of a transcode range to be 8-byte aligned. A valid
        // build id followed by one content byte with a bad hash takes the failure path without
        // reading beyond the buffer.
        #[repr(align(8))]
        struct Aligned([u8; 32]);
        let build_id: &[u8] = if cfg!(all(target_pointer_width = "64", target_endian = "little")) {
            b"servo-contract-8l"
        } else if cfg!(all(target_pointer_width = "64", target_endian = "big")) {
            b"servo-contract-8b"
        } else if cfg!(all(target_pointer_width = "32", target_endian = "little")) {
            b"servo-contract-4l"
        } else {
            b"servo-contract-4b"
        };
        let mut bytes = Aligned([0; 32]);
        bytes.0[..4].copy_from_slice(&(build_id.len() as u32).to_ne_bytes());
        bytes.0[4..4 + build_id.len()].copy_from_slice(build_id);
        let content_length = 4 + build_id.len();
        bytes.0[content_length..content_length + 4].copy_from_slice(&1u32.to_ne_bytes());
        // The hash is deliberately wrong; the content byte follows the hash.
        bytes.0[content_length + 8] = b'x';
        let start = bytes.0.as_ptr() as *mut u8;
        let end = start.add(bytes.0.len());
        let range = jsapi::TranscodeRange {
            _phantom_0: std::marker::PhantomData,
            mStart: jsapi::mozilla::RangedPtr {
                _phantom_0: std::marker::PhantomData,
                mPtr: start,
            },
            mEnd: jsapi::mozilla::RangedPtr {
                _phantom_0: std::marker::PhantomData,
                mPtr: end,
            },
        };
        let options: jsapi::ReadOnlyDecodeOptions = std::mem::zeroed();

        let mut stencil = std::ptr::null_mut();
        let result = DecodeStencil(cx, &options, &range, &mut stencil);
        assert_eq!(result, jsapi::TranscodeResult::Failure_BadDecode);
        assert!(stencil.is_null());
        observe_field(
            "decode_bad_result",
            Observed::String("bad_decode".to_owned()),
        );
        observe_field(
            "decode_bad_stencil_absent",
            Observed::Boolean(stencil.is_null()),
        );

        let fc = FrontendContext::new();
        let mut stencil = std::ptr::null_mut();
        let result = jsapi::DecodeStencil1(*fc, &options, &range, &mut stencil);
        assert_eq!(result, jsapi::TranscodeResult::Failure_BadDecode);
        assert!(stencil.is_null());
        observe_field(
            "decode_bad_fc_stencil_absent",
            Observed::Boolean(stencil.is_null()),
        );
    });
}

unsafe extern "C" fn stencil_build_id(build_id: *mut jsapi::BuildIdCharVector) -> bool {
    js::glue::SetBuildId(build_id, c"servo-contract".as_ptr(), 14)
}

const DELAZIFICATION_RESULT_NEWLY_STARTED: i32 = 0;

fn delazifications(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"delazifications.js".to_owned(), 1);
        let fc = FrontendContext::new();
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let mut source = transform_str_to_source_text("function f() { return 40 + 2; } f();");
        let compiled =
            js::rust::wrappers2::CompileGlobalScriptToStencil(cx, options.ptr, &mut source);
        let stencil = compiled.mRawPtr;
        assert!(!stencil.is_null());
        let instantiate_options = (&owning).into();
        let script =
            InstantiateGlobalStencil(cx, &instantiate_options, stencil, std::ptr::null_mut());
        assert!(!script.is_null());
        rooted!(&in(cx) let script_handle = script);

        let mut result = jsapi::CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications(
            cx,
            script_handle.handle(),
            stencil,
            &mut result,
        ));
        assert_eq!(result as i32, DELAZIFICATION_RESULT_NEWLY_STARTED);
        observe_field("delazification_started", Observed::Boolean(true));

        let mut again = jsapi::CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications(
            cx,
            script_handle.handle(),
            stencil,
            &mut again,
        ));
        assert_eq!(again, jsapi::CollectDelazificationsResult::AlreadyStarted);
        observe_field("delazification_already_started", Observed::Boolean(true));

        let mut finished = std::ptr::null_mut();
        assert!(FinishCollectingDelazifications(
            cx,
            script_handle.handle(),
            &mut finished,
        ));
        assert_eq!(finished, stencil);
        observe_field("delazification_finished", Observed::Boolean(true));
        observe_field(
            "delazification_same_stencil",
            Observed::Boolean(finished == stencil),
        );
        jsapi::StencilRelease(finished);

        let mut second = std::ptr::null_mut();
        assert!(!FinishCollectingDelazifications(
            cx,
            script_handle.handle(),
            &mut second,
        ));
        assert!(second.is_null());
        crate::support::assert_exception_named(cx, "Error");
        observe_field("delazification_not_started", Observed::Boolean(true));

        jsapi::StencilRelease(stencil);

        let options = CompileOptionsWrapper::new(cx, c"delazifications-module.js".to_owned(), 1);
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let mut source = transform_str_to_source_text("export function f() { return 40 + 2; }");
        let compiled = CompileModuleScriptToStencil(cx.raw_cx(), options.ptr, &mut source);
        let stencil = compiled.mRawPtr;
        assert!(!stencil.is_null());
        let instantiate_options = (&owning).into();
        let module =
            InstantiateModuleStencil(cx, &instantiate_options, stencil, std::ptr::null_mut());
        assert!(!module.is_null());
        rooted!(&in(cx) let module_handle = module);
        assert!(!GetModuleScript(module_handle.handle()).is_null());

        let mut result = jsapi::CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications1(
            cx,
            module_handle.handle(),
            stencil,
            &mut result,
        ));
        assert_eq!(result as i32, DELAZIFICATION_RESULT_NEWLY_STARTED);
        observe_field("module_delazification_started", Observed::Boolean(true));

        let mut again = jsapi::CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications1(
            cx,
            module_handle.handle(),
            stencil,
            &mut again,
        ));
        assert_eq!(again, jsapi::CollectDelazificationsResult::AlreadyStarted);
        observe_field(
            "module_delazification_already_started",
            Observed::Boolean(true),
        );

        let mut finished = std::ptr::null_mut();
        assert!(FinishCollectingDelazifications1(
            cx,
            module_handle.handle(),
            &mut finished,
        ));
        assert_eq!(finished, stencil);
        observe_field("module_delazification_finished", Observed::Boolean(true));
        jsapi::StencilRelease(finished);

        jsapi::StencilRelease(stencil);
    });
}

unsafe fn execute(
    cx: &mut js::context::JSContext,
    script: *mut jsapi::JSScript,
) -> Result<Value, ()> {
    rooted!(&in(cx) let script = script);
    rooted!(&in(cx) let mut rval = UndefinedValue());
    if JS_ExecuteScript(cx, script.handle(), rval.handle_mut()) {
        Ok(rval.get())
    } else {
        Err(())
    }
}

fn offthread_success(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"stencil.js".to_owned(), 1);
        let result = compile_to_stencil_offthread(options.ptr, Arc::new("6 * 7".to_owned()), Some)
            .finish()
            .expect("off-thread compilation failed");
        let CompilationResult {
            stencil,
            mut storage,
            fc,
            compile_options,
        } = result;
        assert!(!HadFrontendErrors(*fc));
        let stencil = stencil.expect("no stencil");
        let instantiate_options = (&compile_options).into();
        let script =
            InstantiateGlobalStencil(cx, &instantiate_options, *stencil, storage.as_mut_ptr());
        assert!(!script.is_null());
        let instantiated_result = execute(cx, script).unwrap().to_int32();
        assert_eq!(instantiated_result, 42);
        observe_field(
            "offthread_result",
            Observed::Number(instantiated_result as f64),
        );

        rooted!(&in(cx) let script = script);
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
        let executed_result = rval.get().to_int32();
        assert_eq!(executed_result, 42);
        observe_field(
            "offthread_executed",
            Observed::Number(executed_result as f64),
        );

        jsapi::StencilAddRef(*stencil);
        jsapi::StencilRelease(*stencil);
    });
}

fn offthread_failure(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"bad-stencil.js".to_owned(), 1);
        let result =
            compile_to_stencil_offthread(options.ptr, Arc::new("var = ;".to_owned()), Some)
                .finish()
                .expect("off-thread compilation failed");
        let CompilationResult {
            stencil,
            fc,
            compile_options,
            ..
        } = result;
        assert!(stencil.is_none());
        observe_field(
            "failed_stencil_absent",
            Observed::Boolean(stencil.is_none()),
        );
        assert!(HadFrontendErrors(*fc));
        observe_field(
            "failed_had_errors",
            Observed::Boolean(HadFrontendErrors(*fc)),
        );
        assert!(ConvertFrontendErrorsToRuntimeErrors(
            cx,
            *fc,
            compile_options.read_only()
        ));
        crate::support::assert_exception_named(cx, "SyntaxError");
        observe_field("failed_has_exception", Observed::Boolean(true));
    });
}

fn explicit_stencil(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"stencil-raw.js".to_owned(), 1);
        let fc = FrontendContext::new();
        fc.set_stack_quota(jsapi::ThreadStackQuotaForSize(2 * 1024 * 1024));
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let mut stencil = MaybeUninit::uninit();
        let mut source = transform_str_to_source_text("21 + 21");
        CompileGlobalScriptToStencil_C(*fc, owning.read_only(), &mut source, stencil.as_mut_ptr());
        let stencil = stencil.assume_init();
        assert!(!HadFrontendErrors(*fc));
        observe_field(
            "explicit_had_errors",
            Observed::Boolean(HadFrontendErrors(*fc)),
        );
        assert!(!stencil.mRawPtr.is_null());
        observe_field(
            "explicit_stencil_non_null",
            Observed::Boolean(!stencil.mRawPtr.is_null()),
        );
        jsapi::StencilAddRef(stencil.mRawPtr);
        jsapi::StencilRelease(stencil.mRawPtr);
        jsapi::StencilRelease(stencil.mRawPtr);
        observe_field("explicit_refcount_balanced", Observed::Boolean(true));
    });
}

/// Links and evaluates a module record instantiated from a stencil, returning it for its exports.
unsafe fn link_and_evaluate(
    cx: &mut js::context::JSContext,
    module: *mut jsapi::JSObject,
) -> *mut jsapi::JSObject {
    rooted!(&in(cx) let module = module);
    rooted!(&in(cx) let host_defined = UndefinedValue());
    rooted!(&in(cx) let mut promise = std::ptr::null_mut::<jsapi::JSObject>());
    assert!(js::rust::wrappers2::LoadRequestedModules1(
        cx,
        module.handle(),
        host_defined.handle(),
        promise.handle_mut(),
    ));
    assert!(ModuleLink(cx, module.handle()));
    rooted!(&in(cx) let mut evaluation = UndefinedValue());
    assert!(ModuleEvaluate(cx, module.handle(), evaluation.handle_mut()));
    module.get()
}

/// The numeric export `name` of a linked and evaluated module.
unsafe fn module_export_number(
    cx: &mut js::context::JSContext,
    module: *mut jsapi::JSObject,
    name: &std::ffi::CStr,
) -> f64 {
    let namespace = GetModuleNamespace(cx, js::rust::Handle::from_marked_location(&module));
    assert!(!namespace.is_null());
    let value = crate::support::get_property(cx, ObjectValue(namespace), name);
    match crate::support::observe(cx, value) {
        Observed::Number(value) => value,
        other => panic!("module export {name:?} must be a number, got {other:?}"),
    }
}

/// Defines `import.meta.marker = 5` for a module, like the embedder's metadata hook.
unsafe extern "C" fn define_meta(
    cx: *mut jsapi::JSContext,
    _module: HandleObject,
    meta: HandleObject,
) -> bool {
    let marker = Int32Value(5);
    let marker = Handle::from_marked_location(&marker);
    jsapi::JS_DefineProperty(
        cx,
        meta,
        c"marker".as_ptr(),
        marker,
        JSPROP_ENUMERATE as u32,
    )
}

/// A module compiled to a stencil and instantiated from it links and evaluates like one compiled
/// with `CompileModule1`.
fn module_stencil(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        jsapi::SetModuleMetadataHook(jsapi::JS_GetRuntime(cx.raw_cx()), Some(define_meta));
        let options = CompileOptionsWrapper::new(cx, c"stencil-module.js".to_owned(), 1);
        let fc = FrontendContext::new();
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let mut source = transform_str_to_source_text(
            "export const answer = 6 * 7; export const meta = import.meta.marker;",
        );
        let stencil = CompileModuleScriptToStencil(cx.raw_cx(), owning.read_only(), &mut source);
        let stencil = stencil.mRawPtr;
        assert!(!stencil.is_null(), "module stencil must be non-null");
        observe_field(
            "module_stencil_non_null",
            Observed::Boolean(!stencil.is_null()),
        );

        let instantiate_options = (&owning).into();
        let module =
            InstantiateModuleStencil(cx, &instantiate_options, stencil, std::ptr::null_mut());
        observe_field("module_instantiated", Observed::Boolean(!module.is_null()));
        assert!(!module.is_null(), "module stencil must instantiate");
        rooted!(&in(cx) let module = link_and_evaluate(cx, module));
        let answer = module_export_number(cx, module.get(), c"answer");
        assert_eq!(answer, 42.0);
        observe_field("module_answer", Observed::Number(answer));
        let meta = module_export_number(cx, module.get(), c"meta");
        assert_eq!(meta, 5.0);
        observe_field("module_import_meta_marker", Observed::Number(meta));
        jsapi::StencilRelease(stencil);

        // The UTF-16 overload compiled with the calling context.
        let options = CompileOptionsWrapper::new(cx, c"stencil-module-utf16.js".to_owned(), 1);
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let source: Vec<u16> = "export const utf16 = 8;".encode_utf16().collect();
        let stencil = CompileModuleScriptToStencil1(
            cx.raw_cx(),
            owning.read_only(),
            &mut transform_u16_to_source_text(&source),
        )
        .mRawPtr;
        assert!(!stencil.is_null());
        let instantiate_options = (&owning).into();
        let module =
            InstantiateModuleStencil(cx, &instantiate_options, stencil, std::ptr::null_mut());
        assert!(!module.is_null());
        rooted!(&in(cx) let module = link_and_evaluate(cx, module));
        let utf16 = module_export_number(cx, module.get(), c"utf16");
        assert_eq!(utf16, 8.0);
        observe_field("module_utf16_answer", Observed::Number(utf16));
        jsapi::StencilRelease(stencil);

        // The UTF-16 overload compiled with a caller's frontend context.
        let options = CompileOptionsWrapper::new(cx, c"stencil-module-utf16-fc.js".to_owned(), 1);
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let source: Vec<u16> = "export const utf16_fc = 9;".encode_utf16().collect();
        let stencil = CompileModuleScriptToStencil3(
            *fc,
            owning.read_only(),
            &mut transform_u16_to_source_text(&source),
        )
        .mRawPtr;
        assert!(!stencil.is_null());
        assert!(!HadFrontendErrors(*fc));
        let instantiate_options = (&owning).into();
        let module =
            InstantiateModuleStencil(cx, &instantiate_options, stencil, std::ptr::null_mut());
        assert!(!module.is_null());
        rooted!(&in(cx) let module = link_and_evaluate(cx, module));
        let utf16_fc = module_export_number(cx, module.get(), c"utf16_fc");
        assert_eq!(utf16_fc, 9.0);
        observe_field("module_utf16_fc_answer", Observed::Number(utf16_fc));
        jsapi::StencilRelease(stencil);
    });
}

/// A frontend context passed to `CompileModuleScriptToStencil2` records a module's compile error,
/// which becomes the caller's error through `ConvertFrontendErrorsToRuntimeErrors`.
fn module_stencil_failure(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"bad-module-stencil.js".to_owned(), 1);
        let fc = FrontendContext::new();
        let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
        let mut source = transform_str_to_source_text("export const = 1;");
        let stencil = CompileModuleScriptToStencil2(*fc, owning.read_only(), &mut source);
        let refused = stencil.mRawPtr.is_null();
        observe_field("module_failed_stencil_absent", Observed::Boolean(refused));
        assert!(refused, "an invalid module must produce no stencil");
        assert!(HadFrontendErrors(*fc));
        observe_field(
            "module_failed_had_errors",
            Observed::Boolean(HadFrontendErrors(*fc)),
        );
        assert!(ConvertFrontendErrorsToRuntimeErrors(
            cx,
            *fc,
            owning.read_only()
        ));
        crate::support::assert_exception_named(cx, "SyntaxError");
    });
}

/// A module stencil compiled with a context throws its compile error in that context.
fn module_stencil_context_failure(engine: &JSEngine) {
    with_global(engine, |cx, _global| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"bad-module-stencil-utf8.js".to_owned(), 1);
        let mut source = transform_str_to_source_text("export const = 1;");
        let stencil = CompileModuleScriptToStencil(cx.raw_cx(), options.ptr, &mut source);
        assert!(stencil.mRawPtr.is_null());
        let utf8_pending = jsapi::JS_IsExceptionPending(cx.raw_cx());
        observe_field(
            "module_context_failed_utf8",
            Observed::Boolean(utf8_pending),
        );
        assert!(
            utf8_pending,
            "a failed context compilation must leave an exception"
        );
        crate::support::assert_exception_named(cx, "SyntaxError");
        JS_ClearPendingException(cx.raw_cx());

        let options = CompileOptionsWrapper::new(cx, c"bad-module-stencil-utf16.js".to_owned(), 1);
        let source: Vec<u16> = "export const = 1;".encode_utf16().collect();
        let stencil = CompileModuleScriptToStencil1(
            cx.raw_cx(),
            options.ptr,
            &mut transform_u16_to_source_text(&source),
        );
        assert!(stencil.mRawPtr.is_null());
        let utf16_pending = jsapi::JS_IsExceptionPending(cx.raw_cx());
        observe_field(
            "module_context_failed_utf16",
            Observed::Boolean(utf16_pending),
        );
        assert!(
            utf16_pending,
            "a failed context compilation must leave an exception"
        );
        crate::support::assert_exception_named(cx, "SyntaxError");
        JS_ClearPendingException(cx.raw_cx());
    });
}

/// `JS_DefineUCFunction` defines a function under a UTF-16 name.
fn define_uc_function(engine: &JSEngine) {
    with_global(engine, |cx, global| unsafe {
        unsafe extern "C" fn one(
            _cx: *mut js::jsapi::JSContext,
            argc: std::os::raw::c_uint,
            args: *mut Value,
        ) -> bool {
            CallArgs::from_vp(args, argc).rval().set(Int32Value(1));
            true
        }
        let name: Vec<u16> = "ucFunc".encode_utf16().collect();
        let function = jsapi::JS_DefineUCFunction(
            cx.raw_cx(),
            global.into(),
            name.as_ptr(),
            name.len(),
            Some(one),
            0,
            jsapi::JSPROP_ENUMERATE as u32,
        );
        observe_field(
            "uc_function_defined",
            Observed::Boolean(!function.is_null()),
        );
        assert!(!function.is_null());
        let function_object = jsapi::JS_GetFunctionObject(function);
        let callable = IsCallable(function_object);
        observe_field("uc_function_callable", Observed::Boolean(callable));
        assert!(callable);
        rooted!(&in(cx) let function_value = ObjectValue(function_object));
        rooted!(&in(cx) let this = UndefinedValue());
        rooted!(&in(cx) let mut rval = UndefinedValue());
        let argv = HandleValueArray::empty();
        assert!(Call(
            cx,
            this.handle(),
            function_value.handle(),
            &argv,
            rval.handle_mut()
        ));
        assert_eq!(rval.get().to_int32(), 1);
        observe_field("uc_function_result", Observed::Number(1.0));
    });
}

pub fn run(engine: &JSEngine) {
    let mut steps = crate::support::Steps::new(
        "stencil.offthread_compile_instantiate",
        &[
            "CompileGlobalScriptToStencil_C",
            "CompileModuleScriptToStencil",
            "CompileModuleScriptToStencil1",
            "CompileModuleScriptToStencil2",
            "CompileModuleScriptToStencil3",
            "ConvertFrontendErrorsToRuntimeErrors",
            "DecodeStencil",
            "DecodeStencil1",
            "DeleteOwningCompileOptions",
            "DestroyFrontendContext",
            "FinishCollectingDelazifications",
            "FinishCollectingDelazifications1",
            "HadFrontendErrors",
            "InstantiateGlobalStencil",
            "InstantiateModuleStencil",
            "JS_DefineProperty",
            "JS_ClearPendingException",
            "JS_IsExceptionPending",
            "JS_DefineUCFunction",
            "JS_GetFunctionObject",
            "JS_GetRuntime",
            "NewFrontendContext",
            "OwningCompileOptions_for_fc",
            "PrepareForInstantiate",
            "Call",
            "IsCallable",
            "LoadRequestedModules1",
            "ModuleEvaluate",
            "ModuleLink",
            "SetNativeStackQuota",
            "SetModuleMetadataHook",
            "StartCollectingDelazifications",
            "StartCollectingDelazifications1",
            "StencilAddRef",
            "StencilRelease",
            "ThreadStackQuotaForSize",
        ],
    );
    steps.step("decode_failure", || decode_failure(engine));
    steps.step("delazifications", || delazifications(engine));
    steps.step("offthread_success", || offthread_success(engine));
    steps.step("offthread_failure", || offthread_failure(engine));
    steps.step("explicit_stencil", || explicit_stencil(engine));
    steps.step("module_stencil", || module_stencil(engine));
    steps.step("module_stencil_failure", || module_stencil_failure(engine));
    steps.step("module_stencil_context_failure", || {
        module_stencil_context_failure(engine)
    });
    steps.step("define_uc_function", || define_uc_function(engine));
    steps.finish();
}
