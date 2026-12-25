/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Stencils and off-thread compilation of scripts and modules.
//!
//! A stencil is a classic script or a JavaScript module compiled to QuickJS bytecode, which any
//! runtime can instantiate (patch Q50 for scripts and Q58 for modules; both are written and read
//! by `JS_WriteObject`'s bytecode support). A frontend context compiles with a QuickJS runtime of
//! its own, created and freed by each compilation, so that it can compile on any thread. When
//! compiling fails, the frontend context keeps the source, and
//! `ConvertFrontendErrorsToRuntimeErrors` compiles it again in the caller's runtime, which throws
//! the error a compilation there would have thrown.

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{fence, AtomicUsize, Ordering};
use std::sync::Mutex;

use servo_quickjs as q;

use super::eval::{eval, options, source_buffer, CompileOptions};
use super::exception::throw_error;
use super::Cx;
use crate::sys::jsapi as root;

/// The kind of code a stencil holds, so that instantiating it with the matching entry point
/// works and the mismatched one fails.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum StencilKind {
    GlobalScript,
    Module,
}

/// What a `JS::Stencil*` points to. Immutable apart from its count, so any thread can hold it.
struct Stencil {
    refs: AtomicUsize,
    bytecode: Box<[u8]>,
    kind: StencilKind,
    muted_errors: bool,
    /// What debuggers are told about the script when it is instantiated. A stencil decoded
    /// without it is instantiated directly from bytecode.
    #[cfg(qjs_debugger)]
    source: Option<ScriptSource>,
}

#[cfg(qjs_debugger)]
struct ScriptSource {
    url: CString,
    lineno: u32,
    text: Box<[u8]>,
    introduction_type: Option<&'static CStr>,
}

/// What SpiderMonkey keeps on the `ScriptSourceObject` of a script or module while delazifications
/// are collected for it: the stencil it was instantiated from (one reference). QuickJS has no lazy
/// compilation, so nothing is added to the stencil. It is the embedder data of the
/// [[ScriptOrModule]] record of the code (patch Q59), the shim's only use of that data, and so
/// goes away with the script if no Finish or Abort ends the collection first.
struct Delazifications {
    stencil: *mut root::JS::Stencil,
}

/// What a `JS::FrontendContext*` points to.
#[derive(Default)]
struct FrontendContext {
    /// The stack a compilation may use, from `SetNativeStackQuota`, measured from the base of the
    /// calling thread's stack as SpiderMonkey measures it (from where the compilation starts where
    /// the base is unknown); QuickJS's default if 0.
    stack_quota: usize,
    /// The script that failed to compile last.
    failed: Option<FailedCompilation>,
}

struct FailedCompilation {
    /// The source as `eval` takes it.
    source: Vec<u8>,
    /// Whether the source was a module: compiling it again as a script could accept code a module
    /// rejects, such as `import`.
    kind: StencilKind,
    /// The type and message of what the compilation threw, for when compiling again succeeds, as
    /// on a larger stack.
    error: (root::JSExnType, String),
}

pub(crate) unsafe fn NewFrontendContext() -> *mut root::JS::FrontendContext {
    Box::into_raw(Box::<FrontendContext>::default()) as *mut root::JS::FrontendContext
}

pub(crate) unsafe fn DestroyFrontendContext(fc: *mut root::JS::FrontendContext) {
    drop(Box::from_raw(fc as *mut FrontendContext));
}

pub(crate) unsafe fn SetNativeStackQuota(
    fc: *mut root::JS::FrontendContext,
    stackSize: root::JS::NativeStackSize,
) {
    (*(fc as *mut FrontendContext)).stack_quota = stackSize;
}

/// Nine tenths of the thread's stack, as in SpiderMonkey: the rest is left for the frames between
/// the compiler's checks of the stack.
pub(crate) unsafe fn ThreadStackQuotaForSize(stackSize: usize) -> root::JS::NativeStackSize {
    stackSize - stackSize / 10
}

pub(crate) unsafe fn HadFrontendErrors(fc: *mut root::JS::FrontendContext) -> bool {
    (*(fc as *const FrontendContext)).failed.is_some()
}

/// Copies the options, for a compilation that may outlive them.
pub(crate) unsafe fn OwningCompileOptions_for_fc(
    fc: *mut root::JS::FrontendContext,
    rhs: *const root::JS::ReadOnlyCompileOptions,
) -> *mut root::JS::OwningCompileOptions {
    let _ = fc;
    let rhs = options(rhs);
    // A `JS::OwningCompileOptions` starts with its `ReadOnlyCompileOptions`, which is all that
    // mozjs reads of it, so a `CompileOptions` can stand for one.
    let copy = Box::new(CompileOptions {
        base: ptr::read(&rhs.base),
        filename: rhs.filename.clone(),
    });
    Box::into_raw(copy) as *mut root::JS::OwningCompileOptions
}

pub(crate) unsafe fn DeleteOwningCompileOptions(opts: *mut root::JS::OwningCompileOptions) {
    drop(Box::from_raw(opts as *mut CompileOptions));
}

/// Compiles a global script to a stencil in the frontend context's own runtime, recording the
/// source in `fc` when compiling fails.
pub(crate) unsafe fn CompileGlobalScriptToStencil_C(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<root::mozilla::Utf8Unit>,
    out_stencil: *mut root::already_AddRefed<root::JS::Stencil>,
) {
    let stencil = compile_utf8_to_stencil(
        fc,
        options,
        (*srcBuf).units_ as *const u8,
        (*srcBuf).length_ as usize,
        StencilKind::GlobalScript,
        (*srcBuf).units_ as *const u8,
        (*srcBuf).length_ as usize,
    );
    *out_stencil = root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    };
}

