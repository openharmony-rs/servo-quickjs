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
    CompileGlobalScriptToStencil_C, DecodeStencilOffThread_C, DecodeStencil_C,
    EncodeStencilOffThread_C, EncodeStencil_C, FreeTranscodeBuffer, SetBuildId,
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

/// Decodes `bytes`, given `text`, and borrowing them if `borrow`.
fn decode_given(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    bytes: &[u8],
    text: Option<&str>,
    borrow: bool,
) -> Result<OwnedStencil, TranscodeResult> {
    let mut stencil = ptr::null_mut();
    let result = unsafe {
        if borrow {
            mozjs::quickjs::decode_stencil_borrowing(
                cx.raw_cx(),
                options.ptr,
                bytes.as_ptr(),
                bytes.len(),
                text,
                &mut stencil,
            )
        } else {
            mozjs::quickjs::decode_stencil_with_source(
                cx.raw_cx(),
                options.ptr,
                bytes.as_ptr(),
                bytes.len(),
                text.unwrap(),
                &mut stencil,
            )
        }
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
        for borrow in [false, true] {
            for text in [&longer[..], &SOURCE[..SOURCE.len() - 1], ""] {
                assert_eq!(
                    decode_given(cx, &options, &without, Some(text), borrow).err(),
                    Some(TranscodeResult::Failure_BadDecode)
                );
                assert!(!JS_IsExceptionPending(cx));
            }
            let decoded = decode_given(cx, &options, &without, Some(SOURCE), borrow).unwrap();
            assert_eq!(run(cx, &options, &decoded).to_int32(), 42);
        }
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

/// A stencil decoded without copying reads its bytecode from the caller's buffer, which outlives
/// it.
#[test]
fn borrowing_decode() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/b.js".to_owned(), 1);
        let stencil = compile(cx, &options, SOURCE, false);
        let with_text = encode(cx, *stencil).unwrap();
        let (mut data, mut len) = (ptr::null_mut(), 0);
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
        for (bytes, source) in [(&with_text, None), (&without, Some(SOURCE))] {
            let buffer = bytes.clone();
            let mut decoded = ptr::null_mut();
            assert_eq!(
                mozjs::quickjs::decode_stencil_borrowing(
                    cx.raw_cx(),
                    options.ptr,
                    buffer.as_ptr(),
                    buffer.len(),
                    source,
                    &mut decoded
                ),
                TranscodeResult::Ok
            );
            let decoded = OwnedStencil::from_raw(already_AddRefed {
                _phantom_0: Default::default(),
                mRawPtr: decoded,
            });
            assert_eq!(run(cx, &options, &decoded).to_int32(), 42);
            assert_eq!(encode(cx, *decoded).unwrap(), with_text);
            drop(decoded);
            drop(buffer);
        }
    });
}

const LIVE: &str = "var total = 0;\n\
                    class Point { constructor(x) { this.x = x; } get double() { return this.x * 2; } }\n\
                    function sum(list) { let s = 0; for (const p of list) s += p.double; return s; }\n\
                    for (let i = 0; i < 300; i++) total += sum([new Point(i), new Point(1)]);\n\
                    const o = { a: 1, b: 'xy' };\n\
                    for (let i = 0; i < 300; i++) total += o.a + o.b.length + (i >>> 1);\n\
                    total;\n";
const LIVE_TOTAL: i32 = 113_550;

/// A stencil compiled by a frontend context, as off the main thread.
fn compile_in_own_runtime(options: &CompileOptionsWrapper, source: &str) -> OwnedStencil {
    let fc = mozjs::offthread::FrontendContext::new();
    let mut stencil = std::mem::MaybeUninit::uninit();
    unsafe {
        CompileGlobalScriptToStencil_C(
            *fc,
            options.ptr,
            &mut transform_str_to_source_text(source),
            stencil.as_mut_ptr(),
        );
        let stencil = OwnedStencil::from_raw(stencil.assume_init());
        assert!(!stencil.is_null());
        stencil
    }
}

