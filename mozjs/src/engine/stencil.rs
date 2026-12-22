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
//!
//! A classic script or module compiled with a context is compiled in that context's runtime and
//! realm instead, without a debugger: the stencil keeps the code, which the first instantiation
//! there uses as it is while the stencil still has it, and writes the bytecode from it, if it has
//! none, when it is encoded with a context of that runtime or instantiated again; a module's
//! bytecode is that of its code also after it was linked and evaluated (patch Q89). Until an
//! instantiation takes it, a module is off its realm's list of modules, which would keep it until
//! the realm dies (Q89), so that only the stencil keeps it, as it keeps a script's code. When a
//! script starts to collect delazifications into the stencil, whose record keeps the stencil, the
//! stencil gives the code up, as the code keeps its realm: if the script is that code, the bytecode
//! is written from it when the collection ends, if the stencil has none and the code is still
//! there, which an encoding usually follows, so that it can be encoded on any thread; any other
//! code of the runtime's it writes the bytecode from first. Such "live" code is the runtime's, so
//! the stencil also gives it up when the runtime is destroyed. Without it, the bytecode is compiled
//! again from the source in a runtime of its own, as for an encoding or another instantiation while
//! the stencil's own script collects, and for an encoding with a frontend context or a null context
//! that finds no bytecode, also on the runtime's thread.
//!
//! Once the stencil has its bytecode, however it got it, it gives the code up (`Stencil::settle`),
//! whether an instantiation took it or not: a first instantiation in the realm then reads the
//! bytecode as any other. On another thread it leaves the code to the runtime's, as it leaves the
//! code of a stencil released there, and as an instantiation for a debugger or a collection in
//! another runtime leaves it (`Stencil::hand_over`): that thread frees it when it next drains its
//! whole autorelease pool, which Servo does after each task, runs a full GC through the JSAPI, or
//! compiles to a stencil with a context (`tidy_stencils`); a runtime destroyed first frees it
//! without writing the bytecode (`detach_live_stencils`). The bytecode is written on the
//! embedder's behalf, by encodings, instantiations and collections, which run no script and leave
//! a pending exception as they found it (`write_quietly`): with an exception pending, or when the
//! write fails, the bytecode is compiled again from the source instead. Compiled with a context,
//! code has the caller's native stack limit, as with a direct compilation, not that of a runtime
//! of its own.
//!
//! The compiler's switches (`CompileSwitches`) are those of the runtime the code is compiled for:
//! code compiled in a realm reads them there, when it is compiled; a runtime of its own takes those
//! of the context's runtime, or of the runtime of the thread that created the frontend context,
//! when it was created (a new runtime's if that thread has none); and a stencil's source compiled
//! again takes those it was first compiled with, so that its bytecode is the same however it gets
//! it.

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::atomic::{fence, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use servo_quickjs as q;

use super::eval::{eval, options, source_buffer, CompileOptions};
use super::exception::throw_error;
use super::{CompileSwitches, Cx};
use crate::sys::jsapi as root;

/// The kind of code a stencil holds, so that instantiating it with the matching entry point
/// works and the mismatched one fails.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum StencilKind {
    GlobalScript,
    Module,
}

/// What a `JS::Stencil*` points to. Any thread can hold it; its live code is only touched on its
/// runtime's thread.
struct Stencil {
    refs: AtomicUsize,
    /// The bytecode, without the script's text; for live code written when first needed.
    bytecode: OnceLock<Bytecode>,
    /// The code of a script compiled in the runtime and realm that use it.
    live: Mutex<Option<LiveCode>>,
    kind: StencilKind,
    muted_errors: bool,
    /// The script's text, which the bytecode's functions refer to for `toString` (patch Q81) and
    /// debuggers are told about. A stencil decoded without it gets functions without source.
    source: Option<ScriptSource>,
    /// The compiler's switches the code was compiled with, for compiling it again from the source;
    /// unknown for a decoded stencil, which has its bytecode.
    switches: Option<CompileSwitches>,
}

struct LiveCode {
    rt: *mut q::JSRuntime,
    /// The realm the code was compiled in, which the code keeps alive.
    realm: *mut q::JSContext,
    /// A counted `JS_TAG_FUNCTION_BYTECODE`, or a counted `JS_TAG_MODULE` that is off its realm's
    /// list of modules until an instantiation takes it (patch Q89).
    code: q::JSValue,
    /// Whether an instantiation was given the code; later ones read the bytecode.
    instantiated: bool,
    /// Whether the runtime's thread has the stencil in `SETTLE`, with a reference, to give the code
    /// up: one entry at most.
    handed_over: bool,
}

/// The stencils with live code, as (runtime, stencil) addresses, so that destroying a runtime frees
/// their code first. A stencil leaves it, under its lock, before its code goes or it is freed.
static LIVE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
/// Stencils with live code released on another thread than their runtime's, as (runtime, stencil)
/// addresses, which that thread frees (`tidy_stencils`). Only pushed while `LIVE` is locked.
static ORPHANS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
/// Stencils whose live code another thread or runtime handed to the thread of the code's runtime
/// (`Stencil::hand_over`), as (runtime, stencil) addresses, each with a reference: that thread
/// gives the code up (`tidy_stencils`). Only pushed while `LIVE` is locked.
static SETTLE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
/// The entries of `ORPHANS` and `SETTLE`, so that `tidy_stencils` only loads it when there are
/// none.
static PENDING: AtomicUsize = AtomicUsize::new(0);

impl Stencil {
    fn new(
        bytecode: Option<Bytecode>,
        kind: StencilKind,
        muted_errors: bool,
        source: Option<ScriptSource>,
        switches: Option<CompileSwitches>,
    ) -> Stencil {
        Stencil {
            refs: AtomicUsize::new(1),
            bytecode: bytecode.map_or_else(OnceLock::new, OnceLock::from),
            live: Mutex::new(None),
            kind,
            muted_errors,
            source,
            switches,
        }
    }

    fn lock_live(&self) -> std::sync::MutexGuard<'_, Option<LiveCode>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The live code, counted, for the first instantiation in the realm it was compiled in.
    ///
    /// # Safety
    /// `cx` is the calling thread's runtime.
    unsafe fn take_live_code(&self, cx: &Cx) -> Option<q::JSValue> {
        let mut live = self.lock_live();
        let l = live
            .as_mut()
            .filter(|l| l.rt == cx.rt && l.realm == cx.qctx() && !l.instantiated)?;
        l.instantiated = true;
        if l.code.tag() == q::JS_TAG_MODULE {
            q::JS_AttachModule(l.realm, l.code.ptr() as *mut q::JSModuleDef);
        }
        Some(q::JS_DupValueRT(l.rt, l.code))
    }