/// Compiles UTF-8 source in the frontend context's runtime. `text_*` is the source a debugger is
/// told about (the same bytes for UTF-8, the re-encoded source for UTF-16).
unsafe fn compile_utf8_to_stencil(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    units: *const u8,
    len: usize,
    kind: StencilKind,
    #[cfg_attr(not(qjs_debugger), allow(unused_variables))] text: *const u8,
    #[cfg_attr(not(qjs_debugger), allow(unused_variables))] text_len: usize,
) -> *mut root::JS::Stencil {
    let fc = &mut *(fc as *mut FrontendContext);
    let options = self::options(options);
    let source = source_buffer(options.base.lineno, units, len);
    fc.failed = None;
    match compile(fc.stack_quota, options, &source, kind) {
        Ok(bytecode) => Box::into_raw(Box::new(Stencil {
            refs: AtomicUsize::new(1),
            bytecode,
            kind,
            muted_errors: options.base._base.mutedErrors_,
            #[cfg(qjs_debugger)]
            source: Some(ScriptSource {
                url: options.filename.clone(),
                lineno: options.base.lineno,
                text: slice_or_empty(text, text_len).into(),
                // Introduction types are static strings.
                introduction_type: (!options.base._base.introductionType.is_null())
                    .then(|| CStr::from_ptr(options.base._base.introductionType)),
            }),
        })) as *mut root::JS::Stencil,
        Err(error) => {
            fc.failed = Some(FailedCompilation {
                source,
                kind,
                error,
            });
            ptr::null_mut()
        }
    }
}

#[cfg(qjs_debugger)]
unsafe fn slice_or_empty<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
}

/// `CompileGlobalScriptToStencil`: compiling with a context rather than a frontend context runs on
/// the calling thread, with no stack quota of its own.
pub(crate) unsafe fn CompileGlobalScriptToStencil(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<root::mozilla::Utf8Unit>,
) -> root::already_AddRefed<root::JS::Stencil> {
    compile_with_context(
        cx,
        options,
        (*srcBuf).units_ as *const u8,
        (*srcBuf).length_ as usize,
        StencilKind::GlobalScript,
    )
}

pub(crate) unsafe fn CompileGlobalScriptToStencil1(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<u16>,
) -> root::already_AddRefed<root::JS::Stencil> {
    compile_utf16_with_context(cx, options, srcBuf, StencilKind::GlobalScript)
}

pub(crate) unsafe fn CompileModuleScriptToStencil(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<root::mozilla::Utf8Unit>,
) -> root::already_AddRefed<root::JS::Stencil> {
    compile_with_context(
        cx,
        options,
        (*srcBuf).units_ as *const u8,
        (*srcBuf).length_ as usize,
        StencilKind::Module,
    )
}

pub(crate) unsafe fn CompileModuleScriptToStencil1(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<u16>,
) -> root::already_AddRefed<root::JS::Stencil> {
    compile_utf16_with_context(cx, options, srcBuf, StencilKind::Module)
}

pub(crate) unsafe fn CompileModuleScriptToStencil2(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<root::mozilla::Utf8Unit>,
) -> root::already_AddRefed<root::JS::Stencil> {
    let stencil = compile_utf8_to_stencil(
        fc,
        options,
        (*srcBuf).units_ as *const u8,
        (*srcBuf).length_ as usize,
        StencilKind::Module,
        (*srcBuf).units_ as *const u8,
        (*srcBuf).length_ as usize,
    );
    root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    }
}

pub(crate) unsafe fn CompileModuleScriptToStencil3(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<u16>,
) -> root::already_AddRefed<root::JS::Stencil> {
    let text = super::eval::utf16_source(srcBuf);
    let stencil = compile_utf8_to_stencil(
        fc,
        options,
        text.as_ptr(),
        text.len(),
        StencilKind::Module,
        text.as_ptr(),
        text.len(),
    );
    root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    }
}

/// Compilation with a context. The source is compiled in a runtime of its own, as with a frontend
/// context, and a failure is thrown in `cx` at once, as the caller has no later step at which to
/// convert the errors of a frontend context: `ConvertFrontendErrorsToRuntimeErrors` compiles the
/// source again in `cx`, which throws the same error at the same position.
unsafe fn compile_with_context(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    units: *const u8,
    len: usize,
    kind: StencilKind,
) -> root::already_AddRefed<root::JS::Stencil> {
    let fc = NewFrontendContext();
    let stencil = compile_utf8_to_stencil(fc, options, units, len, kind, units, len);
    if stencil.is_null() {
        ConvertFrontendErrorsToRuntimeErrors(cx, fc, options);
    }
    DestroyFrontendContext(fc);
    root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    }
}

/// UTF-16 source becomes UTF-8 for QuickJS, as `Evaluate` and `CompileModule` already do. A
/// failure is thrown in `cx`, like `compile_with_context`.
unsafe fn compile_utf16_with_context(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<u16>,
    kind: StencilKind,
) -> root::already_AddRefed<root::JS::Stencil> {
    let text = super::eval::utf16_source(srcBuf);
    let fc = NewFrontendContext();
    let stencil = compile_utf8_to_stencil(
        fc,
        options,
        text.as_ptr(),
        text.len(),
        kind,
        text.as_ptr(),
        text.len(),
    );
    if stencil.is_null() {
        ConvertFrontendErrorsToRuntimeErrors(cx, fc, options);
    }
    DestroyFrontendContext(fc);
    root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    }
}

