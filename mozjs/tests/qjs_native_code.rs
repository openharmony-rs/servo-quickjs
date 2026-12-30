/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! QuickJS shim: the switch and the counters of native code (patch Q96). With the tier compiled
//! out, as by default, the switch stays off and the counters are 0; compiled in without generated
//! code (`SERVO_QUICKJS_NATIVE=1`) the switch can be turned on and nothing finds native code. What
//! the build has is taken from the variables that servo-quickjs's build.rs reads, as the test is
//! compiled. The pipeline that makes and runs native code is tested by `just test-native`.

use std::ptr;

use mozjs::jsapi::OnNewGlobalHookOption;
use mozjs::jsval::UndefinedValue;
use mozjs::quickjs::{native_code, native_code_stats, set_native_code, NativeCodeStats};
use mozjs::rooted;
use mozjs::rust::wrappers2::JS_NewGlobalObject;
use mozjs::rust::{evaluate_script, CompileOptionsWrapper};
use mozjs::rust::{JSEngine, RealmOptions, Runtime, SIMPLE_GLOBAL_CLASS};

const LOOP: &str =
    "function sum(n) { var s = 0; for (var i = 0; i < n; i++) s = (s + i) | 0; return s; }
sum(100000)";

/// Whether the build compiles the tier in, and with generated code, as servo-quickjs's build.rs
/// decides it: not what the switch under test says.
fn built_with_tier() -> (bool, bool) {
    let generated = option_env!("SERVO_QUICKJS_NATIVE_INCLUDE").is_some();
    let tier = generated
        || option_env!("SERVO_QUICKJS_NATIVE") == Some("1")
        || option_env!("SERVO_QUICKJS_NATIVE_PROFILE") == Some("1");
    (tier, generated)
}

#[test]
fn switch_and_counters() {
    let (compiled_in, generated) = built_with_tier();
    let engine = JSEngine::init().unwrap();
    let mut runtime = Runtime::new(engine.handle());
    let context = runtime.cx();
    unsafe {
        let cx = context.raw_cx();
        let from_env = std::env::var_os("QJS_NATIVE").is_some_and(|v| v == "1");
        assert_eq!(native_code(cx), compiled_in && from_env);
        set_native_code(cx, true);
        assert_eq!(native_code(cx), compiled_in);
        set_native_code(cx, false);
        assert!(!native_code(cx));
        set_native_code(cx, true);
        assert_eq!(native_code(cx), compiled_in);

        rooted!(&in(context) let global = JS_NewGlobalObject(
            context,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*RealmOptions::default(),
        ));
        rooted!(&in(context) let mut rval = UndefinedValue());
        let options = CompileOptionsWrapper::new(&context, c"native_code.js".to_owned(), 1);
        assert!(
            evaluate_script(context, global.handle(), LOOP, rval.handle_mut(), options).is_ok()
        );
        assert_eq!(rval.get().to_int32(), 704982704);

        let stats = native_code_stats(cx);
        assert!(stats.left <= stats.entered && stats.dropped <= stats.attached);
        // without generated code nothing finds native code
        if !generated {
            assert_eq!(stats, NativeCodeStats::default());
        }
    }
}
