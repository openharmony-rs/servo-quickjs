/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: servo-ohos's stencil transcoding glue (`EncodeStencil_C`, `DecodeStencil_C`),
//! as its mozjs patch tests it on SpiderMonkey (`mozjs/tests/stencil_transcode.rs`), and the
//! checks of the encoded header.

use std::cell::RefCell;
use std::ffi::{c_void, CStr};
use std::os::raw::c_char;
use std::ptr;
use std::sync::{Mutex, MutexGuard};

use mozjs::context::JSContext;
use mozjs::glue::{
    DecodeStencilOffThread_C, EncodeStencilOffThread_C, FreeTranscodeBuffer, SetBuildId,
};
use mozjs::jsapi::JS::{CollectDelazificationsResult, Stencil, TranscodeResult};
use mozjs::jsapi::{
    self, already_AddRefed, AbortCollectingDelazifications, AbortCollectingDelazifications1,
    BuildIdCharVector, HandleObject, IsStencilCacheable, JSContext as RawJSContext,
    PromiseRejectionHandlingState, SetProcessBuildIdOp,
};
use mozjs::jsval::{JSVal, UndefinedValue};
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    CurrentGlobalOrNull, InstantiateGlobalStencil, InstantiateModuleStencil,
    JS_ClearPendingException, JS_ExecuteScript, JS_IsExceptionPending, ModuleEvaluate, ModuleLink,
    StartCollectingDelazifications, StartCollectingDelazifications1,
};
use mozjs::rust::{evaluate_script, CompileOptionsWrapper, Runtime, Stencil as OwnedStencil};

mod stencil_common;
use stencil_common::{
    compile, compile_in_own_runtime, decode, encode, encode_written, engine, gc,
    instantiate_options, new_global, with_realm,
};
#[cfg(feature = "debugger")]
use stencil_common::{debug, evaluate_in, new_debugger_global, UNDEBUG};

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
    with_realm(f);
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
        rooted!(&in(cx) let global2 = new_global(cx));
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

