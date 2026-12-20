/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! `JS::Value` in the representation QuickJS uses for the target (NaN-boxed, or payload and tag):
//! every kind of value survives the round trip through `JSVal`, doubles keep their sign and their
//! distinction from int32 values, and no NaN payload poses as another kind of value. `DoubleValue`
//! makes every NaN the canonical one, as SpiderMonkey's does; NaN boxing stores no other.

use std::cell::Cell;
use std::ffi::c_void;
use std::process::Command;
use std::ptr;
use std::sync::LazyLock;

use mozjs::context::{JSContext, RawJSContext};
use mozjs::jsapi::{CallArgs, OnNewGlobalHookOption, Value, JSFUN_CONSTRUCTOR};
use mozjs::jsval::{
    BigIntValue, BooleanValue, DoubleValue, Int32Value, JSVal, NullValue, ObjectValue,
    PrivateValue, StringValue, SymbolValue, UInt32Value, UndefinedValue,
};
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{JS_DefineFunction, JS_NewGlobalObject};
use mozjs::rust::{
    evaluate_script, CompileOptionsWrapper, HandleObject, JSEngine, JSEngineHandle, RealmOptions,
    Runtime, SIMPLE_GLOBAL_CLASS,
};

/// The engine can only be initialized once per process; it is shared by the tests.
static ENGINE: LazyLock<JSEngineHandle> = LazyLock::new(|| {
    let engine = JSEngine::init().unwrap();
    let handle = engine.handle();
    std::mem::forget(engine);
    handle
});