    /// Frees the live code unless `keep` says otherwise. Returns whether it did.
    ///
    /// # Safety
    /// On the thread of the live code's runtime, if `keep` returns false.
    unsafe fn drop_live_code_unless(&self, keep: impl FnOnce(&LiveCode) -> bool) -> bool {
        let dropped = {
            let mut registry = LIVE.lock().unwrap_or_else(|e| e.into_inner());
            let mut live = self.lock_live();
            if live.as_ref().is_none_or(keep) {
                return false;
            }
            registry.retain(|&(_, s)| s != self as *const Stencil as usize);
            live.take()
        };
        if let Some(l) = dropped {
            free_live(l);
        }
        true
    }

    /// Gives up the live code once the stencil has its bytecode, however it got it: the code is
    /// only kept to write the bytecode from, and an instantiation in its realm that did not take it
    /// yet reads the bytecode instead. On the code's runtime's thread (`here`, the calling thread's
    /// runtime, or null) at once, elsewhere through `hand_over`.
    ///
    /// # Safety
    /// `here` is the calling thread's runtime or null, and the stencil is used through a
    /// reference the caller holds.
    unsafe fn settle(&self, here: *mut q::JSRuntime) {
        if self.bytecode.get().is_some() && self.hand_over(here) {
            self.drop_live_code_unless(|l| l.rt != here);
        }
    }

    /// Hands live code of another runtime than `here` to the thread of that runtime, with a
    /// reference to the stencil, one at most, which that thread gives the code up with at its next
    /// tidy point, after it wrote the bytecode from the code if the stencil has none
    /// (`tidy_stencils`); a runtime destroyed first frees the code, and an encoding then compiles
    /// the source again. Returns whether the stencil has live code of `here`.
    ///
    /// # Safety
    /// The stencil is used through a reference the caller holds.
    unsafe fn hand_over(&self, here: *mut q::JSRuntime) -> bool {
        let _registry = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        let mut live = self.lock_live();
        let Some(l) = live.as_mut() else {
            return false;
        };
        if l.rt == here {
            return true;
        }
        if !l.handed_over {
            l.handed_over = true;
            let stencil = self as *const Stencil;
            StencilAddRef(stencil as *mut root::JS::Stencil);
            PENDING.fetch_add(1, Ordering::Release);
            SETTLE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((l.rt as usize, stencil as usize));
        }
        false
    }

    /// Whether the live code is `code`.
    fn has_live_code(&self, code: q::JSValue) -> bool {
        self.lock_live()
            .as_ref()
            .is_some_and(|l| l.code.ptr() == code.ptr())
    }

    /// Gives up the live code when a script of `cx`'s runtime starts to collect delazifications:
    /// the collection's record keeps the stencil, so the stencil must not keep code that keeps the
    /// record's realm alive, nor, through code of another runtime (`hand_over`), a realm whose
    /// script can collect into a stencil with code of this one in turn. If the live code is what
    /// the record was made for (`own`, patch Q93), the bytecode is written from it when the
    /// collection ends; other code, which an instantiation for a debugger or in another runtime did
    /// not take, it is written from first, if that works (`write_quietly`). Freeing that code can
    /// run a release hook of the embedder's, which can end the collection.
    ///
    /// # Safety
    /// `cx` is the calling thread's runtime. With `own`, the live code is the code that the record
    /// of a script or module of it was made for; the caller keeps that script or module alive, and
    /// with it the record, but not necessarily that code (the script can be a function of it),
    /// which the drop can then free.
    unsafe fn give_up_live_code(&self, cx: &Cx, own: bool) {
        if own {
            self.drop_live_code_unless(|_| false);
            return;
        }
        self.write_live_code(cx);
        if self.hand_over(cx.rt) {
            self.drop_live_code_unless(|l| l.rt != cx.rt);
        }
    }

    /// Writes the bytecode from `code`, given up when its collection started, which ends: an
    /// encoding usually follows, which can then be made on any thread. If the write does not work
    /// (`write_quietly`), the encoding compiles the source again.
    ///
    /// # Safety
    /// `code` is a live script of the calling thread's runtime.
    unsafe fn write_given_up_code(&self, code: q::JSValue) {
        let Some(cx) = super::try_current() else {
            return;
        };
        if self.bytecode.get().is_some() || self.lock_live().is_some() {
            return;
        }
        if let Some(bytecode) = write_quietly(cx, code) {
            let _ = self.bytecode.set(Bytecode::Owned(bytecode));
        }
    }

    /// Writes the bytecode from the live code of `cx`'s runtime, if the stencil has the one but
    /// not the other and the write works (`write_quietly`).
    ///
    /// # Safety
    /// `cx` is the calling thread's runtime.
    unsafe fn write_live_code(&self, cx: &Cx) {
        if self.bytecode.get().is_some() {
            return;
        }
        let code = {
            let live = self.lock_live();
            match live.as_ref().filter(|l| l.rt == cx.rt) {
                Some(l) => q::JS_DupValueRT(l.rt, l.code),
                None => return,
            }
        };
        let written = write_quietly(cx, code);
        q::JS_FreeValueRT(cx.rt, code);
        if let Some(written) = written {
            let _ = self.bytecode.set(Bytecode::Owned(written));
        }
    }

    /// The bytecode: written from the live code on its runtime's thread (`cx`), or else compiled
    /// again from the source in a runtime of its own, with the switches of the first compilation,
    /// within the native stack limit of `cx` or, without a runtime, within `stack_quota` of the
    /// thread's stack (a frontend context's, `StackLimit::ThreadQuota`). Live code that an
    /// instantiation took is then given up (`settle`).
    ///
    /// # Safety
    /// `cx` is the calling thread's runtime, if any. The stencil is used through a reference of
    /// the embedder's, as `Bytecode::bytes` requires.
    unsafe fn bytecode(
        &self,
        cx: Option<&Cx>,
        stack_quota: usize,
    ) -> Result<&[u8], (root::JSExnType, String)> {
        if let Some(cx) = cx {
            self.write_live_code(cx);
        }
        let bytecode = match self.bytecode.get() {
            Some(bytecode) => bytecode,
            None => {
                let source = self.source.as_ref().ok_or((
                    root::JSExnType::JSEXN_INTERNALERR,
                    "stencil without bytecode or source".to_owned(),
                ))?;
                let stack = cx.map_or(StackLimit::ThreadQuota(stack_quota), |cx| {
                    StackLimit::Within(cx.rt)
                });
                // Only decoded stencils have no switches, and they have their bytecode.
                debug_assert!(self.switches.is_some());
                let switches = self.switches.unwrap_or_else(CompileSwitches::current);
                let compiled = compile(stack, switches, &source.url, &source.buffer, self.kind)?;
                self.bytecode.get_or_init(|| Bytecode::Owned(compiled))
            }
        };
        self.settle(cx.map_or(ptr::null_mut(), |cx| cx.rt));
        Ok(bytecode.bytes())
    }
}

