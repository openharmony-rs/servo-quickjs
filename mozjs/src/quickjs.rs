/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! QuickJS-specific API for Servo's `js-quickjs` integration. These functions do not exist in
//! SpiderMonkey's mozjs; Servo calls them only when built with `js-quickjs`.

#![allow(non_snake_case)]

#[cfg(qjs_lazy_binding)]
use std::ffi::c_void;

#[cfg(qjs_lazy_binding)]
use crate::context::{JSContext, RawJSContext};
#[cfg(qjs_lazy_binding)]
use crate::jsapi::JSClass;
use crate::jsapi::JSObject;

pub use servo_quickjs as sys;

/// Creates a DOM stub in the current realm and gives it ownership of the DOM node.
///
/// # Safety
/// `dom_ptr` must point to a live Servo reflector with the interface class `clasp`.
/// The class and reflector must remain valid for as long as the stub owns the node.
#[cfg(qjs_lazy_binding)]
pub unsafe fn JS_NewDomStub(
    cx: &mut JSContext,
    clasp: *const JSClass,
    dom_ptr: *mut c_void,
) -> *mut JSObject {
    crate::engine::JS_NewDomStub(cx.raw_cx(), clasp, dom_ptr)
}

/// Creates a real object for the stub with its opaque slot empty. Returns null on allocation
/// failure. On success, call `transfer_dom_stub_data` before exposing the object to JS.
///
/// # Safety
/// The stub must be live and bound in the current realm. `clasp` must be the class
/// used to create the stub, and `proto` must be a live prototype in that realm.
#[cfg(qjs_lazy_binding)]
#[inline]
pub unsafe fn new_dom_object_for_stub(
    cx: &mut JSContext,
    stub: *mut JSObject,
    clasp: *const JSClass,
    proto: *mut JSObject,
) -> *mut JSObject {
    crate::engine::new_dom_object_for_stub(cx.raw_cx(), stub, clasp, proto)
}

/// Moves the stub's object data and reflector references to its real object.
///
/// # Safety
/// Both pointers must be live in the current runtime. The stub must still be bound.
/// The destination must come from `new_dom_object_for_stub` for this stub and have an
/// empty opaque slot. The stub may be freed during the transfer.
#[cfg(qjs_lazy_binding)]
#[inline]
pub unsafe fn transfer_dom_stub_data(stub: *mut JSObject, obj: *mut JSObject) {
    crate::engine::transfer_dom_stub_data(stub, obj)
}

/// Whether `obj` is a DOM stub.
///
/// # Safety
/// `obj` must be a non-null pointer to a live QuickJS object or stub on the current thread.
#[inline(always)]
#[cfg_attr(feature = "stub_check_count", track_caller)]
#[cfg(qjs_lazy_binding)]
pub unsafe fn JS_IsDomStub(obj: *mut JSObject) -> bool {
    crate::engine::JS_IsDomStub(obj)
}

/// Returns the references added by `retain_object` and `retain_object_count` that
/// materialization must transfer. Temporary pool entries keep their original value alive.
///
/// # Safety
/// `stub` must be a live DOM stub of the current runtime.
#[cfg(qjs_lazy_binding)]
pub unsafe fn dom_stub_reflector_ref_count(stub: *mut JSObject) -> u32 {
    (*crate::engine::dom_stub_reflector_refs(stub)).get()
}

/// Writes the realm's global object and context to the output pointers.
///
/// # Safety
/// `stub` must be a live, bound DOM stub on the current thread. Both output pointers
/// must be valid for writes. The outputs are borrowed and must stay alive while used.
#[cfg(qjs_lazy_binding)]
pub unsafe fn JS_GetDomStubInfo(
    stub: *mut JSObject,
    global: *mut *mut JSObject,
    cx: *mut *mut RawJSContext,
) {
    crate::engine::JS_GetDomStubInfo(stub, global, cx)
}