/// The highest address of the calling thread's stack, where it starts, if known.
fn thread_stack_base() -> Option<usize> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return None;
        }
        let (mut low, mut size) = (ptr::null_mut(), 0);
        let found = libc::pthread_attr_getstack(&attr, &mut low, &mut size) == 0;
        libc::pthread_attr_destroy(&mut attr);
        found.then(|| low as usize + size)
    }
    #[cfg(target_vendor = "apple")]
    unsafe {
        Some(libc::pthread_get_stackaddr_np(libc::pthread_self()) as usize)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    None
}

/// Compiles `source` in a runtime of its own, on the calling thread, to the bytecode of a global
/// script or module, or to the type and message of the error compiling threw.
unsafe fn compile(
    stack_quota: usize,
    options: &CompileOptions,
    source: &[u8],
    kind: StencilKind,
) -> Result<Box<[u8]>, (root::JSExnType, String)> {
    let out_of_memory = || {
        (
            root::JSExnType::JSEXN_INTERNALERR,
            "out of memory".to_owned(),
        )
    };
    let rt = q::JS_NewRuntime();
    if rt.is_null() {
        return Err(out_of_memory());
    }
    let ctx = q::JS_NewContext(rt);
    let result = if ctx.is_null() {
        Err(out_of_memory())
    } else {
        // The quota is the compilation's, not the context's, and counts from the base of the
        // thread's stack (patch Q94 for an address).
        if stack_quota > 0 {
            match thread_stack_base() {
                Some(base) => q::JS_SetStackLimit(rt, base.saturating_sub(stack_quota)),
                None => q::JS_SetMaxStackSize(rt, stack_quota),
            }
        }
        let fun = q::JS_Eval(
            ctx,
            source.as_ptr() as *const c_char,
            source.len() - 1,
            options.filename.as_ptr(),
            compile_flags(kind),
        );
        let result = if q::JS_IsException(fun) != 0 {
            Err(take_exception(ctx))
        } else {
            let mut len = 0;
            let buf = q::JS_WriteObject(ctx, &mut len, fun, q::JS_WRITE_OBJ_BYTECODE as i32);
            q::JS_FreeValue(ctx, fun);
            if buf.is_null() {
                Err(take_exception(ctx))
            } else {
                let bytecode = std::slice::from_raw_parts(buf, len).into();
                q::js_free(ctx, buf as *mut c_void);
                Ok(bytecode)
            }
        };
        q::JS_FreeContext(ctx);
        result
    };
    q::JS_FreeRuntime(rt);
    result
}

/// The `JS_Eval` flags for compiling code of `kind`. Modules keep their requests unresolved, as
/// `CompileModule1` does: the instantiation links them through `JS_LinkModule` (patch Q7).
fn compile_flags(kind: StencilKind) -> i32 {
    match kind {
        StencilKind::GlobalScript => (q::JS_EVAL_TYPE_GLOBAL | q::JS_EVAL_FLAG_COMPILE_ONLY) as i32,
        StencilKind::Module => {
            (q::JS_EVAL_TYPE_MODULE | q::JS_EVAL_FLAG_COMPILE_ONLY | q::JS_EVAL_FLAG_NO_RESOLVE)
                as i32
        }
    }
}

/// Takes the pending exception of `ctx`: the type and message of an error, or an internal error
/// with the value as a string.
unsafe fn take_exception(ctx: *mut q::JSContext) -> (root::JSExnType, String) {
    let exception = q::JS_GetException(ctx);
    let (kind, value) = if q::JS_IsError(ctx, exception) != 0 {
        let name = to_string(ctx, q::JS_GetPropertyStr(ctx, exception, c"name".as_ptr()));
        let kind = match name.as_deref() {
            Some("SyntaxError") => root::JSExnType::JSEXN_SYNTAXERR,
            Some("TypeError") => root::JSExnType::JSEXN_TYPEERR,
            Some("RangeError") => root::JSExnType::JSEXN_RANGEERR,
            Some("ReferenceError") => root::JSExnType::JSEXN_REFERENCEERR,
            _ => root::JSExnType::JSEXN_INTERNALERR,
        };
        let message = q::JS_GetPropertyStr(ctx, exception, c"message".as_ptr());
        (kind, message)
    } else {
        let value = q::JS_DupValue(ctx, exception);
        (root::JSExnType::JSEXN_INTERNALERR, value)
    };
    q::JS_FreeValue(ctx, exception);
    let message = to_string(ctx, value).unwrap_or_else(|| "compilation failed".to_owned());
    (kind, message)
}

/// Converts `value`, which it frees, to a string.
unsafe fn to_string(ctx: *mut q::JSContext, value: q::JSValue) -> Option<String> {
    let text = q::JS_ToCStringLen2(ctx, ptr::null_mut(), value, 0);
    q::JS_FreeValue(ctx, value);
    if text.is_null() {
        q::JS_FreeValue(ctx, q::JS_GetException(ctx));
        return None;
    }
    let string = CStr::from_ptr(text).to_string_lossy().into_owned();
    q::JS_FreeCString(ctx, text);
    Some(string)
}

