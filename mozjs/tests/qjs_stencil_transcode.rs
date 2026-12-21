/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: servo-ohos's stencil transcoding glue (`EncodeStencil_C`, `DecodeStencil_C`),
//! as its mozjs patch tests it on SpiderMonkey (`mozjs/tests/stencil_transcode.rs`), and the
//! checks of the encoded header.

use std::cell::RefCell;
use std::ffi::c_void;
use std::os::raw::c_char;
use std::ptr;
use std::sync::{Mutex, MutexGuard, OnceLock};

use mozjs::context::JSContext;
use mozjs::glue::{
    DecodeStencilOffThread_C, DecodeStencil_C, EncodeStencilOffThread_C, EncodeStencil_C,
    FreeTranscodeBuffer, SetBuildId,
};
use mozjs::jsapi::JS::{CollectDelazificationsResult, Stencil, TranscodeResult};
use mozjs::jsapi::{
    self, already_AddRefed, AbortCollectingDelazifications, BuildIdCharVector, HandleObject,
    InstantiateOptions, IsStencilCacheable, JSContext as RawJSContext, OnNewGlobalHookOption,
    PromiseRejectionHandlingState, SetProcessBuildIdOp,
};
use mozjs::jsval::{JSVal, UndefinedValue};
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CompileGlobalScriptToStencil, CompileModuleScriptToStencil, InstantiateGlobalStencil,
    InstantiateModuleStencil, JS_ClearPendingException, JS_ExecuteScript, JS_IsExceptionPending,
    JS_NewGlobalObject, ModuleEvaluate, ModuleLink, StartCollectingDelazifications,
};
use mozjs::rust::{
    evaluate_script, transform_str_to_source_text, CompileOptionsWrapper, JSEngine, JSEngineHandle,
    RealmOptions, Runtime, Stencil as OwnedStencil, SIMPLE_GLOBAL_CLASS,
};

const SOURCE: &str = "function inner(a) { return a * 2; }\n\
                      function unused(b) { return b + 1; }\n\
                      inner(21);\n";

unsafe extern "C" fn this_build(build_id: *mut BuildIdCharVector) -> bool {
    let id = b"stencil-transcode-test";
    unsafe { SetBuildId(build_id, id.as_ptr() as *const c_char, id.len()) }
}

unsafe extern "C" fn other_build(build_id: *mut BuildIdCharVector) -> bool {
    let id = b"another-build";
    unsafe { SetBuildId(build_id, id.as_ptr() as *const c_char, id.len()) }
}

unsafe extern "C" fn failing_build(_build_id: *mut BuildIdCharVector) -> bool {
    false
}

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

/// The build id op is the process's, so the tests that change it take turns.
fn build_id_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe { SetProcessBuildIdOp(Some(this_build)) };
    guard
}

/// Runs `f` in a new global's realm, in a runtime of its own.
fn with_global(f: impl FnOnce(&mut JSContext)) {
    let _lock = build_id_lock();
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
        let mut realm = AutoRealm::new_from_handle(cx, global.handle());
        f(&mut realm);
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

fn encode(cx: &mut JSContext, stencil: *mut Stencil) -> Result<Vec<u8>, TranscodeResult> {
    let mut data = ptr::null_mut();
    let mut len = 0;
    let result = unsafe { EncodeStencil_C(cx.raw_cx(), stencil, &mut data, &mut len) };
    if result != TranscodeResult::Ok {
        assert!(data.is_null());
        return Err(result);
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
    unsafe { FreeTranscodeBuffer(data, len) };
    Ok(bytes)
}

fn decode(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    bytes: &[u8],
) -> Result<OwnedStencil, TranscodeResult> {
    let mut stencil: *mut Stencil = ptr::null_mut();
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
        OwnedStencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: stencil,
        })
    })
}

fn compile(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    source: &str,
    module: bool,
) -> OwnedStencil {
    let mut source = transform_str_to_source_text(source);
    let stencil = unsafe {
        OwnedStencil::from_raw(if module {
            CompileModuleScriptToStencil(cx, options.ptr, &mut source)
        } else {
            CompileGlobalScriptToStencil(cx, options.ptr, &mut source)
        })
    };
    assert!(!stencil.is_null());
    stencil
}

/// Runs a script stencil in the current global and returns its completion value.
fn run(cx: &mut JSContext, options: &CompileOptionsWrapper, stencil: &OwnedStencil) -> JSVal {
    unsafe {
        rooted!(&in(cx) let script = InstantiateGlobalStencil(
            cx,
            &instantiate_options(options),
            **stencil,
            ptr::null_mut(),
        ));
        assert!(!script.is_null());
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
        rval.get()
    }
}