/// Adds a reference to `obj` (a counted edge, e.g. Servo's `Dom<T>`).
///
/// # Safety
/// `obj` must be a live object of the current thread's runtime.
#[inline]
pub unsafe fn retain_object(obj: *mut JSObject) {
    crate::engine::retain_object(obj)
}

/// Adds `count` references to `obj` at once.
///
/// # Safety
/// `obj` must be a live object of the current thread's runtime.
#[inline]
pub unsafe fn retain_object_count(obj: *mut JSObject, count: u32) {
    crate::engine::retain_object_count(obj, count)
}

/// Drops a reference added by `retain_object`.
///
/// # Safety
/// The caller must own a reference to `obj`.
#[inline]
pub unsafe fn release_object(obj: *mut JSObject) {
    crate::engine::release_object(obj)
}

/// Drops `count` references added by `retain_object` or `retain_object_count`.
///
/// # Safety
/// `obj` must be a live `JSDomStub` of the current thread's runtime, and the caller must own
/// `count` references to it. The stub must already be unbound, or the caller must keep
/// another reference alive across this call. Dropping the last reference to a bound stub
/// can run the DOM object's finalizer synchronously.
#[inline]
#[cfg(qjs_lazy_binding)]
pub unsafe fn release_dom_stub_count(obj: *mut JSObject, count: u32) {
    crate::engine::release_dom_stub_count(obj, count)
}

/// Whether the current thread's runtime is alive. Destroying it frees every object, after which
/// `release_object` does nothing and DOM objects must not be touched.
#[inline]
pub fn runtime_alive() -> bool {
    crate::engine::try_current().is_some()
}

/// Releases every value the engine handed to Rust during the current task. Call between tasks,
/// when no raw JavaScript values are held on the stack.
pub fn drain_autorelease_pool() {
    crate::engine::drain_current_pool()
}

/// Releases every value the pool holds, then runs a full GC as one operation.
pub fn drain_pool_and_gc() {
    crate::engine::drain_pool_and_gc()
}

/// Appends one row with the current thread's runtime memory usage to the CSV selected by
/// `SERVO_MEMORY_STATS_PATH`. Does nothing when the environment variable is not set (the CSV is
/// opt-in) or when there is no live runtime. See `engine::append_memory_stats` for the columns
/// and the `t_ms` definition; `JS_DestroyContext` also calls it, before and after it drains the
/// pool.
#[doc(hidden)]
pub fn append_memory_stats() {
    if let Some(cx) = crate::engine::try_current() {
        crate::engine::append_memory_stats(cx);
    }
}

/// Releases, when it is dropped, what the autorelease pool took while it was alive: the values
/// the engine handed to Rust and the last references Rust dropped. Otherwise they stay until the
/// task ends. Servo opens one for each microtask, so that a long chain of microtasks in one task
/// doesn't keep every finished job alive.
pub struct AutoreleasePoolScope {
    mark: (usize, usize),
    cx: *const crate::engine::Cx,
}

impl AutoreleasePoolScope {
    /// # Safety
    /// Nothing obtained while the scope is alive may be used after it is dropped, unless it holds
    /// a reference of its own (`Heap`, `Dom<T>`, `retain_object`). That includes values written
    /// to roots declared before the scope (roots hold no references, the pool keeps their values
    /// alive), and objects obtained before the scope whose last reference Rust drops while it is
    /// alive (`release_object` moves that reference to the pool).
    ///
    /// The scope must be dropped on the runtime it was created on, before the native call or task
    /// that created it ends, and in reverse order of creation with other scopes: those drains
    /// release everything above their own mark, so a scope outliving one of them would release
    /// entries that are not its own.
    ///
    /// # Panics
    /// If the thread has no runtime.
    pub unsafe fn new() -> Self {
        let cx = crate::engine::current();
        Self {
            mark: cx.pool_mark(),
            cx,
        }
    }
}