/// The format of an encoded stencil, as `EncodeStencil_C` writes it. Integers are
/// little-endian.
///
/// - `MAGIC`, the format version (u16), the kind (u8: 0 for a global script, 1 for a module) and
///   the flags (u8, `FLAG_*`);
/// - the transcoding build id (u32 length, then its bytes);
/// - the bytecode that `JS_WriteObject` wrote (u32 length, then its bytes);
/// - with `FLAG_SOURCE`, what debuggers are told about the script: its line number (u32), its URL
///   (u32 length, then its bytes) and its source text (u32 length, then its bytes).
///
/// QuickJS's bytecode reader checks its bytecode version, but neither opcodes, operands nor jump
/// targets, so the build id is what ties the bytecode to this build. Unlike SpiderMonkey's, the
/// encoding has no hash of its content: bytes that were changed after encoding are not detected
/// and can crash the process when instantiated.
const MAGIC: [u8; 4] = *b"QJSs";
const FORMAT_VERSION: u16 = 1;
/// Errors are muted, as for a cross-origin script: SpiderMonkey keeps the flag with the source in
/// the encoded stencil, not in the decode options.
const FLAG_MUTED_ERRORS: u8 = 1 << 0;
const FLAG_SOURCE: u8 = 1 << 1;

static BUILD_ID_OP: Mutex<root::JS::BuildIdOp> = Mutex::new(None);

pub(crate) unsafe fn SetProcessBuildIdOp(buildIdOp: root::JS::BuildIdOp) {
    *BUILD_ID_OP.lock().unwrap_or_else(|e| e.into_inner()) = buildIdOp;
}

/// A `JS::BuildIdCharVector*` points to a `Vec<u8>` of the shim's, which only the build id op
/// gets, to pass to `SetBuildId`.
pub(crate) unsafe fn SetBuildId(
    buildId: *mut root::JS::BuildIdCharVector,
    chars: *const c_char,
    len: usize,
) -> bool {
    let id = &mut *(buildId as *mut Vec<u8>);
    id.clear();
    if len > 0 {
        id.extend_from_slice(std::slice::from_raw_parts(chars as *const u8, len));
    }
    true
}

/// The build id of encoded stencils, as SpiderMonkey's `GetScriptTranscodingBuildId`: the process
/// build id, then `-`, the pointer size and the byte order. None without a build id op, or if it
/// fails.
unsafe fn transcoding_build_id() -> Option<Vec<u8>> {
    let op = (*BUILD_ID_OP.lock().unwrap_or_else(|e| e.into_inner()))?;
    let mut id = Vec::new();
    if !op(&mut id as *mut Vec<u8> as *mut root::JS::BuildIdCharVector) {
        return None;
    }
    id.push(b'-');
    id.push(if cfg!(target_pointer_width = "32") {
        b'4'
    } else {
        b'8'
    });
    id.push(if cfg!(target_endian = "little") {
        b'l'
    } else {
        b'b'
    });
    Some(id)
}

/// Appends `bytes` with their length, or fails if they are too long for the format.
fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), root::JS::TranscodeResult> {
    let len = u32::try_from(bytes.len()).map_err(|_| root::JS::TranscodeResult::Failure)?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

/// Encodes `stencil`; `Throw` without a build id.
unsafe fn encode(stencil: &Stencil) -> Result<Box<[u8]>, root::JS::TranscodeResult> {
    let build_id = transcoding_build_id().ok_or(root::JS::TranscodeResult::Throw)?;
    #[cfg(qjs_debugger)]
    let source = stencil.source.as_ref();
    #[cfg(not(qjs_debugger))]
    let source: Option<&()> = None;
    let mut flags = 0;
    if stencil.muted_errors {
        flags |= FLAG_MUTED_ERRORS;
    }
    if source.is_some() {
        flags |= FLAG_SOURCE;
    }
    let mut out = Vec::with_capacity(32 + build_id.len() + stencil.bytecode.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.push(match stencil.kind {
        StencilKind::GlobalScript => 0,
        StencilKind::Module => 1,
    });
    out.push(flags);
    push_bytes(&mut out, &build_id)?;
    push_bytes(&mut out, &stencil.bytecode)?;
    #[cfg(qjs_debugger)]
    if let Some(source) = source {
        out.extend_from_slice(&source.lineno.to_le_bytes());
        push_bytes(&mut out, source.url.to_bytes())?;
        push_bytes(&mut out, &source.text)?;
    }
    Ok(out.into_boxed_slice())
}

/// Reads an encoded stencil from the front.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.0.len() < len {
            return None;
        }
        let (taken, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()?;
        self.take(len as usize)
    }
}