#[test]
fn stencil_round_trip() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/a.js".to_owned(), 1);
        let stencil = compile(cx, &options, SOURCE, false);
        assert!(IsStencilCacheable(*stencil));

        rooted!(&in(cx) let script = InstantiateGlobalStencil(
            cx,
            &instantiate_options(&options),
            *stencil,
            ptr::null_mut(),
        ));
        assert!(!script.is_null());
        let mut collecting = CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications(
            cx,
            script.handle(),
            *stencil,
            &mut collecting,
        ));
        assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
        let before_run = encode(cx, *stencil).expect("encode before running");
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
        assert_eq!(rval.get().to_int32(), 42);
        AbortCollectingDelazifications(script.get());
        // QuickJS compiles every function at once, so running adds nothing, unlike in
        // SpiderMonkey, whose encoding then carries inner()'s bytecode too.
        let after_run = encode(cx, *stencil).expect("encode after running");
        assert_eq!(after_run, before_run);

        // A decoded stencil runs like the compiled one, in a fresh global.
        let decoded = decode(cx, &options, &after_run).expect("decode");
        rooted!(&in(cx) let global2 = JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        let mut realm2 = AutoRealm::new_from_handle(cx, global2.handle());
        let cx = &mut *realm2;
        assert_eq!(run(cx, &options, &decoded).to_int32(), 42);

        // The source text of its functions travels with the stencil.
        rooted!(&in(cx) let mut text = UndefinedValue());
        let eval_options = CompileOptionsWrapper::new(cx, c"check".to_owned(), 1);
        assert!(evaluate_script(
            cx,
            global2.handle(),
            "inner.toString() === 'function inner(a) { return a * 2; }'",
            text.handle_mut(),
            eval_options,
        )
        .is_ok());
        assert!(text.get().to_boolean());

        // So does the rest: encoding the decoded stencil gives the same bytes.
        assert_eq!(encode(cx, *decoded).expect("re-encode"), after_run);

        // Truncated data is rejected, not misread.
        for len in [0, 4, 7, 8, 12, after_run.len() / 2, after_run.len() - 1] {
            assert_eq!(
                decode(cx, &options, &after_run[..len]).err(),
                Some(TranscodeResult::Failure_BadDecode),
                "{len} bytes"
            );
        }

        // Data from another build is rejected.
        SetProcessBuildIdOp(Some(other_build));
        assert_eq!(
            decode(cx, &options, &after_run).err(),
            Some(TranscodeResult::Failure_BadBuildId)
        );
        SetProcessBuildIdOp(Some(this_build));
    });
}

#[test]
fn module_round_trip() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/m.js".to_owned(), 1);
        let stencil = compile(
            cx,
            &options,
            "globalThis.answer = import.meta !== undefined ? 42 : 0;",
            true,
        );
        let bytes = encode(cx, *stencil).expect("encode");
        let decoded = decode(cx, &options, &bytes).expect("decode");
        // A module stencil is no script.
        rooted!(&in(cx) let script = InstantiateGlobalStencil(
            cx,
            &instantiate_options(&options),
            *decoded,
            ptr::null_mut(),
        ));
        assert!(script.is_null());
        assert!(JS_IsExceptionPending(cx));
        JS_ClearPendingException(cx);

        rooted!(&in(cx) let module = InstantiateModuleStencil(
            cx,
            &instantiate_options(&options),
            *decoded,
            ptr::null_mut(),
        ));
        assert!(!module.is_null());
        assert!(ModuleLink(cx, module.handle()));
        rooted!(&in(cx) let mut promise = UndefinedValue());
        assert!(ModuleEvaluate(cx, module.handle(), promise.handle_mut()));
        let check = CompileOptionsWrapper::new(cx, c"check".to_owned(), 1);
        let global = mozjs::rust::wrappers2::CurrentGlobalOrNull(cx);
        rooted!(&in(cx) let global = global);
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(evaluate_script(
            cx,
            global.handle(),
            "globalThis.answer",
            rval.handle_mut(),
            check
        )
        .is_ok());
        assert_eq!(rval.get().to_int32(), 42);
    });
}

thread_local!(static MUTED: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) });

unsafe extern "C" fn track_rejection(
    _: *mut RawJSContext,
    muted_errors: bool,
    _: HandleObject,
    _: PromiseRejectionHandlingState,
    _: *mut c_void,
) {
    MUTED.with(|m| m.borrow_mut().push(muted_errors));
}

