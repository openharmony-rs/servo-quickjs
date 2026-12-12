/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! Ropes never reach Rust: QuickJS concatenates a long string lazily (`"a".repeat(8193) + "b"`
//! is a rope), and the values it lends to proxy traps, natives and hooks are flattened first, as
//! are the values API functions return. Each callback here reads the strings it gets the way
//! Servo's bindings do (`ToString`, then the characters).

use std::cell::RefCell;
use std::ffi::{c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::{self, NonNull};
use std::sync::LazyLock;

use mozjs::context::JSContext;
use mozjs::conversions::jsstr_to_string;
use mozjs::gc::StackGCVector;
use mozjs::glue::{CreateProxyHandler, NewProxyObject, ProxyTraps};
use mozjs::jsapi::{
    CallArgs, CompilationType, Handle, HandleId, HandleObject as RawHandleObject, HandleString,
    HandleValue as RawHandleValue, JSClass, JSContext as RawJSContext, JSObject,
    JSSecurityCallbacks, JSString, MutableHandle, MutableHandleValue as RawMutableHandleValue,
    ObjectOpResult, OnNewGlobalHookOption, PropertyDescriptor, RuntimeCode, JSCLASS_IS_PROXY,
    JSPROP_ENUMERATE,
};
use mozjs::jsval::{JSVal, ObjectValue, UndefinedValue};
use mozjs::qjs;
use mozjs::realm::AutoRealm;
use mozjs::rooted;
use mozjs::rust::wrappers2::{
    GetRealmObjectPrototype, JS_ClearPendingException, JS_DefineProperty, JS_GetPendingException,
    JS_GetPromiseResult, JS_GetProperty, JS_NewGlobalObject,
};
use mozjs::rust::{
    evaluate_script, CompileOptionsWrapper, HandleObject, JSEngine, JSEngineHandle, RealmOptions,
    Runtime, ToString, SIMPLE_GLOBAL_CLASS,
};

static ENGINE: LazyLock<JSEngineHandle> = LazyLock::new(|| {
    let engine = JSEngine::init().unwrap();
    let handle = engine.handle();
    std::mem::forget(engine);
    handle
});

thread_local!(static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });

fn record(s: String) {
    SEEN.with(|seen| seen.borrow_mut().push(s));
}

fn take_seen() -> Vec<String> {
    SEEN.with(|seen| seen.take())
}

/// A string value as Servo's `DOMString` conversion reads it: its length and last character, or
/// "panicked" if it was a rope. Other values are "-".
unsafe fn describe(cx: *mut RawJSContext, v: RawHandleValue) -> String {
    if !(*v.ptr).is_string() {
        return "-".to_owned();
    }
    catch_unwind(AssertUnwindSafe(|| {
        let mut cx = JSContext::from_ptr(NonNull::new(cx).unwrap());
        let s = ToString(&mut cx, mozjs::rust::Handle::from_raw(v));
        let s = jsstr_to_string(&cx, NonNull::new(s).unwrap());
        format!("{}{}", s.len(), s.chars().last().unwrap())
    }))
    .unwrap_or_else(|_| "panicked".to_owned())
}

unsafe fn describe_string(cx: *mut RawJSContext, s: *mut JSString) -> String {
    let s = jsstr_to_string(
        &JSContext::from_ptr(NonNull::new(cx).unwrap()),
        NonNull::new(s).unwrap(),
    );
    format!("{}{}", s.len(), s.chars().last().unwrap())
}

fn with_global(f: impl FnOnce(&mut JSContext, HandleObject)) {
    let mut runtime = Runtime::new(ENGINE.clone());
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
        let (global, cx) = realm.global_and_reborrow();
        f(cx, global);
    }
}

unsafe fn eval(cx: &mut JSContext, global: HandleObject, src: &str) -> Result<JSVal, ()> {
    rooted!(&in(cx) let mut rval = UndefinedValue());
    let options = CompileOptionsWrapper::new(cx, c"qjs_ropes.js".to_owned(), 1);
    evaluate_script(cx, global, src, rval.handle_mut(), options).map(|_| rval.get())
}

unsafe fn define(cx: &mut JSContext, global: HandleObject, name: &CStr, v: JSVal) {
    rooted!(&in(cx) let v = v);
    assert!(JS_DefineProperty(
        cx,
        global,
        name.as_ptr(),
        v.handle(),
        JSPROP_ENUMERATE as u32
    ));
}

// Proxies whose traps record what they get.

unsafe extern "C" fn get_own_property_descriptor(
    _: *mut RawJSContext,
    _: RawHandleObject,
    _: HandleId,
    _: MutableHandle<PropertyDescriptor>,
    is_none: *mut bool,
) -> bool {
    *is_none = true;
    true
}