/// Decodes what `encode` wrote, copying it. `introduction_type` is the decode options'.
#[cfg_attr(not(qjs_debugger), allow(unused_variables))]
unsafe fn decode(
    bytes: &[u8],
    introduction_type: *const c_char,
) -> Result<Stencil, root::JS::TranscodeResult> {
    use root::JS::TranscodeResult::{Failure_BadBuildId, Failure_BadDecode, Throw};
    let mut reader = Reader(bytes);
    if reader.take(MAGIC.len()) != Some(&MAGIC[..]) || reader.u16() != Some(FORMAT_VERSION) {
        return Err(Failure_BadDecode);
    }
    let kind = match reader.u8() {
        Some(0) => StencilKind::GlobalScript,
        Some(1) => StencilKind::Module,
        _ => return Err(Failure_BadDecode),
    };
    let flags = reader.u8().ok_or(Failure_BadDecode)?;
    if flags & !(FLAG_MUTED_ERRORS | FLAG_SOURCE) != 0 {
        return Err(Failure_BadDecode);
    }
    let build_id = reader.bytes().ok_or(Failure_BadDecode)?;
    if build_id != transcoding_build_id().ok_or(Throw)? {
        return Err(Failure_BadBuildId);
    }
    let bytecode = reader.bytes().ok_or(Failure_BadDecode)?;
    let source = if flags & FLAG_SOURCE != 0 {
        let lineno = reader.u32().ok_or(Failure_BadDecode)?;
        let url = reader.bytes().ok_or(Failure_BadDecode)?;
        let text = reader.bytes().ok_or(Failure_BadDecode)?;
        Some((lineno, url, text))
    } else {
        None
    };
    if !reader.0.is_empty() {
        return Err(Failure_BadDecode);
    }
    Ok(Stencil {
        refs: AtomicUsize::new(1),
        bytecode: bytecode.into(),
        kind,
        muted_errors: flags & FLAG_MUTED_ERRORS != 0,
        #[cfg(qjs_debugger)]
        source: match source {
            Some((lineno, url, text)) => Some(ScriptSource {
                url: CString::new(url).map_err(|_| Failure_BadDecode)?,
                lineno,
                text: text.into(),
                // Introduction types are static strings.
                introduction_type: (!introduction_type.is_null())
                    .then(|| CStr::from_ptr(introduction_type)),
            }),
            None => None,
        },
    })
}

/// Hands an encoding to the caller, who frees it with `FreeTranscodeBuffer`.
unsafe fn take_encoding(
    encoded: Result<Box<[u8]>, root::JS::TranscodeResult>,
    out_data: *mut *mut u8,
    out_len: *mut usize,
) -> root::JS::TranscodeResult {
    *out_data = ptr::null_mut();
    *out_len = 0;
    match encoded {
        Ok(bytes) => {
            *out_len = bytes.len();
            *out_data = Box::into_raw(bytes) as *mut u8;
            root::JS::TranscodeResult::Ok
        }
        Err(result) => result,
    }
}

/// Decodes `len` bytes at `data` into `*out_stencil`, which is null on failure.
unsafe fn decode_into(
    data: *const u8,
    len: usize,
    introduction_type: *const c_char,
    out_stencil: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    if out_stencil.is_null() {
        return root::JS::TranscodeResult::Failure_BadDecode;
    }
    *out_stencil = ptr::null_mut();
    if data.is_null() && len > 0 {
        return root::JS::TranscodeResult::Failure_BadDecode;
    }
    let bytes = if len == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(data, len)
    };
    match decode(bytes, introduction_type) {
        Ok(stencil) => {
            *out_stencil = Box::into_raw(Box::new(stencil)) as *mut root::JS::Stencil;
            root::JS::TranscodeResult::Ok
        }
        Err(result) => result,
    }
}

/// Throws in `cx` for a `Throw` result, which only a missing build id gives.
unsafe fn throw_for(cx: *mut root::JSContext, result: root::JS::TranscodeResult) {
    if result == root::JS::TranscodeResult::Throw && !cx.is_null() {
        throw_error(
            cx,
            root::JSExnType::JSEXN_INTERNALERR,
            c"no build id to transcode stencils with: call SetProcessBuildIdOp",
        );
    }
}

/// Encodes a stencil with its source, muted errors and the build id. On success, the caller frees
/// `*out_data` with `FreeTranscodeBuffer`.
pub(crate) unsafe fn EncodeStencil_C(
    cx: *mut root::JSContext,
    stencil: *mut root::JS::Stencil,
    out_data: *mut *mut u8,
    out_len: *mut usize,
) -> root::JS::TranscodeResult {
    let result = take_encoding(encode(&*(stencil as *const Stencil)), out_data, out_len);
    throw_for(cx, result);
    result
}

pub(crate) unsafe fn EncodeStencilOffThread_C(
    fc: *mut root::JS::FrontendContext,
    stencil: *mut root::JS::Stencil,
    out_data: *mut *mut u8,
    out_len: *mut usize,
) -> root::JS::TranscodeResult {
    let _ = fc;
    take_encoding(encode(&*(stencil as *const Stencil)), out_data, out_len)
}

/// `len` must be the length `EncodeStencil_C` gave with `data`.
pub(crate) unsafe fn FreeTranscodeBuffer(data: *mut u8, len: usize) {
    if !data.is_null() {
        drop(Box::from_raw(ptr::slice_from_raw_parts_mut(data, len)));
    }
}

/// Decodes what `EncodeStencil_C` encoded. The stencil copies the bytes; its URL and muted errors
/// come from them, as in SpiderMonkey, and only the introduction type from `options`.
pub(crate) unsafe fn DecodeStencil_C(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    data: *const u8,
    len: usize,
    out_stencil: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let result = decode_into(data, len, compile_introduction_type(options), out_stencil);
    throw_for(cx, result);
    result
}

pub(crate) unsafe fn DecodeStencilOffThread_C(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    data: *const u8,
    len: usize,
    out_stencil: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let _ = fc;
    decode_into(data, len, compile_introduction_type(options), out_stencil)
}

unsafe fn compile_introduction_type(
    options: *const root::JS::ReadOnlyCompileOptions,
) -> *const c_char {
    if options.is_null() {
        ptr::null()
    } else {
        (*options)._base.introductionType
    }
}

/// The JSAPI form of `DecodeStencil_C`, for a `TranscodeRange` of what `EncodeStencil_C`
/// encoded. The stencil never borrows the range, whatever `borrowBuffer` says.
pub(crate) unsafe fn DecodeStencil(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyDecodeOptions,
    range: *const root::JS::TranscodeRange,
    stencilOut: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let result = decode_range(options, range, stencilOut);
    throw_for(cx, result);
    result
}