/// Muted errors are in the encoding, as SpiderMonkey keeps them with the source, and not taken from
/// the decode options: a decoded script runs muted exactly when it was compiled muted.
#[test]
fn muted_errors_survive() {
    with_global(|cx| unsafe {
        jsapi::SetPromiseRejectionTrackerCallback(
            cx.raw_cx(),
            Some(track_rejection),
            ptr::null_mut(),
        );
        let mut muted = CompileOptionsWrapper::new(cx, c"https://other.example/a.js".to_owned(), 1);
        muted.set_muted_errors(true);
        let open = CompileOptionsWrapper::new(cx, c"https://example.com/a.js".to_owned(), 1);
        for (compiled_with, decoded_with, expected) in
            [(&muted, &open, true), (&open, &muted, false)]
        {
            let stencil = compile(cx, compiled_with, "Promise.reject(1)", false);
            let bytes = encode(cx, *stencil).unwrap();
            let decoded = decode(cx, decoded_with, &bytes).unwrap();
            MUTED.with(|m| m.borrow_mut().clear());
            run(cx, decoded_with, &decoded);
            assert_eq!(MUTED.with(|m| m.borrow().clone()), [expected]);
        }
    });
}

/// Damaged headers and anything after the encoding are rejected.
#[test]
fn damaged_encodings_are_rejected() {
    with_global(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"a.js".to_owned(), 1);
        let stencil = compile(cx, &options, SOURCE, false);
        let bytes = encode(cx, *stencil).unwrap();
        // Magic, format version, kind and flags.
        for (offset, value) in [(0, b'X'), (4, 0xff), (6, 2), (7, 0x80)] {
            let mut damaged = bytes.clone();
            damaged[offset] = value;
            assert_eq!(
                decode(cx, &options, &damaged).err(),
                Some(TranscodeResult::Failure_BadDecode),
                "byte {offset}"
            );
        }
        // A changed build id.
        let mut damaged = bytes.clone();
        damaged[12] ^= 1;
        assert_eq!(
            decode(cx, &options, &damaged).err(),
            Some(TranscodeResult::Failure_BadBuildId)
        );
        // Lengths beyond the end, of the build id and of the bytecode.
        let build_id_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        for offset in [8, 12 + build_id_len] {
            for len in [u32::MAX, (bytes.len() - offset) as u32] {
                let mut damaged = bytes.clone();
                damaged[offset..offset + 4].copy_from_slice(&len.to_le_bytes());
                assert_eq!(
                    decode(cx, &options, &damaged).err(),
                    Some(TranscodeResult::Failure_BadDecode),
                    "length {len} at {offset}"
                );
            }
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            decode(cx, &options, &longer).err(),
            Some(TranscodeResult::Failure_BadDecode)
        );
        // Not a stencil of this shim at all, such as SpiderMonkey's.
        assert_eq!(
            decode(cx, &options, b"\x11\0\0\0servo-contract-8l").err(),
            Some(TranscodeResult::Failure_BadDecode)
        );
    });
}

/// Without a build id, nothing is encoded or decoded, and the context gets an exception.
#[test]
fn no_build_id() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"a.js".to_owned(), 1);
        let stencil = compile(cx, &options, "1", false);
        let bytes = encode(cx, *stencil).unwrap();
        for op in [None, Some(failing_build as _)] {
            SetProcessBuildIdOp(op);
            assert_eq!(encode(cx, *stencil).err(), Some(TranscodeResult::Throw));
            assert!(JS_IsExceptionPending(cx));
            JS_ClearPendingException(cx);
            assert_eq!(
                decode(cx, &options, &bytes).err(),
                Some(TranscodeResult::Throw)
            );
            assert!(JS_IsExceptionPending(cx));
            JS_ClearPendingException(cx);
        }
        SetProcessBuildIdOp(Some(this_build));
    });
}

/// The frontend context forms encode and decode the same bytes.
#[test]
fn off_thread_forms() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"a.js".to_owned(), 1);
        let stencil = compile(cx, &options, "6 * 7", false);
        let bytes = encode(cx, *stencil).unwrap();
        let fc = mozjs::offthread::FrontendContext::new();
        let mut data = ptr::null_mut();
        let mut len = 0;
        assert_eq!(
            EncodeStencilOffThread_C(*fc, *stencil, &mut data, &mut len),
            TranscodeResult::Ok
        );
        assert_eq!(std::slice::from_raw_parts(data, len), &bytes[..]);
        FreeTranscodeBuffer(data, len);
        let mut decoded = ptr::null_mut();
        assert_eq!(
            DecodeStencilOffThread_C(*fc, options.ptr, bytes.as_ptr(), bytes.len(), &mut decoded),
            TranscodeResult::Ok
        );
        let decoded = OwnedStencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: decoded,
        });
        assert_eq!(run(cx, &options, &decoded).to_int32(), 42);
    });
}