impl Drop for AutoreleasePoolScope {
    fn drop(&mut self) {
        if let Some(cx) = crate::engine::try_current() {
            debug_assert!(
                std::ptr::eq(&*cx, self.cx),
                "AutoreleasePoolScope dropped on another runtime"
            );
            let len = cx.pool_mark();
            debug_assert!(
                self.mark.0 <= len.0 && self.mark.1 <= len.1,
                "AutoreleasePoolScope outlived a drain below its mark"
            );
            cx.drain_pool(self.mark);
        }
    }
}

/// The autorelease pool statistics of this thread's runtime as JSON (built with
/// `QJS_POOL_STATS=1`, see `engine/pool_stats.rs`).
#[cfg(qjs_pool_stats)]
pub fn pool_stats_json() -> String {
    crate::engine::pool_stats::json(false)
}

/// The number of values currently kept alive by the autorelease pool.
pub fn autorelease_pool_len() -> usize {
    crate::engine::current().pool.len()
}

/// Bytes occupied by the values kept alive by the autorelease pool:
/// `autorelease_pool_len() * size_of::<JSValue>()` (8 bytes NaN-boxed, else 16).
pub fn autorelease_pool_size() -> usize {
    autorelease_pool_len() * std::mem::size_of::<sys::JSValue>()
}

/// The number of realms of the current thread's runtime that have not been freed yet.
#[doc(hidden)]
pub fn realm_count() -> usize {
    crate::engine::all_realms().len()
}

/// The number of live DOM stubs and the bytes they occupy (each counted as `sizeof(JSDomStub)`;
/// allocation headers are not included), or `(0, 0)` when stub support is disabled or the
/// current thread has no live runtime. A stub is a lazy-binding placeholder, so this complements
/// `GetGCHeapUsage` for measuring the lazy-binding overhead.
#[doc(hidden)]
pub fn dom_stub_usage() -> (usize, usize) {
    #[cfg(qjs_lazy_binding)]
    if let Some(cx) = crate::engine::try_current() {
        // SAFETY: `cx` is the live runtime of this thread.
        let (count, size) = unsafe { crate::engine::memory_usage(cx) }.dom_stub_usage();
        return (count as usize, size as usize);
    }
    (0, 0)
}

/// The number of live JSObjects and the bytes they occupy (each counted as `sizeof(JSObject)`;
/// property storage, shapes and strings are not included), or `(0, 0)` when the current thread
/// has no live runtime. JSDomStubs are not JSObjects; use `dom_stub_usage` for those.
#[doc(hidden)]
pub fn obj_usage() -> (usize, usize) {
    match crate::engine::try_current() {
        // SAFETY: `cx` is the live runtime of this thread.
        Some(cx) => unsafe { crate::engine::obj_usage(cx) },
        None => (0, 0),
    }
}

/// How many references to `stencil` wait for the thread of the runtime whose code the stencil
/// keeps, to give the code up when it next tidies: one at most, for tests.
#[doc(hidden)]
pub fn stencil_hand_overs(stencil: *mut crate::jsapi::JS::Stencil) -> usize {
    crate::engine::stencil_hand_overs(stencil)
}