pub(crate) unsafe fn DecodeStencil1(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyDecodeOptions,
    range: *const root::JS::TranscodeRange,
    stencilOut: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let _ = fc;
    decode_range(options, range, stencilOut)
}

unsafe fn decode_range(
    options: *const root::JS::ReadOnlyDecodeOptions,
    range: *const root::JS::TranscodeRange,
    stencilOut: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    if !stencilOut.is_null() {
        *stencilOut = ptr::null_mut();
    }
    if range.is_null() || stencilOut.is_null() {
        return root::JS::TranscodeResult::Failure_BadDecode;
    }
    let range = &*range;
    let start = range.mStart.mPtr as usize;
    let end = range.mEnd.mPtr as usize;
    let len = match (range.mStart.mPtr.is_null(), range.mEnd.mPtr.is_null()) {
        // An empty range may have null ends, but a non-empty range needs both.
        (true, true) => 0,
        (true, false) | (false, true) => return root::JS::TranscodeResult::Failure_BadDecode,
        (false, false) if end >= start => end - start,
        (false, false) => return root::JS::TranscodeResult::Failure_BadDecode,
    };
    let introduction_type = if options.is_null() {
        ptr::null()
    } else {
        (*options).introductionType
    };
    decode_into(
        range.mStart.mPtr as *const u8,
        len,
        introduction_type,
        stencilOut,
    )
}

/// QuickJS stencils have no asm.js, which SpiderMonkey cannot encode.
pub(crate) unsafe fn IsStencilCacheable(stencil: *mut root::JS::Stencil) -> bool {
    let _ = stencil;
    true
}

/// Ends the collection of `code`, the code of a script (`JS_TAG_FUNCTION_BYTECODE`) or a module
/// (`JS_TAG_MODULE`), and returns its stencil with the record's reference, if it was collecting.
unsafe fn take_delazifications(code: q::JSValue) -> Option<*mut root::JS::Stencil> {
    let data = q::JS_GetScriptHostData(code) as *mut Delazifications;
    if data.is_null() {
        return None;
    }
    q::JS_SetScriptHostData(code, ptr::null_mut());
    Some(Box::from_raw(data).stencil)
}

/// `JSScriptHostDataFinalizer`: releases the stencil of a script or module freed while collecting.
/// Only Rust runs here, as the record can be freed during a GC.
pub(crate) unsafe extern "C" fn release_delazifications(_rt: *mut q::JSRuntime, data: *mut c_void) {
    let data = Box::from_raw(data as *mut Delazifications);
    StencilRelease(data.stencil);
}

unsafe fn start_collecting(
    code: q::JSValue,
    stencil: *mut root::JS::Stencil,
    result: *mut root::JS::CollectDelazificationsResult,
) {
    let outcome = if stencil.is_null() {
        root::JS::CollectDelazificationsResult::NotSupported
    } else if !q::JS_GetScriptHostData(code).is_null() {
        root::JS::CollectDelazificationsResult::AlreadyStarted
    } else {
        let data = Box::into_raw(Box::new(Delazifications { stencil }));
        if q::JS_SetScriptHostData(code, data as *mut c_void) < 0 {
            drop(Box::from_raw(data));
            root::JS::CollectDelazificationsResult::NotSupported
        } else {
            StencilAddRef(stencil);
            root::JS::CollectDelazificationsResult::NewlyStarted
        }
    };
    if !result.is_null() {
        *result = outcome;
    }
}

unsafe fn finish_collecting(
    cx: *mut root::JSContext,
    code: q::JSValue,
    stencilOut: *mut *mut root::JS::Stencil,
) -> bool {
    if !stencilOut.is_null() {
        *stencilOut = ptr::null_mut();
    }
    match take_delazifications(code) {
        Some(stencil) => {
            if stencilOut.is_null() {
                StencilRelease(stencil);
            } else {
                *stencilOut = stencil;
            }
            true
        }
        None => {
            if !cx.is_null() {
                throw_error(
                    cx,
                    root::JSExnType::JSEXN_ERR,
                    c"Not collecting delazifications",
                );
            }
            false
        }
    }
}

unsafe fn abort_collecting(code: q::JSValue) {
    if let Some(stencil) = take_delazifications(code) {
        StencilRelease(stencil);
    }
}

fn script_code(script: *mut root::JSScript) -> q::JSValue {
    q::JSValue::mkptr(q::JS_TAG_FUNCTION_BYTECODE, script as *mut c_void)
}

/// The `JSModuleDef` of a module record, or `JS_UNDEFINED`, which has no [[ScriptOrModule]] record.
unsafe fn module_code(module: *mut root::JSObject) -> q::JSValue {
    match super::module::module_def_of(module) {
        Some(m) => q::JSValue::mkptr(q::JS_TAG_MODULE, m as *mut c_void),
        None => q::JS_UNDEFINED,
    }
}

pub(crate) unsafe fn StartCollectingDelazifications(
    _cx: *mut root::JSContext,
    script: root::JS::Handle<*mut root::JSScript>,
    stencil: *mut root::JS::Stencil,
    result: *mut root::JS::CollectDelazificationsResult,
) -> bool {
    start_collecting(script_code(*script.ptr), stencil, result);
    true
}

