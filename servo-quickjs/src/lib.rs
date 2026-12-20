#![allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    unnecessary_transmutes,
    clippy::all
)]

#[cfg(not(target_pointer_width = "64"))]
compile_error!("the JSValue representations here are those of 64-bit targets");

include!("bindings.rs");

/// QuickJS's `JSValue`, in the representation `quickjs.h` selects for the target (`build.rs` asks
/// the preprocessor). With `JS_NAN_BOXING` it is one 64-bit word: the top 17 bits are the tag and
/// the low 47 bits a pointer or a 32-bit payload, and a double is stored as its bits minus
/// `JS_FLOAT64_ADDEND`, which gives it a tag outside the others. Otherwise it is a payload and a
/// tag, 16 bytes. Only the methods below depend on the representation.
#[cfg(qjs_nan_boxing)]
#[repr(transparent)]
#[derive(Copy, Clone)]
pub struct JSValue(u64);

#[cfg(not(qjs_nan_boxing))]
#[repr(C)]
#[derive(Copy, Clone)]
pub struct JSValue {
    u: u64,
    tag: i64,
}

#[cfg(qjs_nan_boxing)]
pub const JS_NAN_BOX_TAG_SHIFT: u32 = 47;
/// `JS_FLOAT64_ADDEND`: a double's bits are stored minus this, so that the tags of the other
/// values are the quiet NaNs it never stores.
#[cfg(qjs_nan_boxing)]
const FLOAT64_ADDEND: u64 = 0x7ff8000000000000 + ((-JS_TAG_FIRST as u64) << JS_NAN_BOX_TAG_SHIFT);
#[cfg(qjs_nan_boxing)]
const PTR_MASK: u64 = (1 << JS_NAN_BOX_TAG_SHIFT) - 1;

#[cfg(qjs_nan_boxing)]
unsafe extern "C" {
    fn JS_NanBoxPointerError(
        ptr: *const ::std::os::raw::c_void,
        what: *const ::std::os::raw::c_char,
    ) -> !;
}

#[cfg(qjs_nan_boxing)]
#[cold]
#[inline(never)]
fn nan_box_pointer_error(ptr: *mut ::std::os::raw::c_void) -> ! {
    unsafe { JS_NanBoxPointerError(ptr, c"Rust".as_ptr()) }
}

/// Rust equivalents of the `JS_MKVAL`/`JS_VALUE_GET_*` macros.
impl JSValue {
    #[cfg(qjs_nan_boxing)]
    pub const fn mkval(tag: i32, val: i32) -> JSValue {
        JSValue(((tag as u64) << JS_NAN_BOX_TAG_SHIFT) | val as u32 as u64)
    }