fn with_global<R>(f: impl FnOnce(&mut JSContext, HandleObject<'_>) -> R) -> R {
    let mut runtime = Runtime::new(ENGINE.clone());
    let context = runtime.cx();
    let options = RealmOptions::default();
    unsafe {
        rooted!(&in(context) let global = JS_NewGlobalObject(
            context,
            &SIMPLE_GLOBAL_CLASS,
            ptr::null_mut(),
            OnNewGlobalHookOption::FireOnNewGlobalHook,
            &*options,
        ));
        let mut realm = AutoRealm::new_from_handle(context, global.handle());
        f(&mut realm, global.handle())
    }
}

/// Evaluates `js` and hands its value to `check`, while the value is still alive.
fn eval(cx: &mut JSContext, global: HandleObject<'_>, js: &str, check: impl FnOnce(JSVal)) {
    rooted!(&in(cx) let mut rval = UndefinedValue());
    let options = CompileOptionsWrapper::new(cx, c"repr.js".to_owned(), 1);
    assert!(
        evaluate_script(cx, global, js, rval.handle_mut(), options).is_ok(),
        "{js}"
    );
    check(rval.get());
}

fn is_only_double(v: JSVal) -> bool {
    v.is_double()
        && v.is_number()
        && !v.is_int32()
        && !v.is_boolean()
        && !v.is_null()
        && !v.is_undefined()
        && !v.is_string()
        && !v.is_symbol()
        && !v.is_bigint()
        && !v.is_object()
        && !v.is_magic()
        && !v.is_gcthing()
}

#[test]
fn value_size() {
    let expected = if cfg!(qjs_nan_boxing) { 8 } else { 16 };
    assert_eq!(std::mem::size_of::<JSVal>(), expected);
    assert_eq!(
        std::mem::size_of::<JSVal>(),
        std::mem::size_of::<mozjs::quickjs::sys::JSValue>()
    );
}

#[test]
fn primitives_round_trip() {
    for i in [0, 1, -1, 42, i32::MIN, i32::MAX] {
        let v = Int32Value(i);
        assert!(v.is_int32() && v.is_number() && !v.is_double() && !v.is_gcthing());
        assert_eq!(v.to_int32(), i);
        assert_eq!(v.to_number(), i as f64);
    }
    for d in [
        0.0,
        -0.0,
        1.5,
        -2.0,
        1e308,
        -1e308,
        f64::MIN_POSITIVE,
        5e-324,
        -5e-324,
        f64::MAX,
        f64::MIN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        2147483648.0,
    ] {
        let v = DoubleValue(d);
        assert!(is_only_double(v), "{d}");
        assert_eq!(v.to_double().to_bits(), d.to_bits(), "{d}");
        assert_eq!(v.to_number().to_bits(), d.to_bits(), "{d}");
    }
    assert!(UInt32Value(7).is_int32());
    assert_eq!(UInt32Value(0x8000_0000).to_double(), 2147483648.0);
    assert!(BooleanValue(true).to_boolean() && !BooleanValue(false).to_boolean());
    assert!(BooleanValue(true).is_boolean() && !BooleanValue(true).is_int32());
    assert!(NullValue().is_null() && NullValue().is_object_or_null());
    assert!(UndefinedValue().is_undefined() && !UndefinedValue().is_null());
    assert!(JSVal::default().is_undefined());
    for v in [
        NullValue(),
        UndefinedValue(),
        BooleanValue(true),
        Int32Value(3),
    ] {
        assert!(!v.is_double() && !v.is_gcthing() && !v.is_magic() && !v.is_object());
    }
}

/// Doubles whose bits are NaNs: the quiet and signaling ones of either sign, with payloads that
/// NaN boxing would read as another tag (an object at address 0, an int32, a string) if they were
/// stored as they are.
const NAN_BITS: [u64; 10] = [
    0x7ff8_0000_0000_0000,
    0xfff8_0000_0000_0000,
    0x7ff8_0000_0000_0001,
    0x7ff0_0000_0000_0001,
    0xfff4_0000_0000_0000,
    0x7fff_ffff_ffff_ffff,
    0xffff_ffff_ffff_ffff,
    0x7ffb_8000_0000_0000,
    0x7ffc_0000_0000_0000,
    0x7ffd_8000_0000_1234,
];

#[test]
fn nan_is_canonical() {
    let canonical = DoubleValue(f64::NAN);
    assert!(is_only_double(canonical));
    assert!(canonical.to_double().is_nan());
    for bits in NAN_BITS {
        let v = DoubleValue(f64::from_bits(bits));
        assert!(is_only_double(v), "{bits:#x}");
        assert!(v.to_double().is_nan(), "{bits:#x}");
        assert!(v == canonical, "{bits:#x} is not the canonical NaN");
    }
}

#[test]
fn private_values_round_trip() {
    let boxed = Box::new(5u64);
    let local = 0u8;
    static STATIC: u8 = 0;
    let mut pointers = vec![
        ptr::null::<c_void>(),
        &*boxed as *const u64 as *const c_void,
        &local as *const u8 as *const c_void,
        &STATIC as *const u8 as *const c_void,
        1 as *const c_void,
        7 as *const c_void,
        u32::MAX as usize as *const c_void,
        ((1usize << 47) - 1) as *const c_void,
    ];
    if !cfg!(qjs_nan_boxing) {
        pointers.push(usize::MAX as *const c_void);
    }
    for p in pointers {
        let v = PrivateValue(p);
        assert_eq!(v.to_private(), p);
        assert!(!v.is_double() && !v.is_number() && !v.is_gcthing(), "{p:p}");
        assert!(
            !v.is_magic() && !v.is_undefined() && !v.is_object(),
            "{p:p}"
        );
    }
}

#[test]
fn script_values() {
    with_global(|cx, global| {
        eval(cx, global, "1 + 1", |v| {
            assert!(v.is_int32());
            assert_eq!(v.to_int32(), 2);
        });
        eval(cx, global, "2 ** 31", |v| {
            assert!(is_only_double(v));
            assert_eq!(v.to_double(), 2147483648.0);
        });
        eval(cx, global, "-0", |v| {
            assert!(is_only_double(v));
            assert_eq!(v.to_double().to_bits(), (-0.0f64).to_bits());
        });
        eval(cx, global, "0.1 + 0.2", |v| {
            assert!(is_only_double(v));
            assert_eq!(v.to_double(), 0.1 + 0.2);
        });
        eval(cx, global, "-Infinity", |v| {
            assert_eq!(v.to_double(), f64::NEG_INFINITY)
        });
        eval(cx, global, "0 / 0", |v| {
            assert!(is_only_double(v) && v.to_double().is_nan());
            assert!(!cfg!(qjs_nan_boxing) || v == DoubleValue(f64::NAN));
        });
        eval(cx, global, "true", |v| assert!(v.to_boolean()));
        eval(cx, global, "null", |v| assert!(v.is_null()));
        eval(cx, global, "5n", |v| {
            assert!(v.is_bigint() && !v.is_number())
        });
        eval(cx, global, "-(2n ** 100n)", |v| {
            assert!(v.is_bigint() && v.is_gcthing());
            assert!(BigIntValue(unsafe { &*v.to_bigint() }) == v);
        });
        eval(cx, global, "({})", |v| {
            assert!(v.is_object() && v.is_gcthing() && !v.is_double());
            assert!(ObjectValue(v.to_object()) == v);
        });
        eval(cx, global, "'a string'", |v| {
            assert!(v.is_string() && v.is_gcthing() && !v.is_double());
            assert!(StringValue(unsafe { &*v.to_string() }) == v);
        });
        eval(cx, global, "Symbol('s')", |v| {
            assert!(v.is_symbol() && v.is_gcthing());
            assert!(SymbolValue(unsafe { &*v.to_symbol() }) == v);
        });
    });
}

/// NaNs that script reads from typed arrays are canonical too, in script and in Rust.
#[test]
fn typed_array_nans() {
    with_global(|cx, global| {
        for bits in NAN_BITS {
            let (hi, lo) = (bits >> 32, bits & 0xffff_ffff);
            let read = format!("new Float64Array(new Uint32Array([{lo}, {hi}]).buffer)[0]");
            eval(cx, global, &read, |v| {
                assert!(is_only_double(v) && v.to_double().is_nan(), "{bits:#x}");
                assert!(
                    !cfg!(qjs_nan_boxing) || v == DoubleValue(f64::NAN),
                    "{bits:#x}"
                );
            });
            let checks = format!(
                "var x = {read}; typeof x === 'number' && x !== x && Object.is(x, NaN) && \
                 [x].includes(NaN) && String(x) === 'NaN'"
            );
            eval(cx, global, &checks, |v| {
                assert!(v.to_boolean(), "{bits:#x}")
            });
        }
        eval(
            cx,
            global,
            "var a = new Float64Array(2); a[0] = NaN; a[1] = -0; Object.is(a[0], NaN) && \
             Object.is(a[1], -0)",
            |v| assert!(v.to_boolean()),
        );
    });
}

thread_local! {
    static CONSTRUCTING: Cell<Option<bool>> = const { Cell::new(None) };
}

unsafe extern "C" fn record_constructing(
    _cx: *mut RawJSContext,
    argc: u32,
    vp: *mut Value,
) -> bool {
    let args = CallArgs::from_vp(vp, argc);
    CONSTRUCTING.with(|c| c.set(Some(args.is_constructing())));
    let callee = args.callee();
    args.rval().set(ObjectValue(callee));
    true
}

/// `new` passes SpiderMonkey's magic `JS_IS_CONSTRUCTING` value as `this`.
#[test]
fn magic_values() {
    with_global(|cx, global| unsafe {
        let function = JS_DefineFunction(
            cx,
            global,
            c"record".as_ptr(),
            Some(record_constructing),
            0,
            JSFUN_CONSTRUCTOR,
        );
        assert!(!function.is_null());
        eval(cx, global, "record()", |_| {});
        assert_eq!(CONSTRUCTING.with(Cell::get), Some(false));
        eval(cx, global, "new record()", |_| {});
        assert_eq!(CONSTRUCTING.with(Cell::get), Some(true));
    });
}

/// NaN boxing keeps pointers on 47 bits; QuickJS checks heap, `mmap()` and stack addresses when a
/// runtime is created (this test's runtime passed it), and every pointer when it is boxed.
#[cfg(qjs_nan_boxing)]
#[test]
fn addresses_fit_in_47_bits() {
    with_global(|_, _| {});
    let fits = |p: *const c_void| (p as usize) >> 47 == 0;
    let boxed = Box::new([0u8; 64]);
    let large = vec![0u8; 64 << 20];
    let local = 0u8;
    assert!(fits(boxed.as_ptr().cast()));
    assert!(fits(large.as_ptr().cast()));
    assert!(fits(&local as *const u8 as *const c_void));
    unsafe {
        let map = libc::mmap(
            ptr::null_mut(),
            4096,
            libc::PROT_NONE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        assert_ne!(map, libc::MAP_FAILED);
        assert!(fits(map));
        libc::munmap(map, 4096);
    }
    std::thread::spawn(move || {
        let local = 0u8;
        assert!(fits(&local as *const u8 as *const c_void));
    })
    .join()
    .unwrap();
}

#[cfg(all(qjs_nan_boxing, debug_assertions))]
#[test]
#[should_panic(expected = "does not fit in a NaN-boxed value")]
fn pointer_beyond_47_bits_panics() {
    ObjectValue((1usize << 47) as *mut _);
}

#[cfg(qjs_nan_boxing)]
#[test]
#[ignore = "run by wide_private_pointer_aborts in a child process"]
fn wide_private_pointer_child() {
    std::hint::black_box(PrivateValue(
        std::hint::black_box(1usize << 47) as *const c_void
    ));
}

/// A private pointer that needs more than 47 bits aborts instead of losing its high bits.
#[cfg(qjs_nan_boxing)]
#[test]
fn wide_private_pointer_aborts() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "wide_private_pointer_child",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("0x800000000000, does not fit on the 47 bits"),
        "{stderr}"
    );
}