fn instantiate(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    stencil: &OwnedStencil,
) -> *mut jsapi::JSScript {
    let script = unsafe {
        InstantiateGlobalStencil(
            cx,
            &instantiate_options(options),
            **stencil,
            ptr::null_mut(),
        )
    };
    assert!(!script.is_null());
    script
}

/// A script compiled with a context is compiled in its realm. The first instantiation
/// there gets that code; its encoding, written when asked for and after the code ran, has the bytes
/// of one compiled in a runtime of its own, and it instantiates in other realms.
#[test]
fn live_stencils() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/live.js".to_owned(), 1);
        let own = compile_in_own_runtime(&options, LIVE);
        let live = compile(cx, &options, LIVE, false);

        rooted!(&in(cx) let script = instantiate(cx, &options, &live));
        let mut collecting = CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications(
            cx,
            script.handle(),
            *live,
            &mut collecting,
        ));
        assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
        assert_eq!(rval.get().to_int32(), LIVE_TOTAL);
        AbortCollectingDelazifications(script.get());
        // Ending the collection wrote the bytecode from the code that ran, which any thread can
        // now encode.
        let own_bytes = encode(cx, *own).unwrap();
        let fc = mozjs::offthread::FrontendContext::new();
        let (mut data, mut len) = (ptr::null_mut(), 0);
        assert_eq!(
            EncodeStencilOffThread_C(*fc, *live, &mut data, &mut len),
            TranscodeResult::Ok
        );
        assert_eq!(std::slice::from_raw_parts(data, len), &own_bytes[..]);
        FreeTranscodeBuffer(data, len);
        // A second instantiation is a script of its own, read from that bytecode.
        rooted!(&in(cx) let second = instantiate(cx, &options, &live));
        assert_ne!(second.get(), script.get());

        let bytes = encode(cx, *live).unwrap();
        assert_eq!(bytes, encode(cx, *own).unwrap());

        rooted!(&in(cx) let global2 = JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        let mut realm2 = AutoRealm::new_from_handle(cx, global2.handle());
        let cx = &mut *realm2;
        assert_eq!(run(cx, &options, &live).to_int32(), LIVE_TOTAL);
        let decoded = decode(cx, &options, &bytes).unwrap();
        rooted!(&in(cx) let global3 = JS_NewGlobalObject(
            cx,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        let mut realm3 = AutoRealm::new_from_handle(cx, global3.handle());
        let cx = &mut *realm3;
        assert_eq!(run(cx, &options, &decoded).to_int32(), LIVE_TOTAL);
    });
}