    #[cfg(not(qjs_nan_boxing))]
    pub const fn mkval(tag: i32, val: i32) -> JSValue {
        JSValue {
            u: val as u32 as u64,
            tag: tag as i64,
        }
    }

    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub fn mkptr(tag: i32, ptr: *mut ::std::os::raw::c_void) -> JSValue {
        debug_assert!(
            (ptr as u64 & !PTR_MASK) == 0,
            "{ptr:p} does not fit in a NaN-boxed value"
        );
        JSValue(((tag as u64) << JS_NAN_BOX_TAG_SHIFT) | ptr as u64)
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub fn mkptr(tag: i32, ptr: *mut ::std::os::raw::c_void) -> JSValue {
        JSValue {
            u: ptr as u64,
            tag: tag as i64,
        }
    }

    /// `mkptr` for a pointer that QuickJS did not box before: it aborts, in every build, if the
    /// pointer does not fit in a NaN-boxed value, as `JS_MKPTR` does.
    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub fn mkptr_checked(tag: i32, ptr: *mut ::std::os::raw::c_void) -> JSValue {
        if (ptr as u64 & !PTR_MASK) != 0 {
            nan_box_pointer_error(ptr);
        }
        JSValue(((tag as u64) << JS_NAN_BOX_TAG_SHIFT) | ptr as u64)
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub fn mkptr_checked(tag: i32, ptr: *mut ::std::os::raw::c_void) -> JSValue {
        Self::mkptr(tag, ptr)
    }

    /// `__JS_NewFloat64`: every NaN becomes the canonical one, as NaN boxing stores no other.
    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub fn float(d: f64) -> JSValue {
        if d.is_nan() {
            JS_NAN
        } else {
            JSValue(d.to_bits().wrapping_sub(FLOAT64_ADDEND))
        }
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub fn float(d: f64) -> JSValue {
        if d.is_nan() {
            JS_NAN
        } else {
            JSValue {
                u: d.to_bits(),
                tag: JS_TAG_FLOAT64 as i64,
            }
        }
    }

    /// `JS_VALUE_GET_NORM_TAG`: the tag, `JS_TAG_FLOAT64` for every double.
    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub const fn tag(&self) -> i32 {
        let tag = ((self.0 as i64) >> JS_NAN_BOX_TAG_SHIFT) as i32;
        if tag.wrapping_sub(JS_TAG_FIRST) as u32 >= (JS_TAG_FLOAT64 - JS_TAG_FIRST) as u32 {
            JS_TAG_FLOAT64
        } else {
            tag
        }
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub const fn tag(&self) -> i32 {
        self.tag as i32
    }

    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub fn int(&self) -> i32 {
        self.0 as i32
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub fn int(&self) -> i32 {
        self.u as i32
    }

    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub fn float64(&self) -> f64 {
        f64::from_bits(self.0.wrapping_add(FLOAT64_ADDEND))
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub fn float64(&self) -> f64 {
        f64::from_bits(self.u)
    }

    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub fn ptr(&self) -> *mut ::std::os::raw::c_void {
        (self.0 & PTR_MASK) as *mut _
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub fn ptr(&self) -> *mut ::std::os::raw::c_void {
        self.u as *mut _
    }

    /// `JS_VALUE_HAS_REF_COUNT`.
    #[cfg(qjs_nan_boxing)]
    #[inline(always)]
    pub fn has_ref_count(&self) -> bool {
        (((self.0 as i64) >> JS_NAN_BOX_TAG_SHIFT) as u32) >= (JS_TAG_FIRST as u32)
    }

    #[cfg(not(qjs_nan_boxing))]
    #[inline(always)]
    pub fn has_ref_count(&self) -> bool {
        (self.tag as i32 as u32) >= (JS_TAG_FIRST as u32)
    }
}

impl Default for JSValue {
    fn default() -> JSValue {
        JSValue::mkval(JS_TAG_INT, 0)
    }
}

impl ::std::fmt::Debug for JSValue {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        match self.tag() {
            JS_TAG_FLOAT64 => write!(f, "JSValue(float64 {})", self.float64()),
            tag if self.has_ref_count() => write!(f, "JSValue(tag {tag}, {:p})", self.ptr()),
            tag => write!(f, "JSValue(tag {tag}, {})", self.int()),
        }
    }
}

/// `__js_rc`: the reference count is stored just before the object.
#[inline(always)]
unsafe fn ref_count(v: JSValue) -> *mut i32 {
    unsafe { (v.ptr() as *mut i32).sub(1) }
}

/// The `static inline` reference counting functions of quickjs.h, inlined into Rust callers.
#[inline(always)]
pub unsafe fn JS_DupValueRT(_rt: *mut JSRuntime, v: JSValue) -> JSValue {
    if v.has_ref_count() {
        unsafe { *ref_count(v) += 1 };
    }
    v
}

/// The batched form of `JS_DupValueRT`: add several references at once.
#[inline(always)]
pub unsafe fn JS_DupValueRTCount(_rt: *mut JSRuntime, v: JSValue, count: i32) {
    if count > 0 && v.has_ref_count() {
        unsafe { *ref_count(v) += count };
    }
}

/// The reference count of a value that has one.
#[inline(always)]
pub unsafe fn JS_GetRefCount(v: JSValue) -> i32 {
    unsafe { *ref_count(v) }
}

#[inline(always)]
pub unsafe fn JS_DupValue(_ctx: *mut JSContext, v: JSValue) -> JSValue {
    unsafe { JS_DupValueRT(std::ptr::null_mut(), v) }
}

#[inline(always)]
pub unsafe fn JS_FreeValueRT(rt: *mut JSRuntime, v: JSValue) {
    if v.has_ref_count() {
        unsafe {
            let count = ref_count(v);
            *count -= 1;
            if *count <= 0 {
                __JS_FreeValueRT(rt, v);
            }
        }
    }
}

/// The batched form of `JS_FreeValueRT`: free the value when the count reaches zero.
#[inline(always)]
pub unsafe fn JS_FreeValueRTCount(rt: *mut JSRuntime, v: JSValue, count: i32) {
    if count > 0 && v.has_ref_count() {
        unsafe {
            let ref_count = ref_count(v);
            *ref_count -= count;
            if *ref_count <= 0 {
                __JS_FreeValueRT(rt, v);
            }
        }
    }
}

#[inline(always)]
pub unsafe fn JS_FreeValue(ctx: *mut JSContext, v: JSValue) {
    if v.has_ref_count() {
        unsafe {
            let count = ref_count(v);
            *count -= 1;
            if *count <= 0 {
                __JS_FreeValue(ctx, v);
            }
        }
    }
}

unsafe extern "C" {
    #[link_name = "JS_FreeContext"]
    fn JS_FreeContext_out_of_line(ctx: *mut JSContext);
}

/// `JS_DupContext`, inlined (contexts carry the same reference count header as values): entering
/// a realm counts its context, on every native call and proxy trap.
#[inline(always)]
pub unsafe fn JS_DupContext(ctx: *mut JSContext) -> *mut JSContext {
    unsafe { *(ctx as *mut i32).sub(1) += 1 };
    ctx
}

/// `JS_FreeContext`, with the count decremented inline unless the context is freed.
#[inline(always)]
pub unsafe fn JS_FreeContext(ctx: *mut JSContext) {
    unsafe {
        let count = (ctx as *mut i32).sub(1);
        if *count > 1 {
            *count -= 1;
        } else {
            JS_FreeContext_out_of_line(ctx);
        }
    }
}

pub const JS_NULL: JSValue = JSValue::mkval(JS_TAG_NULL, 0);
pub const JS_UNDEFINED: JSValue = JSValue::mkval(JS_TAG_UNDEFINED, 0);
pub const JS_FALSE: JSValue = JSValue::mkval(JS_TAG_BOOL, 0);
pub const JS_TRUE: JSValue = JSValue::mkval(JS_TAG_BOOL, 1);
pub const JS_EXCEPTION: JSValue = JSValue::mkval(JS_TAG_EXCEPTION, 0);
pub const JS_UNINITIALIZED: JSValue = JSValue::mkval(JS_TAG_UNINITIALIZED, 0);
/// `JS_NAN`, the only NaN a value holds. With NaN boxing it is the negative quiet NaN: the positive
/// ones are the tags of the other values.
#[cfg(qjs_nan_boxing)]
pub const JS_NAN: JSValue = JSValue(0xfff8000000000000u64.wrapping_sub(FLOAT64_ADDEND));
#[cfg(not(qjs_nan_boxing))]
pub const JS_NAN: JSValue = JSValue {
    u: 0x7ff8000000000000,
    tag: JS_TAG_FLOAT64 as i64,
};