/// A module stencil compiled with muted errors runs muted, whether it was compiled in the realm
/// that instantiates it or in a runtime of its own.
#[test]
fn module_stencils_keep_muted_errors() {
    with_global(|cx| unsafe {
        jsapi::SetPromiseRejectionTrackerCallback(
            cx.raw_cx(),
            Some(track_rejection),
            ptr::null_mut(),
        );
        let mut muted = CompileOptionsWrapper::new(cx, c"https://other.example/m.js".to_owned(), 1);
        muted.set_muted_errors(true);
        let open = CompileOptionsWrapper::new(cx, c"https://example.com/m.js".to_owned(), 1);
        let source = "Promise.reject(1); export const done = true;";
        for (options, expected) in [(&muted, true), (&open, false)] {
            for stencil in [
                compile(cx, options, source, true),
                compile_in_own_runtime(options, source, true),
            ] {
                MUTED.with(|m| m.borrow_mut().clear());
                let module = instantiate_module(cx, options, &stencil);
                assert!(evaluate_module(cx, module, c"done").to_boolean());
                assert_eq!(MUTED.with(|m| m.borrow().clone()), [expected]);
            }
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
///
/// # Safety
/// With `borrow`, `bytes` stays alive and unchanged until every reference to the stencil but a
/// collection's, which reads a copy, is released.
unsafe fn decode_given(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    bytes: &[u8],
    text: Option<&str>,
    borrow: bool,
) -> Result<OwnedStencil, TranscodeResult> {
    let (raw, data, len) = (cx.raw_cx(), bytes.as_ptr(), bytes.len());
    let mut stencil = ptr::null_mut();
    let result = match (borrow, text) {
        (true, _) => mozjs::quickjs::decode_stencil_borrowing(
            raw,
            options.ptr,
            data,
            len,
            text,
            &mut stencil,
        ),
        (false, Some(text)) => mozjs::quickjs::decode_stencil_with_source(
            raw,
            options.ptr,
            data,
            len,
            text,
            &mut stencil,
        ),
        (false, None) => return decode(cx, options, bytes),
    };
    if result != TranscodeResult::Ok {
        assert!(stencil.is_null());
        return Err(result);
    }
    Ok(OwnedStencil::from_raw(already_AddRefed {
        _phantom_0: Default::default(),
        mRawPtr: stencil,
    }))
}

/// The text given to a decoder must have the encoded text's length, also for an encoding with
/// the text: another is rejected by the decoder.
#[test]
fn given_text_has_the_encoded_length() {
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/t.js".to_owned(), 1);
        let stencil = compile(cx, &options, SOURCE, false);
        let with_text = encode(cx, *stencil).unwrap();
        let without = encode_without_source(cx, *stencil);
        let longer = format!("{SOURCE} ");
        for bytes in [&without, &with_text] {
            for borrow in [false, true] {
                for text in [&longer[..], &SOURCE[..SOURCE.len() - 1], ""] {
                    assert_eq!(
                        decode_given(cx, &options, bytes, Some(text), borrow).err(),
                        Some(TranscodeResult::Failure_BadDecode)
                    );
                    assert!(!JS_IsExceptionPending(cx));
                }
                let decoded = decode_given(cx, &options, bytes, Some(SOURCE), borrow).unwrap();
                assert_eq!(run(cx, &options, &decoded).to_int32(), 42);
            }
        }
    });
}

/// Functions keep their source through an encoding with the script's text, and through one
/// without it when the decoder is given the text (patch Q81), whether the decoder copies or
/// borrows the bytecode. The encoding without the text has none of it, neither the stencil's part
/// nor the bytecode, whose functions only keep their ranges, and a decoder not given it rejects it.
#[test]
fn function_source_survives_transcoding() {
    const F: &str = "function f(a) { /* the text of f */ return a * 2; }";
    let source = format!("{F}\nf.toString();\n");
    with_global(|cx| unsafe {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/f.js".to_owned(), 3);
        let stencil = compile(cx, &options, &source, false);
        let with_text = encode(cx, *stencil).unwrap();
        let without = encode_without_source(cx, *stencil);
        let marker = b"the text of f";
        let has_marker = |bytes: &[u8]| bytes.windows(marker.len()).any(|w| w == marker);
        assert!(has_marker(&with_text) && !has_marker(&without));
        assert_eq!(without.len() + source.len(), with_text.len());
        assert_eq!(
            decode(cx, &options, &without).err(),
            Some(TranscodeResult::Failure_BadDecode)
        );
        for (bytes, text) in [(&with_text, None), (&without, Some(&source[..]))] {
            for borrow in [false, true] {
                let decoded = decode_given(cx, &options, bytes, text, borrow).unwrap();
                let f = run(cx, &options, &decoded).to_string();
                let f = mozjs::conversions::jsstr_to_string(cx, ptr::NonNull::new(f).unwrap());
                assert_eq!(f, F, "borrow={borrow}");
                assert_eq!(encode(cx, *decoded).unwrap(), with_text);
            }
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
const LIVE_MODULE: &str = "class Point { constructor(x) { this.x = x; } get double() { return this.x * 2; } }\n\
                           function sum(list) { let s = 0; for (const p of list) s += p.double; return s; }\n\
                           let total = 0;\n\
                           for (let i = 0; i < 300; i++) total += sum([new Point(i), new Point(1)]);\n\
                           const o = { a: 1, b: 'xy' };\n\
                           for (let i = 0; i < 300; i++) total += o.a + o.b.length + (i >>> 1);\n\
                           export { total };\n";

/// Instantiates a module stencil in the current realm: the module record.
fn instantiate_module(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    stencil: &OwnedStencil,
) -> *mut jsapi::JSObject {
    let module = unsafe {
        InstantiateModuleStencil(
            cx,
            &instantiate_options(options),
            **stencil,
            ptr::null_mut(),
        )
    };
    assert!(!module.is_null());
    module
}

/// Links and evaluates a module record that imports nothing: the value of its export `name`.
fn evaluate_module(cx: &mut JSContext, module: *mut jsapi::JSObject, name: &CStr) -> JSVal {
    rooted!(&in(cx) let module = module);
    unsafe {
        assert!(ModuleLink(cx, module.handle()));
        rooted!(&in(cx) let mut promise = UndefinedValue());
        assert!(ModuleEvaluate(cx, module.handle(), promise.handle_mut()));
        rooted!(&in(cx) let namespace = mozjs::rust::wrappers2::GetModuleNamespace(cx, module.handle()));
        assert!(!namespace.is_null());
        rooted!(&in(cx) let mut value = UndefinedValue());
        assert!(mozjs::rust::wrappers2::JS_GetProperty(
            cx,
            namespace.handle(),
            name.as_ptr(),
            value.handle_mut()
        ));
        value.get()
    }
}

/// Starts a collection of delazifications into `stencil` for a module record.
fn start_collecting_module(
    cx: &mut JSContext,
    module: *mut jsapi::JSObject,
    stencil: &OwnedStencil,
) {
    rooted!(&in(cx) let module = module);
    let mut collecting = CollectDelazificationsResult::NotSupported;
    unsafe {
        assert!(StartCollectingDelazifications1(
            cx,
            module.handle(),
            **stencil,
            &mut collecting,
        ));
    }
    assert_eq!(collecting, CollectDelazificationsResult::NewlyStarted);
}

/// How many times QuickJS read bytecode in the runtime, and the bytes it allocated.
fn runtime_usage(cx: &mut JSContext) -> (i64, i64) {
    unsafe {
        let mut usage = std::mem::zeroed::<mozjs::qjs::JSMemoryUsage>();
        mozjs::qjs::JS_ComputeMemoryUsage(
            jsapi::JS_GetRuntime(cx.raw_cx()) as *mut mozjs::qjs::JSRuntime,
            &mut usage,
        );
        (usage.binary_object_count, usage.malloc_size)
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
        let own = compile_in_own_runtime(&options, LIVE, false);
        let live = compile(cx, &options, LIVE, false);

        let (reads, _) = runtime_usage(cx);
        rooted!(&in(cx) let script = instantiate(cx, &options, &live));
        assert_eq!(runtime_usage(cx).0, reads);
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
        assert_eq!(encode_written(*live), Err(TranscodeResult::Failure));
        AbortCollectingDelazifications(script.get());
        // Ending the collection wrote the bytecode from the code that ran, which any thread can
        // now encode without compiling.
        assert_eq!(encode_written(*live).unwrap(), encode(cx, *own).unwrap());
        // A second instantiation is a script of its own, read from that bytecode.
        rooted!(&in(cx) let second = instantiate(cx, &options, &live));
        assert_eq!(runtime_usage(cx).0, reads + 1);
        assert_ne!(second.get(), script.get());

        let bytes = encode(cx, *live).unwrap();
        assert_eq!(bytes, encode(cx, *own).unwrap());

        rooted!(&in(cx) let global2 = new_global(cx));
        let mut realm2 = AutoRealm::new_from_handle(cx, global2.handle());
        let cx = &mut *realm2;
        assert_eq!(run(cx, &options, &live).to_int32(), LIVE_TOTAL);
        let decoded = decode(cx, &options, &bytes).unwrap();
        rooted!(&in(cx) let global3 = new_global(cx));
        let mut realm3 = AutoRealm::new_from_handle(cx, global3.handle());
        let cx = &mut *realm3;
        assert_eq!(run(cx, &options, &decoded).to_int32(), LIVE_TOTAL);
    });
}

/// A module compiled with a context is compiled in its realm, and the first instantiation there
/// gets that module. Its encoding, written when asked for after the module was linked and
/// evaluated, has the bytes of one compiled in a runtime of its own, and the stencil instantiates
/// again as a module of its own, read from that bytecode.
#[test]
fn live_module_stencils() {
    with_global(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/live.js".to_owned(), 1);
        let own = compile_in_own_runtime(&options, LIVE_MODULE, true);
        let live = compile(cx, &options, LIVE_MODULE, true);
        let (reads, _) = runtime_usage(cx);
        rooted!(&in(cx) let first = instantiate_module(cx, &options, &live));
        assert_eq!(runtime_usage(cx).0, reads);
        assert_eq!(
            evaluate_module(cx, first.get(), c"total").to_int32(),
            LIVE_TOTAL
        );
        assert_eq!(encode(cx, *live).unwrap(), encode(cx, *own).unwrap());
        rooted!(&in(cx) let second = instantiate_module(cx, &options, &live));
        assert_eq!(runtime_usage(cx).0, reads + 1);
        assert_ne!(second.get(), first.get());
        assert_eq!(
            evaluate_module(cx, second.get(), c"total").to_int32(),
            LIVE_TOTAL
        );
    });
}

/// A stencil compiled with a context goes away while its script collects into it, on another
/// thread than its runtime's, and after its runtime, whose code it then no longer has: its encoding
/// is compiled again from its source.
#[test]
fn live_stencils_go_away() {
    stencils_go_away(false);
}

/// As `live_stencils_go_away`, for modules.
#[test]
fn live_module_stencils_go_away() {
    stencils_go_away(true);
}

fn stencils_go_away(module: bool) {
    let _lock = build_id_lock();
    let (live, small) = if module {
        (LIVE_MODULE, "export default 6 * 7;")
    } else {
        (LIVE, "6 * 7")
    };
    let own_bytes;
    let kept;
    {
        let mut runtime = Runtime::new(engine());
        let cx = runtime.cx();
        unsafe {
            rooted!(&in(cx) let global = new_global(cx));
            let mut realm = AutoRealm::new_from_handle(cx, global.handle());
            let cx = &mut *realm;
            let options =
                CompileOptionsWrapper::new(cx, c"https://example.com/live.js".to_owned(), 1);
            own_bytes = encode(cx, *compile_in_own_runtime(&options, live, module)).unwrap();

            // The script or module record, collecting into the stencil.
            let collect = |cx: &mut JSContext, stencil: &OwnedStencil| -> *mut c_void {
                if module {
                    let record = instantiate_module(cx, &options, stencil);
                    start_collecting_module(cx, record, stencil);
                    return record as *mut c_void;
                }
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
                script.get() as *mut c_void
            };

            // Released while its script collects into it: the collection keeps it, and frees it
            // when it ends, which gives it the code back.
            let here = compile(cx, &options, live, module);
            let code = collect(cx, &here);
            drop(here);
            if module {
                rooted!(&in(cx) let record = code as *mut jsapi::JSObject);
                let total = evaluate_module(cx, record.get(), c"total");
                assert_eq!(total.to_int32(), LIVE_TOTAL);
                AbortCollectingDelazifications1(record.get());
            } else {
                rooted!(&in(cx) let script = code as *mut jsapi::JSScript);
                rooted!(&in(cx) let mut rval = UndefinedValue());
                assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
                assert_eq!(rval.get().to_int32(), LIVE_TOTAL);
                AbortCollectingDelazifications(script.get());
            }

            // Released with its code on another thread, which leaves the code to the runtime's
            // thread: freed when it next compiles to a stencil with a context, or when it is
            // destroyed.
            let orphaned = compile(cx, &options, small, module);
            std::thread::spawn(move || drop(orphaned)).join().unwrap();

            // Kept past the runtime, with its code and while its script collects into it.
            kept = [
                compile(cx, &options, live, module),
                compile(cx, &options, live, module),
            ];
            let _code = collect(cx, &kept[1]);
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

/// A script compiled in one realm and first instantiated in another runs in the other, with its
/// global and intrinsics: only the realm it was compiled in takes the compiled code.
#[test]
fn first_instantiation_in_another_realm() {
    with_global(|cx| unsafe {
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
        let cx = &mut *realm;
        rooted!(&in(cx) let script = instantiate(cx, &options, &stencil));
        assert_eq!(
            jsapi::JS_GetGlobalFromScript(script.get()),
            CurrentGlobalOrNull(cx)
        );
        rooted!(&in(cx) let mut rval = UndefinedValue());
        assert!(JS_ExecuteScript(cx, script.handle(), rval.handle_mut()));
        assert!(rval.get().to_boolean());
    });
}

/// A module compiled in one realm and first instantiated in another is read there from the
/// bytecode of the module compiled in the first, and runs with the other realm's intrinsics; with
/// its bytecode, the stencil gave the compiled module up, so the first realm's instantiation reads
/// the bytecode too.
#[test]
fn module_first_instantiated_in_another_realm() {
    with_global(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/r.js".to_owned(), 1);
        let source = "export const ok = Object.getPrototypeOf([]) === Array.prototype && \
                      Object.getPrototypeOf(function () {}) === Function.prototype;";
        let stencil = compile(cx, &options, source, true);
        rooted!(&in(cx) let other = new_global(cx));
        {
            let mut realm = AutoRealm::new_from_handle(cx, other.handle());
            let cx = &mut *realm;
            let (reads, _) = runtime_usage(cx);
            let module = instantiate_module(cx, &options, &stencil);
            assert_eq!(runtime_usage(cx).0, reads + 1);
            assert!(evaluate_module(cx, module, c"ok").to_boolean());
        }
        let (reads, _) = runtime_usage(cx);
        let module = instantiate_module(cx, &options, &stencil);
        assert_eq!(runtime_usage(cx).0, reads + 1);
        assert!(evaluate_module(cx, module, c"ok").to_boolean());
        let bytes = encode(cx, *stencil).unwrap();
        let own = compile_in_own_runtime(&options, source, true);
        assert_eq!(bytes, encode(cx, *own).unwrap());
    });
}

/// A module stencil compiled in a realm that no instantiation takes frees the module with its
/// last reference, while the realm lives: until an instantiation takes it, the module is not on
/// the realm's list of modules, which would keep it until the realm dies.
#[test]
fn unused_module_stencils_free_their_module() {
    with_global(|cx| {
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/u.js".to_owned(), 1);
        let source = format!(
            "export function big() {{ /*{}*/ return 1; }}",
            "x".repeat(1 << 20)
        );
        gc(cx);
        let (_, before) = runtime_usage(cx);
        let stencil = compile(cx, &options, &source, true);
        // The module, which keeps the text of its function, is in the runtime.
        assert!(runtime_usage(cx).1 - before > 1 << 20);
        drop(stencil);
        gc(cx);
        let left = runtime_usage(cx).1 - before;
        assert!(left < 64 * 1024, "{left} bytes left");
    });
}

const KEEPER: &str = "var keep = function keep() { return globalThis; }; keep;";
const KEEPER_MODULE: &str = "export function keep() { return globalThis; }";

/// Starts a collection of delazifications for a script or module of `stencil` instantiated in the
/// current realm, runs it, and leaves the collection open.
fn run_collecting(
    cx: &mut JSContext,
    options: &CompileOptionsWrapper,
    stencil: &OwnedStencil,
    module: bool,
) {
    if module {
        rooted!(&in(cx) let record = instantiate_module(cx, options, stencil));
        start_collecting_module(cx, record.get(), stencil);
        assert!(evaluate_module(cx, record.get(), c"keep").is_object());
        return;
    }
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
    collecting_code_does_not_keep_its_realm(false);
}

/// As `collecting_script_does_not_keep_its_realm`, for a module.
#[test]
fn collecting_module_does_not_keep_its_realm() {
    collecting_code_does_not_keep_its_realm(true);
}

fn collecting_code_does_not_keep_its_realm(module: bool) {
    let _lock = build_id_lock();
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/k.js".to_owned(), 1);
    let keeper = if module { KEEPER_MODULE } else { KEEPER };
    gc(cx);
    let start = mozjs::quickjs::realm_count();
    {
        rooted!(&in(cx) let global = new_global(cx));
        let mut realm = AutoRealm::new_from_handle(cx, global.handle());
        let stencil = compile(&mut realm, &options, keeper, module);
        run_collecting(&mut realm, &options, &stencil, module);
    }
    gc(cx);
    assert_eq!(mozjs::quickjs::realm_count(), start);
}

/// A debugger that becomes active between the compilation of a script in a realm and its
/// instantiation there has the script compiled again; the stencil gives the code it compiled up
/// when that script starts to collect into it, so that the realm goes away with its global,
/// although the collection never ends, before anything encodes the stencil.
#[cfg(feature = "debugger")]
#[test]
fn debugger_between_compile_and_instantiate() {
    debugger_between_compile_and_instantiate_of(false);
}

/// As `debugger_between_compile_and_instantiate`, for a module.
#[cfg(feature = "debugger")]
#[test]
fn debugger_between_module_compile_and_instantiate() {
    debugger_between_compile_and_instantiate_of(true);
}

#[cfg(feature = "debugger")]
fn debugger_between_compile_and_instantiate_of(module: bool) {
    let _lock = build_id_lock();
    let keeper = if module { KEEPER_MODULE } else { KEEPER };
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/d.js".to_owned(), 1);
    let debugger = new_debugger_global(cx);
    gc(cx);
    let start = mozjs::quickjs::realm_count();
    let stencil = {
        rooted!(&in(cx) let debuggee = new_global(cx));
        let stencil = {
            let mut realm = AutoRealm::new_from_handle(cx, debuggee.handle());
            compile(&mut realm, &options, keeper, module)
        };
        assert_eq!(encode_written(*stencil), Err(TranscodeResult::Failure));
        debug(cx, debugger, debuggee.get());
        {
            let mut realm = AutoRealm::new_from_handle(cx, debuggee.handle());
            run_collecting(&mut realm, &options, &stencil, module);
        }
        evaluate_in(cx, debugger, UNDEBUG);
        stencil
    };
    gc(cx);
    assert_eq!(mozjs::quickjs::realm_count(), start);
    // The bytecode was written from the code the stencil gave up.
    assert_eq!(
        encode_written(*stencil).unwrap(),
        encode(cx, *compile_in_own_runtime(&options, keeper, module)).unwrap()
    );
}

/// A script or module compiled with a context while a debugger is active is compiled as a frontend
/// context compiles it, without the statement positions that the parser records for debuggers:
/// its encoding has the same bytes.
#[cfg(feature = "debugger")]
#[test]
fn compiled_while_a_debugger_is_active() {
    let _lock = build_id_lock();
    for module in [false, true] {
        let keeper = if module { KEEPER_MODULE } else { KEEPER };
        let mut runtime = Runtime::new(engine());
        let cx = runtime.cx();
        let options = CompileOptionsWrapper::new(cx, c"https://example.com/a.js".to_owned(), 1);
        let debugger = new_debugger_global(cx);
        rooted!(&in(cx) let debuggee = new_global(cx));
        debug(cx, debugger, debuggee.get());
        let stencil = {
            let mut realm = AutoRealm::new_from_handle(cx, debuggee.handle());
            compile(&mut realm, &options, keeper, module)
        };
        assert_eq!(
            encode(cx, *stencil).unwrap(),
            encode(cx, *compile_in_own_runtime(&options, keeper, module)).unwrap(),
            "module={module}"
        );
    }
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