pub(crate) unsafe fn StartCollectingDelazifications1(
    _cx: *mut root::JSContext,
    module: root::JS::Handle<*mut root::JSObject>,
    stencil: *mut root::JS::Stencil,
    result: *mut root::JS::CollectDelazificationsResult,
) -> bool {
    start_collecting(module_code(*module.ptr), stencil, result);
    true
}

pub(crate) unsafe fn FinishCollectingDelazifications(
    cx: *mut root::JSContext,
    script: root::JS::Handle<*mut root::JSScript>,
    stencilOut: *mut *mut root::JS::Stencil,
) -> bool {
    finish_collecting(cx, script_code(*script.ptr), stencilOut)
}

pub(crate) unsafe fn FinishCollectingDelazifications1(
    cx: *mut root::JSContext,
    module: root::JS::Handle<*mut root::JSObject>,
    stencilOut: *mut *mut root::JS::Stencil,
) -> bool {
    finish_collecting(cx, module_code(*module.ptr), stencilOut)
}

/// Ends the collection and releases the stencil, as in SpiderMonkey.
pub(crate) unsafe fn AbortCollectingDelazifications(script: *mut root::JSScript) {
    if !script.is_null() {
        abort_collecting(script_code(script));
    }
}

pub(crate) unsafe fn AbortCollectingDelazifications1(module: *mut root::JSObject) {
    abort_collecting(module_code(module));
}

pub(crate) unsafe fn PrepareForInstantiate(
    fc: *mut root::JS::FrontendContext,
    stencil: *mut root::JS::Stencil,
    storage: *mut root::JS::InstantiationStorage,
) -> bool {
    let _ = (fc, stencil, storage);
    true
}

pub(crate) unsafe fn InstantiateGlobalStencil(
    cx: *mut root::JSContext,
    options: *const root::JS::InstantiateOptions,
    stencil: *mut root::JS::Stencil,
    storage: *mut root::JS::InstantiationStorage,
) -> *mut root::JSScript {
    let _ = (options, storage);
    let cx = Cx::from_raw(cx);
    let stencil = &*(stencil as *const Stencil);
    if stencil.kind != StencilKind::GlobalScript {
        q::JS_ThrowTypeError(cx.qctx(), c"stencil is not a global script".as_ptr());
        return ptr::null_mut();
    }
    let flags = if stencil.muted_errors {
        q::JS_EVAL_FLAG_MUTED_ERRORS as i32
    } else {
        0
    };
    #[cfg(qjs_debugger)]
    if cx.debugger.is_active() {
        return instantiate_for_debuggers(cx, stencil, flags);
    }
    let bytecode = &stencil.bytecode;
    let script = q::JS_ReadScript(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags);
    if q::JS_IsException(script) != 0 {
        return ptr::null_mut();
    }
    cx.adopt(script).to_qjs().ptr() as *mut root::JSScript
}

/// Instantiates the module of a stencil in the calling realm: the module record QuickJS reads from
/// the stencil's bytecode with its own [[ScriptOrModule]] record (patch Q58), linked later through
/// `JS_LinkModule` (patch Q7). With a debugger, the module is compiled again from its source, as a
/// script is, so that it has SpiderMonkey's statement positions and sourceURL.
pub(crate) unsafe fn InstantiateModuleStencil(
    cx: *mut root::JSContext,
    options: *const root::JS::InstantiateOptions,
    stencil: *mut root::JS::Stencil,
    storage: *mut root::JS::InstantiationStorage,
) -> *mut root::JSObject {
    let _ = (options, storage);
    let cx = Cx::from_raw(cx);
    let stencil = &*(stencil as *const Stencil);
    if stencil.kind != StencilKind::Module {
        q::JS_ThrowTypeError(cx.qctx(), c"stencil is not a module".as_ptr());
        return ptr::null_mut();
    }
    let flags = if stencil.muted_errors {
        q::JS_EVAL_FLAG_MUTED_ERRORS as i32
    } else {
        0
    };
    #[cfg(qjs_debugger)]
    if cx.debugger.is_active() {
        let module = instantiate_module_for_debuggers(cx, stencil, flags);
        if module.is_null() {
            return ptr::null_mut();
        }
        return module;
    }
    let bytecode = &stencil.bytecode;
    let module = q::JS_ReadModule(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags);
    if q::JS_IsException(module) != 0 {
        return ptr::null_mut();
    }
    super::module::new_module_object(cx, module, super::module::ModuleKind::JavaScript)
}

/// Instantiates the script of a stencil while a debugger is active, which is told about it. The
/// parser records statement positions and sourceURL directives for debuggers only while they are
/// active, so the script is compiled again from its source.
#[cfg(qjs_debugger)]
unsafe fn instantiate_for_debuggers(cx: &Cx, stencil: &Stencil, flags: i32) -> *mut root::JSScript {
    let Some(source) = &stencil.source else {
        let bytecode = &stencil.bytecode;
        let script = q::JS_ReadScript(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags);
        if q::JS_IsException(script) != 0 {
            return ptr::null_mut();
        }
        // A stencil decoded without source has nothing to recompile; the debugger is
        // still told about the script.
        if super::new_decoded_script(cx, script) < 0 {
            super::reinterrupt(cx, cx.qctx());
        }
        return cx.adopt(script).to_qjs().ptr() as *mut root::JSScript;
    };
    let buf = source_buffer(source.lineno, source.text.as_ptr(), source.text.len());
    let mut script = q::JS_Eval(
        cx.qctx(),
        buf.as_ptr() as *const c_char,
        buf.len() - 1,
        source.url.as_ptr(),
        flags | (q::JS_EVAL_TYPE_GLOBAL | q::JS_EVAL_FLAG_COMPILE_ONLY) as i32,
    );
    if q::JS_IsException(script) != 0 {
        // Compiling here can fail where the compiling thread succeeded, with less stack left: the
        // bytecode then, with QuickJS's positions.
        q::JS_FreeValue(cx.qctx(), q::JS_GetException(cx.qctx()));
        let bytecode = &stencil.bytecode;
        script = q::JS_ReadScript(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags);
        if q::JS_IsException(script) != 0 {
            return ptr::null_mut();
        }
    }
    // A termination of a hook requests the interrupt again, which terminates the script when it
    // runs.
    if super::new_script(
        cx,
        script,
        &source.url,
        &source.text,
        source.introduction_type.map_or(ptr::null(), CStr::as_ptr),
        source.lineno,
    ) < 0
    {
        super::reinterrupt(cx, cx.qctx());
    }
    cx.adopt(script).to_qjs().ptr() as *mut root::JSScript
}