unsafe extern "C" fn define_property(
    cx: *mut RawJSContext,
    _: RawHandleObject,
    _: HandleId,
    desc: Handle<PropertyDescriptor>,
    result: *mut ObjectOpResult,
) -> bool {
    let value = Handle::from_marked_location(&(*desc.ptr).value_);
    record(format!("define {}", describe(cx, value)));
    (*result).code_ = 0;
    true
}

unsafe extern "C" fn get(
    cx: *mut RawJSContext,
    _: RawHandleObject,
    receiver: RawHandleValue,
    _: HandleId,
    vp: RawMutableHandleValue,
) -> bool {
    record(format!("get receiver {}", describe(cx, receiver)));
    *vp.ptr = UndefinedValue();
    true
}

unsafe extern "C" fn set(
    cx: *mut RawJSContext,
    _: RawHandleObject,
    _: HandleId,
    v: RawHandleValue,
    receiver: RawHandleValue,
    result: *mut ObjectOpResult,
) -> bool {
    record(format!(
        "set {} receiver {}",
        describe(cx, v),
        describe(cx, receiver)
    ));
    (*result).code_ = 0;
    true
}

static EXTRA: u8 = 0;

static PROXY_CLASS: JSClass = JSClass {
    name: c"RecordingProxy".as_ptr(),
    flags: JSCLASS_IS_PROXY,
    cOps: ptr::null(),
    spec: ptr::null(),
    ext: ptr::null(),
    oOps: ptr::null(),
};

/// A proxy with a `set` trap, or one whose assignments go to its `defineProperty` trap, as for
/// Servo's DOM proxies (e.g. `element.dataset`).
unsafe fn new_proxy(cx: &mut JSContext, with_set: bool) -> *mut JSObject {
    let traps = ProxyTraps {
        getOwnPropertyDescriptor: Some(get_own_property_descriptor),
        defineProperty: Some(define_property),
        get: Some(get),
        set: if with_set { Some(set) } else { None },
        ..Default::default()
    };
    let handler = CreateProxyHandler(&traps, &EXTRA as *const u8 as *const c_void);
    let proto = GetRealmObjectPrototype(cx);
    let undefined = UndefinedValue();
    let proxy = NewProxyObject(
        cx.raw_cx(),
        handler,
        Handle::from_marked_location(&undefined),
        proto,
        &PROXY_CLASS,
        false,
    );
    assert!(!proxy.is_null());
    proxy
}

const BIG: &str = "var big = 'a'.repeat(8193);";

/// The tests' strings are ropes, and with `rope-stress` short concatenations are too.
#[test]
fn concatenations_are_ropes() {
    unsafe {
        let rt = qjs::JS_NewRuntime();
        let ctx = qjs::JS_NewContext(rt);
        let tag = |src: &CStr| {
            let v = qjs::JS_Eval(ctx, src.as_ptr(), src.count_bytes(), c"rope".as_ptr(), 0);
            let tag = v.tag();
            qjs::JS_FreeValue(ctx, v);
            tag
        };
        assert_eq!(tag(c"'a'.repeat(8193) + 'b'"), qjs::JS_TAG_STRING_ROPE);
        let short = if cfg!(feature = "rope-stress") {
            qjs::JS_TAG_STRING_ROPE
        } else {
            qjs::JS_TAG_STRING
        };
        assert_eq!(tag(c"'a' + 'b'"), short);
        qjs::JS_FreeContext(ctx);
        qjs::JS_FreeRuntime(rt);
    }
}

#[test]
fn set_trap_gets_flat_strings() {
    with_global(|cx, global| unsafe {
        let proxy = new_proxy(cx, true);
        define(cx, global, c"proxy", ObjectValue(proxy));
        eval(
            cx,
            global,
            &format!("{BIG} proxy.x = big + 'b'; Reflect.set(proxy, 'x', 1, big + 'c');"),
        )
        .unwrap();
        assert_eq!(
            take_seen(),
            ["set 8194b receiver -", "set - receiver 8194c"]
        );
    });
}

#[test]
fn define_property_trap_gets_flat_strings() {
    with_global(|cx, global| unsafe {
        let proxy = new_proxy(cx, false);
        define(cx, global, c"proxy", ObjectValue(proxy));
        eval(
            cx,
            global,
            &format!(
                "{BIG} proxy.y = big + 'b';
                Object.defineProperty(proxy, 'z', {{value: big + 'c', configurable: true}});"
            ),
        )
        .unwrap();
        assert_eq!(take_seen(), ["define 8194b", "define 8194c"]);
    });
}