enum Bytecode {
    Owned(Box<[u8]>),
    /// The `len` bytes at `data` of an encoding that the embedder keeps alive and unchanged while
    /// it holds a reference to the stencil (`decode_stencil_borrowing`), and a copy of them, made
    /// when a collection of delazifications takes a reference of its own (`own`).
    Borrowed {
        data: *const u8,
        len: usize,
        copy: OnceLock<Box<[u8]>>,
    },
}

impl Bytecode {
    /// # Safety
    /// For borrowed bytes without a copy, the stencil is used through a reference that the
    /// embedder that decoded it holds, so that its buffer is alive and unchanged.
    unsafe fn bytes(&self) -> &[u8] {
        match self {
            Bytecode::Owned(bytes) => bytes,
            Bytecode::Borrowed { data, len, copy } => match copy.get() {
                Some(copy) => copy,
                None => std::slice::from_raw_parts(*data, *len),
            },
        }
    }

    /// Copies borrowed bytes, which a reference to the stencil that the embedder does not hold
    /// reads from then on.
    ///
    /// # Safety
    /// As `bytes`.
    unsafe fn own(&self) {
        if let Bytecode::Borrowed { copy, .. } = self {
            copy.get_or_init(|| self.bytes().into());
        }
    }
}

/// # Safety
/// On the thread of `live`'s runtime.
unsafe fn free_live(live: LiveCode) {
    debug_assert!(
        super::try_current().is_some_and(|cx| cx.rt == live.rt),
        "live code freed off its runtime's thread"
    );
    q::JS_FreeValueRT(live.rt, live.code);
}

/// Frees the live code of the stencils of the runtime `rt` and the stencils it orphaned, and
/// releases those handed to it, before it is destroyed. No bytecode is written from that code: an
/// encoding compiles the source again.
///
/// # Safety
/// On `rt`'s thread, while `rt` is alive.
pub(crate) unsafe fn detach_live_stencils(rt: *mut q::JSRuntime) {
    let mut detached = Vec::new();
    let (orphans, settled) = {
        let mut registry = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        registry.retain(|&(r, s)| {
            if r != rt as usize {
                return true;
            }
            detached.extend((*(s as *const Stencil)).lock_live().take());
            false
        });
        (take_for(&ORPHANS, rt), take_for(&SETTLE, rt))
    };
    for live in detached {
        free_live(live);
    }
    free_orphan_stencils(orphans);
    for stencil in settled {
        StencilRelease(stencil as *mut root::JS::Stencil);
    }
}

/// Takes the stencils of `rt` out of `list` (`ORPHANS` or `SETTLE`).
fn take_for(list: &Mutex<Vec<(usize, usize)>>, rt: *mut q::JSRuntime) -> Vec<*mut Stencil> {
    let mut list = list.lock().unwrap_or_else(|e| e.into_inner());
    let mut taken = Vec::new();
    list.retain(|&(r, s)| {
        if r != rt as usize {
            return true;
        }
        taken.push(s as *mut Stencil);
        false
    });
    PENDING.fetch_sub(taken.len(), Ordering::Relaxed);
    taken
}

/// # Safety
/// On the thread of the runtime the stencils were orphaned to (`take_for`), while it is alive.
unsafe fn free_orphan_stencils(orphans: Vec<*mut Stencil>) {
    for stencil in orphans {
        if let Some(live) = (*stencil).lock_live().take() {
            free_live(live);
        }
        drop(Box::from_raw(stencil));
    }
}

/// Frees the stencils of `rt` that other threads released, and gives up the live code that other
/// threads or runtimes handed to it (`Stencil::hand_over`), after writing the bytecode from it if
/// the stencil has none and the write works. Called where `rt`'s thread always comes by: when the
/// whole autorelease pool is drained, which Servo does after each task, at every full GC through
/// the JSAPI (`runtime::full_gc`) and `JS_MaybeGC`, and at each compilation to a stencil with a
/// context; destroying `rt` frees what is left without the write (`detach_live_stencils`). Costs
/// one atomic load when no thread left anything.
///
/// # Safety
/// On `rt`'s thread, while `rt` is alive, outside a GC.
pub(crate) unsafe fn tidy_stencils(rt: *mut q::JSRuntime) {
    if PENDING.load(Ordering::Acquire) == 0 {
        return;
    }
    let (orphans, settled) = {
        let _registry = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        (take_for(&ORPHANS, rt), take_for(&SETTLE, rt))
    };
    free_orphan_stencils(orphans);
    for stencil in settled {
        if let Some(cx) = super::try_current() {
            (*stencil).write_live_code(cx);
        }
        (*stencil).drop_live_code_unless(|l| l.rt != rt);
        StencilRelease(stencil as *mut root::JS::Stencil);
    }
}

/// The references to `stencil` that wait in `SETTLE`, at most one, for tests.
pub(crate) fn stencil_hand_overs(stencil: *mut root::JS::Stencil) -> usize {
    SETTLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|&&(_, s)| s == stencil as usize)
        .count()
}

/// Frees the live code of a stencil whose last reference goes. Returns false if it was released on
/// another thread than its runtime's, which now frees it.
///
/// # Safety
/// `stencil` is alive and no reference to it is left.
unsafe fn release_live(stencil: *mut Stencil) -> bool {
    let mut registry = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut live = (*stencil).lock_live();
    let Some(rt) = live.as_ref().map(|l| l.rt) else {
        return true;
    };
    registry.retain(|&(_, s)| s != stencil as usize);
    if super::try_current().is_some_and(|cx| cx.rt == rt) {
        let taken = live.take();
        drop(live);
        drop(registry);
        if let Some(taken) = taken {
            free_live(taken);
        }
        true
    } else {
        PENDING.fetch_add(1, Ordering::Release);
        ORPHANS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((rt as usize, stencil as usize));
        false
    }
}

#[cfg_attr(not(qjs_debugger), allow(dead_code))]
struct ScriptSource {
    url: CString,
    lineno: u32,
    /// What QuickJS parsed: the text after `lineno - 1` newlines, with a NUL at the end
    /// (`source_buffer`).
    buffer: Box<[u8]>,
    introduction_type: Option<&'static CStr>,
}

impl ScriptSource {
    fn text(&self) -> &[u8] {
        &self.buffer[self.lineno.saturating_sub(1) as usize..self.buffer.len() - 1]
    }