/// Turns the compiler's inlining of calls to small functions (patch Q85) on or off for the runtime
/// of `cx`. A runtime starts with it off, or on with `QJS_CALL_INLINING=1`, as do the compilations
/// of frontend contexts created on a thread without a runtime; the variable is read once per
/// process, and a build with `CONFIG_NO_CALL_INLINING` inlines nothing whatever it says. Code
/// compiled for `cx` from then on follows the switch: in its realms, and in a runtime of its own
/// (stencils compiled outside a realm, while a debugger is active or with an exception pending,
/// frontend contexts created on `cx`'s thread from then on). When a stencil's bytecode is compiled
/// again from its source, as when its code went before its bytecode was written, it takes the
/// switch the stencil was first compiled with; an instantiation while a debugger is active compiles
/// a copy of its own without inlining, and `ConvertFrontendErrorsToRuntimeErrors` compiles with the
/// caller's switch at that call.
///
/// The bytecode keeps the decision: code compiled with inlining on keeps its inlined calls when the
/// switch is turned off. An embedder that caches bytecode or stencils keys the cache on the switch
/// the code was compiled with, read when the compilation was requested or the frontend context
/// created, and kept with the code until it is stored. Reading `call_inlining` at any time will do
/// only for an embedder that sets the switch once per runtime before it compiles anything, and
/// creates its frontend contexts after that on a thread with that runtime. A decoded stencil
/// carries no record of the switch.
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn set_call_inlining(cx: *mut crate::jsapi::JSContext, enabled: bool) {
    crate::engine::set_call_inlining(cx, enabled)
}

/// Whether the compiler inlines calls to small functions for the runtime of `cx`
/// (`set_call_inlining`): the switch that a compilation requested now takes, for the key of a cache
/// of bytecode or stencils.
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn call_inlining(cx: *mut crate::jsapi::JSContext) -> bool {
    crate::engine::call_inlining(cx)
}

/// Turns the native kernels (patch Q86) on or off for the runtime of `cx`. A runtime starts with
/// them off, or on with `QJS_NATIVE_KERNELS=1`, as do the compilations of frontend contexts created
/// on a thread without a runtime; the variable is read once per process, as `QJS_CALL_INLINING`
/// is. Code compiled for `cx` from then on follows the switch as it follows `set_call_inlining`'s,
/// with the same exceptions, and an embedder that caches bytecode or stencils keys the cache on it
/// in the same way: as the code was compiled with it.
///
/// A kernel is matched when a function is compiled, and the bytecode keeps the match; it runs only
/// while the switch of the runtime that runs it is on and no debugger is active. So code compiled
/// with the kernels off never runs one, and code compiled with them on runs its bytecode while they
/// are off.
///
/// The library's code is matched only as call inlining (patch Q85) compiles it, so only in code
/// compiled with inlining on (`set_call_inlining`, off by default), and a build with
/// `CONFIG_NO_CALL_INLINING` has no kernel whatever the variables say. At run time only this switch
/// and the debugger are checked: code that was matched keeps running the kernel if inlining alone
/// is turned off later. The match can stop, silently, when the library's code, the output of the
/// bundler or minifier, or the code that inlining produces changes: an embedder that relies on a
/// kernel checks it in a release test, by the growth of `native_kernel_runs` around a known
/// workload in the runtime that runs it, and by the digest the workload computes.
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn set_native_kernels(cx: *mut crate::jsapi::JSContext, enabled: bool) {
    crate::engine::set_native_kernels(cx, enabled)
}

/// Whether the native kernels are on for the runtime of `cx` (`set_native_kernels`): the switch
/// that a compilation requested now takes, for the key of a cache of bytecode or stencils.
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn native_kernels(cx: *mut crate::jsapi::JSContext) -> bool {
    crate::engine::native_kernels(cx)
}

/// How many times a native kernel (patch Q86) ran instead of the bytecode in the runtime of `cx`,
/// for testing the switch end to end, and that a kernel still applies (`set_native_kernels`): it
/// counts the blocks the runtime's kernels computed, and not the first use's check against the
/// bytecode, nor calls in which the bytecode ran.
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn native_kernel_runs(cx: *mut crate::jsapi::JSContext) -> u64 {
    crate::engine::native_kernel_runs(cx)
}