/// A stencil compiled with a context goes away while its script collects into it, on another
/// thread than its runtime's, and after its runtime, whose code it then no longer has: its encoding
/// is compiled again from its source.
#[test]
fn live_stencils_go_away() {
    let _lock = build_id_lock();
    let own_bytes;
    let kept;
    {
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
            let cx = &mut *realm;
            let options =
                CompileOptionsWrapper::new(cx, c"https://example.com/live.js".to_owned(), 1);
            own_bytes = encode(cx, *compile_in_own_runtime(&options, LIVE)).unwrap();

            let collect = |cx: &mut JSContext, stencil: &OwnedStencil| {
                let script = instantiate(cx, &options, stencil);
                rooted!(&in(cx) let script = script);
                let mut collecting = CollectDelazificationsResult::NotSupported;
                assert!(StartCollectingDelazifications(
                    cx,
                    script.handle(),
                    **stencil,
                    &mut collecting,
                ));
                assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
                script.get()
            };

            // Released while its script collects into it: the collection keeps it, and frees it
            // when it ends, which gives it the code back.
            let here = compile(cx, &options, LIVE, false);
            rooted!(&in(cx) let script = collect(cx, &here));
            drop(here);
            rooted!(&in(cx) let mut rval = UndefinedValue());
            assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
            assert_eq!(rval.get().to_int32(), LIVE_TOTAL);
            AbortCollectingDelazifications(script.get());

            // Released with its code on another thread, which leaves the code to the runtime's
            // thread: freed when it next compiles with a context, or when it is destroyed.
            let there = compile(cx, &options, "6 * 7", false);
            rooted!(&in(cx) let _script = instantiate(cx, &options, &there));
            std::thread::spawn(move || drop(there)).join().unwrap();
            let orphaned = compile(cx, &options, "6 * 7", false);
            std::thread::spawn(move || drop(orphaned)).join().unwrap();

            // Kept past the runtime, with its code and while its script collects into it.
            kept = [
                compile(cx, &options, LIVE, false),
                compile(cx, &options, LIVE, false),
            ];
            rooted!(&in(cx) let _script = collect(cx, &kept[1]));
        }
    }
    let fc = mozjs::offthread::FrontendContext::new();
    for stencil in kept {
        let mut data = ptr::null_mut();
        let mut len = 0;
        assert_eq!(
            unsafe { EncodeStencilOffThread_C(*fc, *stencil, &mut data, &mut len) },
            TranscodeResult::Ok
        );
        assert_eq!(
            unsafe { std::slice::from_raw_parts(data, len) },
            &own_bytes[..]
        );
        unsafe { FreeTranscodeBuffer(data, len) };
    }
}

fn new_global(cx: &mut JSContext) -> *mut jsapi::JSObject {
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

/// A script compiled in one realm and first instantiated in another runs in the other, with its
/// intrinsics: only the realm it was compiled in takes the compiled code.
#[test]
fn first_instantiation_in_another_realm() {
    with_global(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/r.js".to_owned(), 1);
        let stencil = compile(
            cx,
            &options,
            "Object.getPrototypeOf([]) === Array.prototype && \
             Object.getPrototypeOf(function () {}) === Function.prototype",
            false,
        );
        rooted!(&in(cx) let other = new_global(cx));
        let mut realm = AutoRealm::new_from_handle(cx, other.handle());
        assert!(run(&mut realm, &options, &stencil).to_boolean());
    });
}

fn gc(cx: &mut JSContext) {
    unsafe { mozjs::rust::wrappers2::JS_GC(cx, jsapi::GCReason::API) };
    mozjs::quickjs::drain_pool_and_gc();
    unsafe { mozjs::rust::wrappers2::JS_GC(cx, jsapi::GCReason::API) };
}

const KEEPER: &str = "var keep = function keep() { return globalThis; }; keep;";

/// Starts a collection of delazifications for a script of `stencil` instantiated in the current
/// realm, runs it, and leaves the collection open.
fn run_collecting(cx: &mut JSContext, options: &CompileOptionsWrapper, stencil: &OwnedStencil) {
    rooted!(&in(cx) let script = instantiate(cx, options, stencil));
    let mut collecting = CollectDelazificationsResult::NotSupported;
    unsafe {
        assert!(StartCollectingDelazifications(
            cx,
            script.handle(),
            **stencil,
            &mut collecting,
        ));
        assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
    }
}

/// A script that collects into its stencil does not keep its realm alive through the stencil:
/// the stencil gives the script's code up when the collection starts, as the script's record
/// keeps the stencil. The collection is never ended.
#[test]
fn collecting_script_does_not_keep_its_realm() {
    let _lock = build_id_lock();
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/k.js".to_owned(), 1);
    gc(cx);
    let start = mozjs::quickjs::realm_count();
    {
        rooted!(&in(cx) let global = new_global(cx));
        let mut realm = AutoRealm::new_from_handle(cx, global.handle());
        let stencil = compile(&mut realm, &options, KEEPER, false);
        run_collecting(&mut realm, &options, &stencil);
    }
    gc(cx);
    assert_eq!(mozjs::quickjs::realm_count(), start);
}