fn encode_without_source(cx: &mut JSContext, stencil: *mut Stencil) -> Vec<u8> {
    let (mut data, mut len) = (ptr::null_mut(), 0);
    unsafe {
        assert_eq!(
            mozjs::quickjs::encode_stencil_without_source(
                cx.raw_cx(),
                stencil,
                &mut data,
                &mut len
            ),
            TranscodeResult::Ok
        );
        let bytes = std::slice::from_raw_parts(data, len).to_vec();
        FreeTranscodeBuffer(data, len);
        bytes
    }
}

/// Decodes `bytes`, given `text`.
fn decode_given(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    bytes: &[u8],
    text: &str,
) -> Result<OwnedStencil, TranscodeResult> {
    let mut stencil = ptr::null_mut();
    let result = unsafe {
        mozjs::quickjs::decode_stencil_with_source(
            cx.raw_cx(),
            options.ptr,
            bytes.as_ptr(),
            bytes.len(),
            text,
            &mut stencil,
        )
    };
    if result != TranscodeResult::Ok {
        assert!(stencil.is_null());
        return Err(result);
    }
    Ok(unsafe {
        OwnedStencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: stencil,
        })
    })
}

/// The text given to a decoder of an encoding without it must have the encoded text's length:
/// another is rejected by the decoder.
#[test]
fn given_text_has_the_encoded_length() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/t.js".to_owned(), 1);
        let stencil = compile(cx, &options, SOURCE, false);
        let without = encode_without_source(cx, *stencil);
        let longer = format!("{SOURCE} ");
        for text in [&longer[..], &SOURCE[..SOURCE.len() - 1], ""] {
            assert_eq!(
                decode_given(cx, &options, &without, text).err(),
                Some(TranscodeResult::Failure_BadDecode)
            );
            assert!(!JS_IsExceptionPending(cx));
        }
        let decoded = decode_given(cx, &options, &without, SOURCE).unwrap();
        assert_eq!(run(cx, &options, &decoded).to_int32(), 42);
    });
}

/// An encoding without the script's text has none of it: neither the stencil's part nor the
/// bytecode, whose functions only keep their ranges.
#[test]
fn encoding_without_text_has_none() {
    const MARKED: &str = "function f() { /* the text of f */ return 1; }\nf();\n";
    with_global(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/m.js".to_owned(), 1);
        let marker = b"the text of f";
        let has_marker = |bytes: &[u8]| bytes.windows(marker.len()).any(|w| w == marker);
        let stencil = compile(cx, &options, MARKED, false);
        let with_text = encode(cx, *stencil).unwrap();
        let without = encode_without_source(cx, *stencil);
        assert!(has_marker(&with_text));
        assert!(!has_marker(&without));
        assert_eq!(with_text.len() - without.len(), MARKED.len());
    });
}

/// Functions keep their source through an encoding with the script's text, and through one
/// without it when the decoder is given the text (patch Q81).
#[test]
fn function_source_survives_transcoding() {
    const TO_STRING: &str = "function f(a) { return a * 2; }\n\
                             f.toString() === 'function f(a) { return a * 2; }';\n";
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/f.js".to_owned(), 3);
        let stencil = compile(cx, &options, TO_STRING, false);
        let with_text = encode(cx, *stencil).unwrap();
        let decoded = decode(cx, &options, &with_text).unwrap();
        assert!(run(cx, &options, &decoded).to_boolean());

        let mut data = ptr::null_mut();
        let mut len = 0;
        assert_eq!(
            mozjs::quickjs::encode_stencil_without_source(
                cx.raw_cx(),
                *stencil,
                &mut data,
                &mut len
            ),
            TranscodeResult::Ok
        );
        let without = std::slice::from_raw_parts(data, len).to_vec();
        FreeTranscodeBuffer(data, len);
        assert_eq!(without.len() + TO_STRING.len(), with_text.len());
        assert_eq!(
            decode(cx, &options, &without).err(),
            Some(TranscodeResult::Failure_BadDecode)
        );
        let mut decoded = ptr::null_mut();
        assert_eq!(
            mozjs::quickjs::decode_stencil_with_source(
                cx.raw_cx(),
                options.ptr,
                without.as_ptr(),
                without.len(),
                TO_STRING,
                &mut decoded
            ),
            TranscodeResult::Ok
        );
        let decoded = OwnedStencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: decoded,
        });
        assert!(run(cx, &options, &decoded).to_boolean());
    });
}