/// Turns native code (patch Q96) on or off for the runtime of `cx`. A build of servo-quickjs with
/// `SERVO_QUICKJS_NATIVE_INCLUDE` has native code, generated by `tools/qjs-native` from a profile,
/// for the functions whose bytecode was profiled; with the switch on, such a function runs it, and
/// returns to the interpreter wherever its values are not what the profile saw. A runtime starts
/// with it off, or on with `QJS_NATIVE=1`, which the shim reads once per process; the engine itself
/// reads it only in builds with its diagnostic variables (the profiling and the checking builds, or
/// `SERVO_QUICKJS_NATIVE_ENV=1`). A function looks for its native code once, at its first call: one
/// called while the switch is off keeps running in the interpreter, so an embedder turns it on
/// before it runs scripts. Without the tier in the build (`SERVO_QUICKJS_NATIVE` and the variables
/// that imply it unset) the switch stays off.
///
/// A function is matched by its bytecode, so its native code is only found when the function is
/// compiled as it was in the profiled run: the same code, with the same call inlining
/// (`set_call_inlining`), which changes the bytecode of a function whose calls it inlines.
///
/// Native code never runs the runtime's interrupt callbacks (`JS_AddInterruptCallback`) itself:
/// where a callback is due in one of its loops, it hands the frame back to the interpreter, which
/// runs the callback and then gives the loop back. A callback may run script, and may activate a
/// debugger. A debugger that becomes active while native code runs a frame (at a breakpoint in a
/// function that it calls) can neither read nor write that frame's arguments and local variables,
/// which it shows as optimized out; the frame's closure variables, `this` and position read as in
/// the interpreter. Native code is not entered while a debugger is active, and does not get a
/// loop back then: a breakpoint or a step that starts while native code runs a frame takes effect
/// in that frame where one of its loops next polls for interrupts (as often as the interpreter's
/// jumps back would); until then, and in code without a loop until the frame returns, native code
/// goes on running it, and does not call a native-call hook installed meanwhile for the builtins
/// it computes in place (the `Math` functions it knows, `charCodeAt`).
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn set_native_code(cx: *mut crate::jsapi::JSContext, enabled: bool) {
    crate::engine::set_native_code(cx, enabled)
}

/// Whether native code is on for the runtime of `cx` (`set_native_code`).
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn native_code(cx: *mut crate::jsapi::JSContext) -> bool {
    crate::engine::native_code(cx)
}

/// The counters of native code (patch Q96) in a runtime, `native_code_stats`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeCodeStats {
    /// Functions that found their native code.
    pub attached: u64,
    /// Calls and loops handed to native code, also the loops that it refused to take over because
    /// a value of the frame was not of a kind it was made for.
    pub entered: u64,
    /// Returns to the interpreter where a value was not what the profile saw.
    pub left: u64,
    /// Functions that no longer run their native code because it returned too often.
    pub dropped: u64,
}

/// The counters of native code in the runtime of `cx`, all 0 in a build without the tier.
///
/// # Safety
/// `cx` must be the live context of the calling thread.
pub unsafe fn native_code_stats(cx: *mut crate::jsapi::JSContext) -> NativeCodeStats {
    let [attached, entered, left, dropped] = crate::engine::native_code_stats(cx);
    NativeCodeStats {
        attached,
        entered,
        left,
        dropped,
    }
}

/// Encodes a stencil like `EncodeStencil_C`, but without the script's text (patch Q81), only its
/// length: the encoding can then only be decoded given the same text (`decode_stencil_with_source`
/// or `decode_stencil_borrowing`). For an embedder that has the script's text when it decodes,
/// such as a cache whose entries are validated against the script's body. A stencil that is
/// compiled again gets the stack limit of `cx`'s runtime, or with a null `cx` QuickJS's default;
/// either is bounded by nine tenths of the thread's stack where the shim knows the stack (Linux,
/// Android, OpenHarmony, Apple's systems), also when the runtime's quota
/// (`JS_SetNativeStackQuota`) reaches further, which its direct compilations keep.
///
/// # Safety
/// As `EncodeStencil_C`: `stencil` must be live, and `cx` the calling thread's context or null,
/// as on a thread without a runtime (`EncodeStencilOffThread_C`); on success the caller frees
/// `*out_data` with `FreeTranscodeBuffer`.
pub unsafe fn encode_stencil_without_source(
    cx: *mut crate::jsapi::JSContext,
    stencil: *mut crate::jsapi::JS::Stencil,
    out_data: *mut *mut u8,
    out_len: *mut usize,
) -> crate::jsapi::JS::TranscodeResult {
    crate::engine::encode_stencil(cx, stencil, true, out_data, out_len)
}