#[test]
fn get_trap_gets_a_flat_receiver() {
    with_global(|cx, global| unsafe {
        let proxy = new_proxy(cx, false);
        define(cx, global, c"proxy", ObjectValue(proxy));
        eval(
            cx,
            global,
            &format!("{BIG} Reflect.get(proxy, 'x', big + 'b');"),
        )
        .unwrap();
        assert_eq!(take_seen(), ["get receiver 8194b"]);
    });
}

unsafe extern "C" fn record_call(cx: *mut RawJSContext, argc: u32, vp: *mut JSVal) -> bool {
    let args = CallArgs::from_vp(vp, argc);
    let mut seen = vec![describe(cx, args.thisv())];
    seen.extend((0..argc).map(|i| describe(cx, args.get(i))));
    record(format!("call {}", seen.join(" ")));
    args.rval().set(UndefinedValue());
    true
}

#[test]
fn natives_get_flat_this_and_arguments() {
    with_global(|cx, global| unsafe {
        assert!(!mozjs::jsapi::JS_DefineFunction(
            cx.raw_cx(),
            global.into(),
            c"f".as_ptr(),
            Some(record_call),
            2,
            0,
        )
        .is_null());
        eval(
            cx,
            global,
            &format!("{BIG} f.call(big + 'b', big + 'c', 1);"),
        )
        .unwrap();
        assert_eq!(take_seen(), ["call 8194b 8194c -"]);
    });
}

unsafe extern "C" fn record_csp_check(
    cx: *mut RawJSContext,
    _: RuntimeCode,
    code_string: HandleString,
    compilation_type: CompilationType,
    parameter_strings: Handle<StackGCVector<*mut JSString>>,
    body_string: HandleString,
    parameter_args: Handle<StackGCVector<JSVal>>,
    body_arg: RawHandleValue,
    can_compile_strings: *mut bool,
) -> bool {
    let parameter_strings = mozjs::rust::Handle::from_raw(parameter_strings);
    let parameter_args = mozjs::rust::Handle::from_raw(parameter_args);
    let mut seen = vec![
        format!("{compilation_type:?}"),
        describe_string(cx, *code_string.ptr),
        describe_string(cx, *body_string.ptr),
        describe(cx, body_arg),
    ];
    for i in 0..parameter_args.len() {
        seen.push(describe_string(cx, parameter_strings.at(i).unwrap().get()));
        seen.push(describe(cx, parameter_args.at(i).unwrap().into()));
    }
    record(seen.join(" "));
    *can_compile_strings = true;
    true
}

static SECURITY_CALLBACKS: JSSecurityCallbacks = JSSecurityCallbacks {
    contentSecurityPolicyAllows: Some(record_csp_check),
    codeForEvalGets: None,
    subsumes: None,
};

#[test]
fn csp_callback_gets_flat_strings() {
    with_global(|cx, global| unsafe {
        mozjs::jsapi::JS_SetSecurityCallbacks(cx.raw_cx(), &SECURITY_CALLBACKS);
        eval(
            cx,
            global,
            &format!(
                "{BIG} eval(\"'\" + big + \"'\");
                Function('p' + big, 'return p;' + '/'.repeat(600));"
            ),
        )
        .unwrap();
        assert_eq!(
            take_seen(),
            [
                "DirectEval 8195' 8195' 8195'",
                "Function 8829} 609/ 609/ 8194a 8194a",
            ]
        );
    });
}

#[test]
fn results_are_flat_strings() {
    with_global(|cx, global| unsafe {
        let mut seen = Vec::new();
        let v = eval(
            cx,
            global,
            &format!("{BIG} var o = {{p: big + 'b'}}; big + 'c'"),
        )
        .unwrap();
        rooted!(&in(cx) let v = v);
        seen.push(describe(cx.raw_cx(), v.handle().into()));

        rooted!(&in(cx) let o = eval(cx, global, "o").unwrap().to_object());
        rooted!(&in(cx) let mut p = UndefinedValue());
        assert!(JS_GetProperty(
            cx,
            o.handle(),
            c"p".as_ptr(),
            p.handle_mut()
        ));
        seen.push(describe(cx.raw_cx(), p.handle().into()));

        assert!(eval(cx, global, "throw big + 'd'").is_err());
        rooted!(&in(cx) let mut exception = UndefinedValue());
        assert!(JS_GetPendingException(cx, exception.handle_mut()));
        JS_ClearPendingException(cx);
        seen.push(describe(cx.raw_cx(), exception.handle().into()));

        let promise = eval(cx, global, "Promise.reject(big + 'e')").unwrap();
        rooted!(&in(cx) let promise = promise.to_object());
        rooted!(&in(cx) let mut reason = UndefinedValue());
        JS_GetPromiseResult(promise.handle(), reason.handle_mut());
        seen.push(describe(cx.raw_cx(), reason.handle().into()));

        assert_eq!(seen, ["8194c", "8194b", "8194d", "8194e"]);
    });
}