/// A debugger that becomes active between the compilation of a script in a realm and its
/// instantiation there has the script compiled again; the stencil gives the code it compiled up
/// when that script starts to collect into it, so that the realm goes away with its global,
/// although the collection never ends.
#[cfg(feature = "debugger")]
#[test]
fn debugger_between_compile_and_instantiate() {
    let _lock = build_id_lock();
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/d.js".to_owned(), 1);
    rooted!(&in(cx) let debugger = new_global(cx));
    let in_debugger = |cx: &mut JSContext, source: &str| {
        let mut realm = AutoRealm::new_from_handle(cx, debugger.handle());
        let (global, cx) = realm.global_and_reborrow();
        rooted!(&in(cx) let mut rval = UndefinedValue());
        let options = CompileOptionsWrapper::new(cx, c"debugger.js".to_owned(), 1);
        evaluate_script(cx, global, source, rval.handle_mut(), options).unwrap();
    };
    {
        let mut realm = AutoRealm::new_from_handle(cx, debugger.handle());
        let (global, cx) = realm.global_and_reborrow();
        assert!(unsafe { mozjs::rust::wrappers2::JS_DefineDebuggerObject(cx, global) });
    }
    gc(cx);
    let start = mozjs::quickjs::realm_count();
    {
        rooted!(&in(cx) let debuggee = new_global(cx));
        {
            let mut realm = AutoRealm::new_from_handle(cx, debugger.handle());
            let (global, cx) = realm.global_and_reborrow();
            rooted!(&in(cx) let v = mozjs::jsval::ObjectValue(debuggee.get()));
            assert!(unsafe {
                mozjs::rust::wrappers2::JS_SetProperty(cx, global, c"debuggee".as_ptr(), v.handle())
            });
        }
        let stencil = {
            let mut realm = AutoRealm::new_from_handle(cx, debuggee.handle());
            compile(&mut realm, &options, KEEPER, false)
        };
        in_debugger(
            cx,
            "var dbg = new Debugger(debuggee); dbg.onNewScript = function () {};",
        );
        {
            let mut realm = AutoRealm::new_from_handle(cx, debuggee.handle());
            run_collecting(&mut realm, &options, &stencil);
        }
        in_debugger(
            cx,
            "dbg.onNewScript = undefined; dbg.removeAllDebuggees(); dbg = null; debuggee = null;",
        );
        // The bytecode was written from the code the stencil gave up.
        assert_eq!(
            encode(cx, *stencil).unwrap(),
            encode(cx, *compile_in_own_runtime(&options, KEEPER)).unwrap()
        );
    }
    gc(cx);
    assert_eq!(mozjs::quickjs::realm_count(), start);
}

/// A collection started on a stencil decoded without copying copies the bytecode: the reference
/// the collection holds, which Finish hands out, outlives the caller's, after which the caller
/// may free its buffer.
#[test]
fn collection_copies_borrowed_bytecode() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/c.js".to_owned(), 1);
        let compiled = compile(cx, &options, SOURCE, false);
        let bytes = encode(cx, *compiled).unwrap();
        let mut buffer = bytes.clone();
        let decoded = decode_given(cx, &options, &buffer, None, true).unwrap();
        rooted!(&in(cx) let script = instantiate(cx, &options, &decoded));
        let mut collecting = CollectDelazificationsResult::NotSupported;
        assert!(StartCollectingDelazifications(
            cx,
            script.handle(),
            *decoded,
            &mut collecting,
        ));
        assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
        drop(decoded);
        buffer.fill(0);
        drop(buffer);
        let mut finished = ptr::null_mut();
        assert!(mozjs::rust::wrappers2::FinishCollectingDelazifications(
            cx,
            script.handle(),
            &mut finished,
        ));
        let finished = OwnedStencil::from_raw(already_AddRefed {
            _phantom_0: Default::default(),
            mRawPtr: finished,
        });
        assert_eq!(encode(cx, *finished).unwrap(), bytes);
        assert_eq!(run(cx, &options, &finished).to_int32(), 42);
    });
}