/// Decodes what `encode_stencil_without_source` (or `EncodeStencil_C`) encoded, given the
/// script's text, which must be the text the stencil was compiled from. Only its length is
/// checked (`Failure_BadDecode` if it is not the encoded text's); an encoding with the text uses
/// its own. For an encoding without it, with any other text of that length the functions'
/// `toString` returns parts of it, and while a debugger is active an instantiation compiles that
/// text, so the caller makes sure it is the same text, as a cache that checks a hash of the
/// script's body does.
///
/// # Safety
/// As `DecodeStencil_C`.
pub unsafe fn decode_stencil_with_source(
    cx: *mut crate::jsapi::JSContext,
    options: *const crate::jsapi::JS::ReadOnlyCompileOptions,
    data: *const u8,
    len: usize,
    source: &str,
    out_stencil: *mut *mut crate::jsapi::JS::Stencil,
) -> crate::jsapi::JS::TranscodeResult {
    crate::engine::decode_stencil_with_text(
        cx,
        options,
        data,
        len,
        Some(source.as_bytes()),
        false,
        out_stencil,
    )
}

/// Decodes like `DecodeStencil_C`, or like `decode_stencil_with_source` when given the script's
/// text, without copying the bytecode: the stencil reads it from `data` when it is instantiated
/// or encoded. A collection of delazifications started on the stencil copies it first, so that
/// the reference the collection holds, which `FinishCollectingDelazifications` hands out, never
/// reads `data`.
///
/// # Safety
/// As `DecodeStencil_C`, and the `len` bytes at `data` stay alive and unchanged until every
/// reference to the stencil that the caller holds or handed out is released, also on other
/// threads: the one this returns and any added with `StencilAddRef`.
pub unsafe fn decode_stencil_borrowing(
    cx: *mut crate::jsapi::JSContext,
    options: *const crate::jsapi::JS::ReadOnlyCompileOptions,
    data: *const u8,
    len: usize,
    source: Option<&str>,
    out_stencil: *mut *mut crate::jsapi::JS::Stencil,
) -> crate::jsapi::JS::TranscodeResult {
    crate::engine::decode_stencil_with_text(
        cx,
        options,
        data,
        len,
        source.map(str::as_bytes),
        true,
        out_stencil,
    )
}

/// The live JSObject and DOM stub counts and byte sizes, in the order
/// `(obj_count, obj_size, dom_stub_count, dom_stub_size)`, or all zeroes when the current
/// thread has no live runtime.
///
/// Every value comes from one `JS_ComputeMemoryUsage` walk, so calling this once is cheaper
/// than `obj_usage()` plus `dom_stub_usage()`, each of which walks the whole GC object list.
/// Sizes follow the same rules as those functions: one `sizeof(JSObject)` per object and one
/// `sizeof(JSDomStub)` per stub, with no allocation headers, property storage, shapes or
/// strings.
#[doc(hidden)]
pub fn memory_usage() -> (usize, usize, usize, usize) {
    match crate::engine::try_current() {
        // SAFETY: `cx` is the live runtime of this thread.
        Some(cx) => {
            let usage = unsafe { crate::engine::memory_usage(cx) };
            let (dom_stub_count, dom_stub_size) = usage.dom_stub_usage();
            (
                usage.obj_count as usize,
                usage.obj_size as usize,
                dom_stub_count as usize,
                dom_stub_size as usize,
            )
        }
        None => (0, 0, 0, 0),
    }
}