/// Instantiates a module stencil while a debugger is active. As for a global script, the parser
/// gathered positions and the sourceURL only when it compiled while a debugger was active, so the
/// module is compiled again from the kept source.
#[cfg(qjs_debugger)]
unsafe fn instantiate_module_for_debuggers(
    cx: &Cx,
    stencil: &Stencil,
    flags: i32,
) -> *mut root::JSObject {
    let Some(source) = &stencil.source else {
        let bytecode = &stencil.bytecode;
        let module = q::JS_ReadModule(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags);
        if module.tag() == q::JS_TAG_EXCEPTION {
            return ptr::null_mut();
        }
        // A stencil decoded without source has nothing to recompile; the debugger is
        // still told about the module.
        let code = q::JS_GetModuleScript(cx.qctx(), module.ptr() as *mut q::JSModuleDef);
        if code.tag() == q::JS_TAG_FUNCTION_BYTECODE {
            if super::new_decoded_script(cx, code) < 0 {
                super::reinterrupt(cx, cx.qctx());
            }
            q::JS_FreeValue(cx.qctx(), code);
        }
        return super::module::new_module_object(cx, module, super::module::ModuleKind::JavaScript);
    };
    let buf = source_buffer(source.lineno, source.text.as_ptr(), source.text.len());
    let mut module = q::JS_Eval(
        cx.qctx(),
        buf.as_ptr() as *const c_char,
        buf.len() - 1,
        source.url.as_ptr(),
        flags
            | (q::JS_EVAL_TYPE_MODULE | q::JS_EVAL_FLAG_COMPILE_ONLY | q::JS_EVAL_FLAG_NO_RESOLVE)
                as i32,
    );
    if module.tag() == q::JS_TAG_EXCEPTION {
        // Compiling here can fail where the compiling thread succeeded, with less stack left: the
        // bytecode then, with QuickJS's positions.
        q::JS_FreeValue(cx.qctx(), q::JS_GetException(cx.qctx()));
        let bytecode = &stencil.bytecode;
        module = q::JS_ReadModule(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags);
        if module.tag() == q::JS_TAG_EXCEPTION {
            return ptr::null_mut();
        }
    }
    let code = q::JS_GetModuleScript(cx.qctx(), module.ptr() as *mut q::JSModuleDef);
    if code.tag() == q::JS_TAG_FUNCTION_BYTECODE {
        if super::new_script(
            cx,
            code,
            &source.url,
            &source.text,
            source.introduction_type.map_or(ptr::null(), CStr::as_ptr),
            source.lineno,
        ) < 0
        {
            super::reinterrupt(cx, cx.qctx());
        }
        q::JS_FreeValue(cx.qctx(), code);
    }
    super::module::new_module_object(cx, module, super::module::ModuleKind::JavaScript)
}

/// Throws the error of the frontend context's failed compilation: compiles its source again in
/// `cx`'s runtime, which throws what a compilation there throws, or throws the first
/// compilation's error if this one succeeds. Returns true: an error is pending either way.
pub(crate) unsafe fn ConvertFrontendErrorsToRuntimeErrors(
    cx: *mut root::JSContext,
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
) -> bool {
    let Some(failed) = &(*(fc as *const FrontendContext)).failed else {
        return true;
    };
    let raw_cx = cx;
    let cx = Cx::from_raw(cx);
    let options = self::options(options);
    let flags = compile_flags(failed.kind);
    let script = eval(cx, options, &failed.source, flags);
    if q::JS_IsException(script) == 0 {
        if script.tag() == q::JS_TAG_MODULE {
            // Compiled only to throw the error: it goes with this reference (patch Q92).
            q::JS_DetachModule(cx.qctx(), script.ptr() as *mut q::JSModuleDef);
        }
        q::JS_FreeValue(cx.qctx(), script);
        let (kind, message) = &failed.error;
        let message = CString::new(message.replace('\0', "")).unwrap_or_default();
        throw_error(raw_cx, *kind, &message);
    }
    true
}

pub(crate) unsafe fn StencilAddRef(stencil: *mut root::JS::Stencil) {
    (*(stencil as *const Stencil))
        .refs
        .fetch_add(1, Ordering::Relaxed);
}

pub(crate) unsafe fn StencilRelease(stencil: *mut root::JS::Stencil) {
    let s = stencil as *mut Stencil;
    if (*s).refs.fetch_sub(1, Ordering::Release) == 1 {
        fence(Ordering::Acquire);
        drop(Box::from_raw(s));
    }
}
