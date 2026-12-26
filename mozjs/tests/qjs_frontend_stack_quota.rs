/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! QuickJS shim: a frontend context's stack quota counts from the base of the thread's stack, as
//! SpiderMonkey counts it (patch Q94). A compilation that starts deep in a small stack gets what is
//! left of the quota and fails with a stack overflow; counted from where it started, the quota
//! went past the end of the stack.

#![cfg(all(
    any(target_arch = "x86_64", target_arch = "aarch64"),
    any(target_os = "linux", target_os = "android", target_vendor = "apple")
))]

use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

use mozjs::conversions::jsstr_to_string;
use mozjs::glue::CompileGlobalScriptToStencil_C;
use mozjs::jsapi::{self, OnNewGlobalHookOption};
use mozjs::jsval::UndefinedValue;
use mozjs::offthread::FrontendContext;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    ConvertFrontendErrorsToRuntimeErrors, JS_ClearPendingException, JS_GetPendingException,
    JS_NewGlobalObject, JS_SetProperty,
};
use mozjs::rust::{
    evaluate_script, transform_str_to_source_text, CompileOptionsWrapper, JSEngine, JSEngineHandle,
    OwningCompileOptionsWrapper, RealmOptions, Runtime, Stencil, SIMPLE_GLOBAL_CLASS,
};

/// The environment variable that gives the test the case to run in a process of its own.
const CASE: &str = "QJS_FRONTEND_STACK_CASE";

/// The stack of the compiling thread.
const STACK: usize = 256 << 10;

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

/// The caller's stack pointer. Not the address of a local, which ASan can move off the stack.
#[inline(always)]
fn stack_pointer() -> usize {
    let sp: usize;
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!("mov {}, rsp", out(reg) sp)
    };
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!("mov {}, sp", out(reg) sp)
    };
    sp
}

/// Calls `f` once the stack has grown below `address`.
#[inline(never)]
fn below<R>(address: usize, f: impl FnOnce() -> R) -> R {
    if stack_pointer() <= address {
        return f();
    }
    let result = below(address, f);
    std::hint::black_box(());
    result
}

/// Compiles nested arrays `depth` deep, as a module or a script, with a frontend context whose
/// quota is for a thread of `STACK`, on such a thread once half of it is used. Returns
/// "compiled", or the error that the failure throws in a runtime of this thread.
fn run_case(case: &str) -> String {
    let (kind, depth) = case.split_once(' ').unwrap();
    let module = kind == "module";
    let depth: usize = depth.parse().unwrap();
    let source = format!(
        "var a = {}1{};{}",
        "[".repeat(depth),
        "]".repeat(depth),
        if module { "\nexport {};" } else { "" }
    );
    let mut runtime = Runtime::new(engine());
    let cx = runtime.cx();
    let options = CompileOptionsWrapper::new(cx, c"https://example.com/deep.js".to_owned(), 1);
    let fc = FrontendContext::new();
    let owning = OwningCompileOptionsWrapper::new_for_fc(&fc, options.ptr);
    let (fc, owning, compiled) = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            fc.set_stack_quota(STACK);
            let start = stack_pointer();
            let compiled = below(start - STACK / 2, || unsafe {
                let mut text = transform_str_to_source_text(&source);
                let stencil = if module {
                    jsapi::CompileModuleScriptToStencil2(*fc, owning.read_only(), &mut text)
                } else {
                    let mut stencil = MaybeUninit::uninit();
                    CompileGlobalScriptToStencil_C(
                        *fc,
                        owning.read_only(),
                        &mut text,
                        stencil.as_mut_ptr(),
                    );
                    stencil.assume_init()
                };
                !Stencil::from_raw(stencil).is_null()
            });
            (fc, owning, compiled)
        })
        .unwrap()
        .join()
        .unwrap();
    if compiled {
        return "compiled".to_owned();
    }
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
        ConvertFrontendErrorsToRuntimeErrors(cx, *fc, owning.read_only());
        rooted!(&in(cx) let mut exception = UndefinedValue());
        assert!(JS_GetPendingException(cx, exception.handle_mut()));
        JS_ClearPendingException(cx);
        assert!(JS_SetProperty(
            cx,
            global.handle(),
            c"e".as_ptr(),
            exception.handle()
        ));
        rooted!(&in(cx) let mut rval = UndefinedValue());
        let options = CompileOptionsWrapper::new(cx, c"check.js".to_owned(), 1);
        evaluate_script(cx, global.handle(), "String(e)", rval.handle_mut(), options).unwrap();
        jsstr_to_string(cx, NonNull::new(rval.get().to_string()).unwrap())
    }
}

/// Compilations of nested arrays, shallow and deep, started deep in a small thread stack: the
/// shallow ones compile, the deep ones fail with a stack overflow. Each runs in a process of its
/// own, as overrunning the stack kills the process.
#[test]
fn compilations_started_deep_in_the_stack_get_what_is_left_of_the_quota() {
    if let Ok(case) = std::env::var(CASE) {
        println!("RESULT {}", run_case(&case));
        return;
    }
    let test = "compilations_started_deep_in_the_stack_get_what_is_left_of_the_quota";
    let cases = ["script 1", "script 5000", "module 1", "module 5000"];
    let results: Vec<String> = cases
        .iter()
        .map(|case| {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([test, "--exact", "--nocapture", "--test-threads=1"])
                .env(CASE, case)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "{case}: {}\n{stdout}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            stdout
                .lines()
                .find_map(|line| Some(line.split_once("RESULT ")?.1))
                .unwrap_or_else(|| panic!("{case}: {stdout}"))
                .to_owned()
        })
        .collect();
    let overflow = "SyntaxError: stack overflow";
    assert_eq!(results, ["compiled", overflow, "compiled", overflow]);
}