    /// Gives the functions of `code`, as read from the stencil's bytecode, the text; false with
    /// an exception pending if that fails.
    ///
    /// # Safety
    /// `ctx` is a realm of the calling thread's runtime, and `code` a script or module it read.
    unsafe fn attach(&self, ctx: *mut q::JSContext, code: q::JSValue) -> bool {
        q::JS_SetScriptSourceText(
            ctx,
            code,
            self.buffer.as_ptr() as *const c_char,
            self.buffer.len() - 1,
        ) == 0
    }
}

/// What SpiderMonkey keeps on the `ScriptSourceObject` of a script or module while delazifications
/// are collected for it: the stencil it was instantiated from (one reference). QuickJS has no lazy
/// compilation, so nothing is added to the stencil. It is the embedder data of the
/// [[ScriptOrModule]] record of the code (patch Q59), the shim's only use of that data, and so
/// goes away with the script if no Finish or Abort ends the collection first.
struct Delazifications {
    stencil: *mut root::JS::Stencil,
    /// Whether the code the record was made for (patch Q93) is the code the stencil was compiled
    /// to, which the stencil gave up for the collection and writes its bytecode from when it ends,
    /// whatever function or handle of the record starts or ends it.
    own_code: bool,
}

/// What a `JS::FrontendContext*` points to.
struct FrontendContext {
    /// The stack a compilation may use, from `SetNativeStackQuota`, measured from the base of the
    /// calling thread's stack as SpiderMonkey measures it (from where the compilation starts where
    /// the base is unknown). If 0, QuickJS's default, 1 MiB from where the compilation starts, but
    /// no more than nine tenths of the thread's stack where the shim knows it; where it does not
    /// (see `thread_stack`), a thread with less stack than that needs a quota.
    stack_quota: usize,
    /// The compiler's switches of the runtime of the thread that created it, or a new runtime's if
    /// that thread had none.
    switches: CompileSwitches,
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
    Box::into_raw(Box::new(FrontendContext {
        stack_quota: 0,
        switches: CompileSwitches::current(),
        failed: None,
    })) as *mut root::JS::FrontendContext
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
///
/// # Safety
/// As in SpiderMonkey: `fc`, `options`, `srcBuf` and `out_stencil` are valid, and `fc` is used
/// by one thread at a time.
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
    );
    *out_stencil = root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    };
}

/// Compiles UTF-8 source (UTF-16 source re-encoded) in the frontend context's runtime.
///
/// # Safety
/// `fc` and `options` are valid, and `units` points to `len` bytes.
unsafe fn compile_utf8_to_stencil(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    units: *const u8,
    len: usize,
    kind: StencilKind,
) -> *mut root::JS::Stencil {
    let fc = &mut *(fc as *mut FrontendContext);
    let options = self::options(options);
    let source = source_buffer(options.base.lineno, units, len);
    fc.failed = None;
    match compile(
        StackLimit::ThreadQuota(fc.stack_quota),
        fc.switches,
        &options.filename,
        &source,
        kind,
    ) {
        Ok(bytecode) => Box::into_raw(Box::new(Stencil::new(
            Some(Bytecode::Owned(bytecode)),
            kind,
            options.base._base.mutedErrors_,
            Some(script_source(options, source)),
            Some(fc.switches),
        ))) as *mut root::JS::Stencil,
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

/// # Safety
/// `options`' introduction type, if any, is a static string, as SpiderMonkey's are.
unsafe fn script_source(options: &CompileOptions, buffer: Vec<u8>) -> ScriptSource {
    ScriptSource {
        url: options.filename.clone(),
        lineno: options.base.lineno,
        buffer: buffer.into_boxed_slice(),
        // Introduction types are static strings.
        introduction_type: (!options.base._base.introductionType.is_null())
            .then(|| CStr::from_ptr(options.base._base.introductionType)),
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

/// # Safety
/// As `CompileGlobalScriptToStencil_C`.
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
    );
    root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    }
}

/// # Safety
/// As `CompileGlobalScriptToStencil_C`.
pub(crate) unsafe fn CompileModuleScriptToStencil3(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<u16>,
) -> root::already_AddRefed<root::JS::Stencil> {
    let text = super::eval::utf16_source(srcBuf);
    let stencil =
        compile_utf8_to_stencil(fc, options, text.as_ptr(), text.len(), StencilKind::Module);
    root::already_AddRefed {
        _phantom_0: std::marker::PhantomData,
        mRawPtr: stencil,
    }
}

/// Compilation with a context. A script or module is compiled in `cx`'s runtime and realm, unless
/// there is no realm, a debugger is active or an exception is pending (`compile_live`). Anything
/// else is compiled in a runtime of its own, with `cx`'s compiler switches, as with a frontend
/// context created on `cx`'s thread without a quota (`FrontendContext::stack_quota`), not within
/// `cx`'s quota, and a failure is thrown in `cx` at once, as the caller has no later step at which
/// to convert the errors of a frontend context: `ConvertFrontendErrorsToRuntimeErrors` compiles the
/// source again in `cx`, which throws the same error at the same position, unless it compiles with
/// other switches, as while a debugger is active there: of two errors that only compiling finds,
/// another one can then be thrown (patch Q85).
///
/// # Safety
/// `cx` is the calling thread's context, `options` valid, and `units` points to `len` bytes.
unsafe fn compile_with_context(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    units: *const u8,
    len: usize,
    kind: StencilKind,
) -> root::already_AddRefed<root::JS::Stencil> {
    if let Some(stencil) = compile_live(cx, options, units, len, kind) {
        return root::already_AddRefed {
            _phantom_0: std::marker::PhantomData,
            mRawPtr: stencil,
        };
    }
    let fc = NewFrontendContext();
    let stencil = compile_utf8_to_stencil(fc, options, units, len, kind);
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
///
/// # Safety
/// `cx` is the calling thread's context, and `options` and `srcBuf` are valid.
unsafe fn compile_utf16_with_context(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    srcBuf: *mut root::JS::SourceText<u16>,
    kind: StencilKind,
) -> root::already_AddRefed<root::JS::Stencil> {
    let text = super::eval::utf16_source(srcBuf);
    compile_with_context(cx, options, text.as_ptr(), text.len(), kind)
}

/// Compiles a classic script or module in `cx`'s current realm, for a stencil that keeps the code
/// and the compiler switches, read before it is compiled; a null stencil with the error pending if
/// compiling fails. `None` outside a realm; while a debugger is active, whose instantiations compile
/// the script again; while QuickJS's own test finds one (a breakpoint or hook left after the last
/// debuggee went), with which it would compile without the switches; and while an exception is
/// pending, which QuickJS's parser can replace with an error it throws while it looks ahead.
///
/// # Safety
/// As `compile_with_context`.
unsafe fn compile_live(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    units: *const u8,
    len: usize,
    kind: StencilKind,
) -> Option<*mut root::JS::Stencil> {
    let cx = Cx::from_raw(cx);
    tidy_stencils(cx.rt);
    if cx.current_realm().is_null()
        || cx.debugger.is_active()
        || q::JS_IsDebuggerActive(cx.rt) != 0
        || q::JS_HasException(cx.qctx()) != 0
    {
        return None;
    }
    let options = self::options(options);
    let source = source_buffer(options.base.lineno, units, len);
    let switches = CompileSwitches::of(cx.rt);
    let code = eval(cx, options, &source, compile_flags(kind));
    if q::JS_IsException(code) != 0 {
        return Some(ptr::null_mut());
    }
    if kind == StencilKind::Module {
        // A module that no instantiation takes goes with the stencil, as bytecode would.
        q::JS_DetachModule(cx.qctx(), code.ptr() as *mut q::JSModuleDef);
    }
    let stencil = Box::into_raw(Box::new(Stencil::new(
        None,
        kind,
        options.base._base.mutedErrors_,
        Some(script_source(options, source)),
        Some(switches),
    )));
    *(*stencil).lock_live() = Some(LiveCode {
        rt: cx.rt,
        realm: cx.qctx(),
        code,
        instantiated: false,
        handed_over: false,
    });
    LIVE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((cx.rt as usize, stencil as usize));
    Some(stencil as *mut root::JS::Stencil)
}

/// The native stack that a compilation in a runtime of its own may use.
#[derive(Clone, Copy)]
enum StackLimit {
    /// A frontend context's quota, measured from the base of the calling thread's stack as
    /// SpiderMonkey measures it (from where the compilation starts where the base is unknown);
    /// if 0, QuickJS's default, but no more than `ThreadStackQuotaForSize` of the thread's stack
    /// where the stack is known.
    ThreadQuota(usize),
    /// The limit of this runtime of the calling thread, so what is left of its stack, but as for
    /// `ThreadQuota(0)` no more than `ThreadStackQuotaForSize` of the thread's stack where it is
    /// known: a runtime without a quota has QuickJS's default, which is not bound by the stack.
    Within(*mut q::JSRuntime),
}

/// The highest address of the calling thread's stack, where it starts, and its size, if known.
fn thread_stack() -> Option<(usize, usize)> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 {
            return None;
        }
        let (mut low, mut size) = (ptr::null_mut(), 0);
        let found = libc::pthread_attr_getstack(&attr, &mut low, &mut size) == 0;
        libc::pthread_attr_destroy(&mut attr);
        found.then(|| (low as usize + size, size))
    }
    #[cfg(target_vendor = "apple")]
    unsafe {
        let thread = libc::pthread_self();
        Some((
            libc::pthread_get_stackaddr_np(thread) as usize,
            libc::pthread_get_stacksize_np(thread),
        ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    None
}

/// Gives `rt`, a runtime of the calling thread, the native stack limit `stack` asks for (patch
/// Q94 for an address).
///
/// # Safety
/// `rt`, and a runtime in `stack`, are runtimes of the calling thread.
unsafe fn set_stack_limit(rt: *mut q::JSRuntime, stack: StackLimit) {
    let lowest = || {
        thread_stack().map_or(0, |(base, size)| {
            base.saturating_sub(ThreadStackQuotaForSize(size))
        })
    };
    match stack {
        StackLimit::ThreadQuota(0) => {
            q::JS_SetStackLimit(rt, q::JS_GetStackLimit(rt).max(lowest()))
        }
        StackLimit::ThreadQuota(quota) => match thread_stack() {
            Some((base, _)) => q::JS_SetStackLimit(rt, base.saturating_sub(quota)),
            None => q::JS_SetMaxStackSize(rt, quota),
        },
        StackLimit::Within(caller) => {
            q::JS_SetStackLimit(rt, q::JS_GetStackLimit(caller).max(lowest()))
        }
    }
}

/// Compiles `source` in a runtime of its own, on the calling thread, to the bytecode of a global
/// script or module, or to the type and message of the error compiling threw ("stack overflow"
/// beyond `stack`). The runtime takes `switches`, those of the runtime the code is compiled for.
///
/// # Safety
/// `source` ends with a NUL (`source_buffer`), and a runtime in `stack` is the calling thread's.
unsafe fn compile(
    stack: StackLimit,
    switches: CompileSwitches,
    filename: &CStr,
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
    switches.apply(rt);
    let ctx = q::JS_NewContext(rt);
    let result = if ctx.is_null() {
        Err(out_of_memory())
    } else {
        // The quota is the compilation's, not the context's.
        set_stack_limit(rt, stack);
        let fun = q::JS_Eval(
            ctx,
            source.as_ptr() as *const c_char,
            source.len() - 1,
            filename.as_ptr(),
            compile_flags(kind),
        );
        let result = if q::JS_IsException(fun) != 0 {
            Err(take_exception(ctx))
        } else {
            let bytecode = write_bytecode(ctx, fun).ok_or_else(|| take_exception(ctx));
            q::JS_FreeValue(ctx, fun);
            bytecode
        };
        q::JS_FreeContext(ctx);
        result
    };
    q::JS_FreeRuntime(rt);
    result
}

/// The bytecode of `code`, whose functions keep their source ranges but not the script's text,
/// which the stencil keeps (patch Q81), or `None` with the failure's exception pending.
///
/// # Safety
/// `ctx` is a realm of the calling thread's runtime, and `code` a live script or module of it.
unsafe fn write_bytecode(ctx: *mut q::JSContext, code: q::JSValue) -> Option<Box<[u8]>> {
    let mut len = 0;
    let buf = q::JS_WriteObject(
        ctx,
        &mut len,
        code,
        (q::JS_WRITE_OBJ_BYTECODE | q::JS_WRITE_OBJ_NO_SOURCE_TEXT) as i32,
    );
    if buf.is_null() {
        return None;
    }
    let bytecode = std::slice::from_raw_parts(buf, len).into();
    q::js_free(ctx, buf as *mut c_void);
    Some(bytecode)
}

/// The bytecode of `code`, live code of `cx`'s runtime, for the calls that write it on the
/// embedder's behalf, which run no script and leave the pending exception as they found it: none
/// while an exception is pending, which a failed write would replace, and none if the write
/// fails, as near the stack's limit or the runtime's memory limit, whose exception is freed
/// unread, so that no getter of the error runs. A write is whole or fails (patch Q90); one that
/// left an exception counts as failed all the same. The bytecode is then compiled again from the
/// source when it is needed.
///
/// # Safety
/// `cx` is the calling thread's runtime, and `code` a live script or module of it.
unsafe fn write_quietly(cx: &Cx, code: q::JSValue) -> Option<Box<[u8]>> {
    if q::JS_HasException(cx.qctx()) != 0 {
        return None;
    }
    let bytecode = write_bytecode(cx.qctx(), code);
    if bytecode.is_none() || q::JS_HasException(cx.qctx()) != 0 {
        q::JS_FreeValueRT(cx.rt, q::JS_GetException(cx.qctx()));
        return None;
    }
    bytecode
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
/// - the bytecode that `JS_WriteObject` wrote, whose functions have source ranges but not the
///   script's text (u32 length, then its bytes);
/// - with `FLAG_SOURCE`, the script: its line number (u32), its URL (u32 length, then its bytes)
///   and its text (u32 length, then its bytes); with `FLAG_TEXT_OMITTED` only the length, which
///   the text that the decoder is given must have (`mozjs::quickjs::decode_stencil_with_source`).
///
/// QuickJS's bytecode reader checks its bytecode version, but neither opcodes, operands nor jump
/// targets, so the build id is what ties the bytecode to this build. Unlike SpiderMonkey's, the
/// encoding has no hash of its content: bytes that were changed after encoding are not detected
/// and can crash the process when instantiated.
const MAGIC: [u8; 4] = *b"QJSs";
const FORMAT_VERSION: u16 = 2;
/// Errors are muted, as for a cross-origin script: SpiderMonkey keeps the flag with the source in
/// the encoded stencil, not in the decode options.
const FLAG_MUTED_ERRORS: u8 = 1 << 0;
const FLAG_SOURCE: u8 = 1 << 1;
const FLAG_TEXT_OMITTED: u8 = 1 << 2;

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

/// Appends a length, or fails if it is too long for the format.
fn push_len(out: &mut Vec<u8>, len: usize) -> Result<(), root::JS::TranscodeResult> {
    let len = u32::try_from(len).map_err(|_| root::JS::TranscodeResult::Failure)?;
    out.extend_from_slice(&len.to_le_bytes());
    Ok(())
}

/// Appends `bytes` with their length, or fails if they are too long for the format.
fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), root::JS::TranscodeResult> {
    push_len(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

/// Encodes `stencil`, with the script's text unless `omit_text`; `Throw` without a build id. `cx`
/// is the calling thread's runtime, which writes the bytecode of its live code. `Failure` if the
/// stencil has to be compiled again and that fails, as beyond the stack limit (`Stencil::bytecode`).
///
/// # Safety
/// As `Stencil::bytecode`.
unsafe fn encode(
    stencil: &Stencil,
    cx: Option<&Cx>,
    stack_quota: usize,
    omit_text: bool,
) -> Result<Box<[u8]>, root::JS::TranscodeResult> {
    let build_id = transcoding_build_id().ok_or(root::JS::TranscodeResult::Throw)?;
    let bytecode = stencil
        .bytecode(cx, stack_quota)
        .map_err(|_| root::JS::TranscodeResult::Failure)?;
    let source = stencil.source.as_ref();
    let mut flags = 0;
    if stencil.muted_errors {
        flags |= FLAG_MUTED_ERRORS;
    }
    if source.is_some() {
        flags |= FLAG_SOURCE;
        if omit_text {
            flags |= FLAG_TEXT_OMITTED;
        }
    }
    let mut out = Vec::with_capacity(32 + build_id.len() + bytecode.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.push(match stencil.kind {
        StencilKind::GlobalScript => 0,
        StencilKind::Module => 1,
    });
    out.push(flags);
    push_bytes(&mut out, &build_id)?;
    push_bytes(&mut out, bytecode)?;
    if let Some(source) = source {
        out.extend_from_slice(&source.lineno.to_le_bytes());
        push_bytes(&mut out, source.url.to_bytes())?;
        if omit_text {
            push_len(&mut out, source.text().len())?;
        } else {
            push_bytes(&mut out, source.text())?;
        }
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

/// Decodes what `encode` wrote, copying its bytecode unless `borrow`. `introduction_type` is the
/// decode options'. `text` is the script's text for an encoding without it; given for one with it,
/// it must have the length of the encoded text, which is used.
///
/// # Safety
/// `introduction_type` is null or a static string. With `borrow`, `bytes` stays alive and
/// unchanged while the caller holds a reference to the stencil.
unsafe fn decode(
    bytes: &[u8],
    introduction_type: *const c_char,
    text: Option<&[u8]>,
    borrow: bool,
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
    if flags & !(FLAG_MUTED_ERRORS | FLAG_SOURCE | FLAG_TEXT_OMITTED) != 0 {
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
        let text = if flags & FLAG_TEXT_OMITTED != 0 {
            let len = reader.u32().ok_or(Failure_BadDecode)?;
            text.filter(|text| text.len() == len as usize)
                .ok_or(Failure_BadDecode)?
        } else {
            let encoded = reader.bytes().ok_or(Failure_BadDecode)?;
            if text.is_some_and(|text| text.len() != encoded.len()) {
                return Err(Failure_BadDecode);
            }
            encoded
        };
        Some(ScriptSource {
            url: CString::new(url).map_err(|_| Failure_BadDecode)?,
            lineno,
            buffer: source_buffer(lineno, text.as_ptr(), text.len()).into_boxed_slice(),
            // Introduction types are static strings.
            introduction_type: (!introduction_type.is_null())
                .then(|| CStr::from_ptr(introduction_type)),
        })
    } else {
        None
    };
    if !reader.0.is_empty() {
        return Err(Failure_BadDecode);
    }
    let bytecode = if borrow {
        Bytecode::Borrowed {
            data: bytecode.as_ptr(),
            len: bytecode.len(),
            copy: OnceLock::new(),
        }
    } else {
        Bytecode::Owned(bytecode.into())
    };
    Ok(Stencil::new(
        Some(bytecode),
        kind,
        flags & FLAG_MUTED_ERRORS != 0,
        source,
        None,
    ))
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

/// Decodes `len` bytes at `data` into `*out_stencil`, which is null on failure. `text` is the
/// script's text for an encoding without it. With `borrow`, the stencil reads its bytecode from
/// `data`.
///
/// # Safety
/// `data` points to `len` bytes, `introduction_type` is null or a static string, and
/// `out_stencil` is null or valid for a write. With `borrow`, the bytes stay alive and unchanged
/// until every reference to the stencil that the caller holds or handed out is released, also on
/// other threads: this one and any added with `StencilAddRef`.
pub(crate) unsafe fn decode_into(
    data: *const u8,
    len: usize,
    introduction_type: *const c_char,
    text: Option<&[u8]>,
    borrow: bool,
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
    match decode(bytes, introduction_type, text, borrow) {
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
///
/// # Safety
/// As `encode_stencil`.
pub(crate) unsafe fn EncodeStencil_C(
    cx: *mut root::JSContext,
    stencil: *mut root::JS::Stencil,
    out_data: *mut *mut u8,
    out_len: *mut usize,
) -> root::JS::TranscodeResult {
    encode_stencil(cx, stencil, false, out_data, out_len)
}

/// `EncodeStencil_C`, without the script's text if `omit_text`. A stencil that is compiled again
/// gets the stack limit of `cx`'s runtime, which its quota sets (`JS_SetNativeStackQuota`), or with
/// a null `cx` that of a frontend context without a quota (`FrontendContext::stack_quota`); either
/// is bounded by nine tenths of the thread's stack where the shim knows it, also when the runtime's
/// quota reaches further, which its direct compilations keep.
///
/// # Safety
/// `cx` is the calling thread's context or null, `stencil` a reference the caller holds, and
/// `out_data` and `out_len` are valid for writes.
pub(crate) unsafe fn encode_stencil(
    cx: *mut root::JSContext,
    stencil: *mut root::JS::Stencil,
    omit_text: bool,
    out_data: *mut *mut u8,
    out_len: *mut usize,
) -> root::JS::TranscodeResult {
    let runtime = (!cx.is_null()).then(|| Cx::from_raw(cx));
    let result = take_encoding(
        encode(&*(stencil as *const Stencil), runtime, 0, omit_text),
        out_data,
        out_len,
    );
    throw_for(cx, result);
    result
}

/// A stencil without bytecode, compiled with a context, is compiled again from its source here,
/// also on its runtime's thread: while it keeps its code or its own script collects into it, and
/// once its code went with its runtime or its script's code was gone when its collection ended.
/// It is compiled within the frontend context's stack quota (`SetNativeStackQuota`), which
/// SpiderMonkey measures from the base of the thread's stack, or without one within QuickJS's
/// default limit bounded by the thread's stack where the shim knows it
/// (`FrontendContext::stack_quota`): `Failure` if that is too little for its nesting. Its bytecode
/// is written on its runtime's thread, if it has none and its code is still there, when the
/// collection of delazifications into it ends, or when it is encoded with a context there or
/// instantiated again.
///
/// # Safety
/// As `encode_stencil`, with a null `cx`, and `fc` is valid.
pub(crate) unsafe fn EncodeStencilOffThread_C(
    fc: *mut root::JS::FrontendContext,
    stencil: *mut root::JS::Stencil,
    out_data: *mut *mut u8,
    out_len: *mut usize,
) -> root::JS::TranscodeResult {
    let stack_quota = (*(fc as *const FrontendContext)).stack_quota;
    take_encoding(
        encode(&*(stencil as *const Stencil), None, stack_quota, false),
        out_data,
        out_len,
    )
}

/// `len` must be the length `EncodeStencil_C` gave with `data`.
pub(crate) unsafe fn FreeTranscodeBuffer(data: *mut u8, len: usize) {
    if !data.is_null() {
        drop(Box::from_raw(ptr::slice_from_raw_parts_mut(data, len)));
    }
}

/// Decodes what `EncodeStencil_C` encoded. The stencil copies the bytes; its URL and muted errors
/// come from them, as in SpiderMonkey, and only the introduction type from `options`.
///
/// # Safety
/// `cx` is the calling thread's context or null, `options` null or valid, `data` points to `len`
/// bytes, and `out_stencil` is valid for a write.
pub(crate) unsafe fn DecodeStencil_C(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    data: *const u8,
    len: usize,
    out_stencil: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let result = decode_into(
        data,
        len,
        compile_introduction_type(options),
        None,
        false,
        out_stencil,
    );
    throw_for(cx, result);
    result
}

/// # Safety
/// As `DecodeStencil_C`.
pub(crate) unsafe fn DecodeStencilOffThread_C(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    data: *const u8,
    len: usize,
    out_stencil: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let _ = fc;
    decode_into(
        data,
        len,
        compile_introduction_type(options),
        None,
        false,
        out_stencil,
    )
}

/// `DecodeStencil_C` given the script's text, for an encoding without it, and reading the bytecode
/// from `data` if `borrow`.
///
/// # Safety
/// As `DecodeStencil_C`, and with `borrow` as `decode_into`.
pub(crate) unsafe fn decode_stencil_with_text(
    cx: *mut root::JSContext,
    options: *const root::JS::ReadOnlyCompileOptions,
    data: *const u8,
    len: usize,
    text: Option<&[u8]>,
    borrow: bool,
    out_stencil: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let result = decode_into(
        data,
        len,
        compile_introduction_type(options),
        text,
        borrow,
        out_stencil,
    );
    throw_for(cx, result);
    result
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
/// encoded. With `borrowBuffer`, the stencil reads its bytecode from the range, as in
/// SpiderMonkey, which stays alive and unchanged until every reference to the stencil that the
/// caller holds or handed out is released, also on other threads. Without it, as with
/// `DecodeStencil_C`, `DecodeStencilOffThread_C` and `mozjs::quickjs::decode_stencil_with_source`,
/// the stencil copies the bytecode.
///
/// # Safety
/// As `decode_range`.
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

/// `DecodeStencil` with a frontend context, which reads `borrowBuffer` the same way.
///
/// # Safety
/// As `decode_range`.
pub(crate) unsafe fn DecodeStencil1(
    fc: *mut root::JS::FrontendContext,
    options: *const root::JS::ReadOnlyDecodeOptions,
    range: *const root::JS::TranscodeRange,
    stencilOut: *mut *mut root::JS::Stencil,
) -> root::JS::TranscodeResult {
    let _ = fc;
    decode_range(options, range, stencilOut)
}

/// # Safety
/// `options` is null or valid, `range` null or a range of readable bytes, and `stencilOut` null or
/// valid for a write. With `borrowBuffer`, as `decode_into` with `borrow`: the range stays alive
/// and unchanged until every reference to the stencil that the caller holds or handed out is
/// released, also on other threads, as SpiderMonkey requires.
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
    let (introduction_type, borrow) = if options.is_null() {
        (ptr::null(), false)
    } else {
        ((*options).introductionType, (*options).borrowBuffer)
    };
    decode_into(
        range.mStart.mPtr as *const u8,
        len,
        introduction_type,
        None,
        borrow,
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
///
/// # Safety
/// `code` is a live script or module of the calling thread's runtime.
unsafe fn take_delazifications(code: q::JSValue) -> Option<*mut root::JS::Stencil> {
    let data = q::JS_GetScriptHostData(code) as *mut Delazifications;
    if data.is_null() {
        return None;
    }
    q::JS_SetScriptHostData(code, ptr::null_mut());
    let data = Box::from_raw(data);
    if data.own_code {
        // The code the record was made for, whichever of its functions, eval code or handles
        // ends the collection.
        let own = q::JS_GetScriptRecordCode(code);
        if own.tag() != q::JS_TAG_UNDEFINED {
            (*(data.stencil as *const Stencil)).write_given_up_code(own);
        }
    }
    Some(data.stencil)
}

/// `JSScriptHostDataFinalizer`: releases the stencil of a script or module freed while collecting.
/// The record can be freed during a GC, so nothing here calls into QuickJS but `StencilRelease`
/// freeing a stencil's live code of this runtime (`JS_FreeValueRT`); in the cycle collector's
/// removal phase that only drops the count, and the next collection frees the code.
///
/// # Safety
/// `data` is a record's `Delazifications`, which this takes, on its runtime's thread.
pub(crate) unsafe extern "C" fn release_delazifications(_rt: *mut q::JSRuntime, data: *mut c_void) {
    let data = Box::from_raw(data as *mut Delazifications);
    StencilRelease(data.stencil);
}

/// # Safety
/// `code` is a live script or module of the calling thread's runtime, which the caller keeps
/// alive for the call, and `stencil` null or a reference the caller holds.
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
        let s = &*(stencil as *const Stencil);
        let cx = super::try_current();
        let own_code = cx.is_some() && s.has_live_code(q::JS_GetScriptRecordCode(code));
        let data = Box::into_raw(Box::new(Delazifications { stencil, own_code }));
        if q::JS_SetScriptHostData(code, data as *mut c_void) < 0 {
            drop(Box::from_raw(data));
            root::JS::CollectDelazificationsResult::NotSupported
        } else {
            StencilAddRef(stencil);
            // The record's reference can outlive the caller's, and with it borrowed bytes.
            if let Some(bytecode) = s.bytecode.get() {
                bytecode.own();
            }
            // This can end the collection (`give_up_live_code`): `data` is not used after it.
            if let Some(cx) = cx {
                s.give_up_live_code(cx, own_code);
            }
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

/// Reads the stencil's script (`module` false) or module from its bytecode, with the text the
/// functions' source ranges refer to. The first instantiation of a script or module compiled in
/// the calling realm takes its code instead.
///
/// # Safety
/// `cx` is the calling thread's runtime, in a realm, and `stencil` a reference the caller holds.
unsafe fn read_code(cx: &Cx, stencil: &Stencil, flags: i32, module: bool) -> q::JSValue {
    if let Some(code) = stencil.take_live_code(cx) {
        // A stencil that already has its bytecode keeps the code no longer.
        stencil.settle(cx.rt);
        return code;
    }
    let bytecode = match stencil.bytecode(Some(cx), 0) {
        Ok(bytecode) => bytecode,
        Err((kind, message)) => {
            let message = CString::new(message.replace('\0', "")).unwrap_or_default();
            throw_error(cx.as_raw(), kind, &message);
            return q::JS_EXCEPTION;
        }
    };
    let code = if module {
        q::JS_ReadModule(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags)
    } else {
        q::JS_ReadScript(cx.qctx(), bytecode.as_ptr(), bytecode.len(), flags)
    };
    if q::JS_IsException(code) != 0 {
        return code;
    }
    if let Some(source) = &stencil.source {
        if !source.attach(cx.qctx(), code) {
            if module {
                // Read, but without its text: it goes, as a module whose read failed (patch Q92).
                q::JS_DetachModule(cx.qctx(), code.ptr() as *mut q::JSModuleDef);
            }
            q::JS_FreeValue(cx.qctx(), code);
            return q::JS_EXCEPTION;
        }
    }
    code
}

/// # Safety
/// As in SpiderMonkey: `cx` is the calling thread's context, in a realm, and `stencil` a
/// reference the caller holds.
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
    let script = read_code(cx, stencil, flags, false);
    if q::JS_IsException(script) != 0 {
        return ptr::null_mut();
    }
    cx.adopt(script).to_qjs().ptr() as *mut root::JSScript
}

/// Instantiates the module of a stencil in the calling realm: the module record QuickJS reads from
/// the stencil's bytecode with its own [[ScriptOrModule]] record (patch Q58), or the first time in
/// the realm it was compiled in the module compiled there, linked later through `JS_LinkModule`
/// (patch Q7). With a debugger, the module is compiled again from its source, as a script is, so
/// that it has SpiderMonkey's statement positions and sourceURL.
///
/// # Safety
/// As `InstantiateGlobalStencil`.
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
    let module = read_code(cx, stencil, flags, true);
    if q::JS_IsException(module) != 0 {
        return ptr::null_mut();
    }
    super::module::new_module_object(cx, module, super::module::ModuleKind::JavaScript)
}

/// Instantiates the script of a stencil while a debugger is active, which is told about it. The
/// parser records statement positions and sourceURL directives for debuggers only while they are
/// active, so the script is compiled again from its source.
///
/// # Safety
/// `cx` is the calling thread's runtime, in a realm, and `stencil` a reference the caller holds.
#[cfg(qjs_debugger)]
unsafe fn instantiate_for_debuggers(cx: &Cx, stencil: &Stencil, flags: i32) -> *mut root::JSScript {
    let Some(source) = &stencil.source else {
        let script = read_code(cx, stencil, flags, false);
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
    // Live code of another runtime goes to that runtime's thread, as for a read.
    stencil.hand_over(cx.rt);
    let buf = &source.buffer;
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
        script = read_code(cx, stencil, flags, false);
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
        source.text(),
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
///
/// # Safety
/// `cx` is the calling thread's runtime, in a realm, and `stencil` a reference the caller holds.
#[cfg(qjs_debugger)]
unsafe fn instantiate_module_for_debuggers(
    cx: &Cx,
    stencil: &Stencil,
    flags: i32,
) -> *mut root::JSObject {
    let Some(source) = &stencil.source else {
        let module = read_code(cx, stencil, flags, true);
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
    // Live code of another runtime goes to that runtime's thread, as for a read.
    stencil.hand_over(cx.rt);
    let buf = &source.buffer;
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
        module = read_code(cx, stencil, flags, true);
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
            source.text(),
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

/// # Safety
/// `stencil` is a reference the caller holds, which this releases. The last one may go on any
/// thread: live code is then freed on its runtime's thread (`release_live`).
pub(crate) unsafe fn StencilRelease(stencil: *mut root::JS::Stencil) {
    let s = stencil as *mut Stencil;
    if (*s).refs.fetch_sub(1, Ordering::Release) == 1 {
        fence(Ordering::Acquire);
        if release_live(s) {
            drop(Box::from_raw(s));
        }
    }
}
