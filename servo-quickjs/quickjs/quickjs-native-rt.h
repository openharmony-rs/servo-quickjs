/* Servo (Q96): what generated native code is made of. Included by quickjs-native.h. */

/* With CONFIG_NATIVE_VERIFY, native code checks itself where it relies on something that
   is not checked otherwise: the height of the stack after an instruction that ran the
   interpreter's code, and what a cache says against a lookup without the cache. */
#ifdef CONFIG_NATIVE_VERIFY
static no_inline void nat_verify_failed(const char *what, int pos)
{
    fprintf(stderr, "native code verification failed: %s (%d)\n", what, pos);
    abort();
}
#define NAT_CHECK_SP(depth, pos) do { if (st->sp != stack_buf + (depth)) nat_verify_failed("stack height", pos); } while (0)
#else
#define NAT_CHECK_SP(depth, pos) ((void)0)
#endif

/* at a return, the position after its opcode, as the interpreter has it, for the debugger's
   frame exit hook */
#ifdef CONFIG_DEBUGGER
#define NAT_RETURN_PC(p) (st->pc = (p))
#else
#define NAT_RETURN_PC(p) ((void)0)
#endif

/* At a jump back, when interrupts are due to be polled (nat_poll_due()), native code hands the
   frame to the interpreter at the jump's target (JS_NATIVE_POLL), which polls, so that the
   handler never runs while native code keeps values of the frame. */
static force_inline BOOL nat_poll_due(JSContext *ctx)
{
    return --ctx->interrupt_counter <= 0;
}

/* whether native code hands the frame over for the poll that is due: without a handler,
   without an active debugger, which may have set a breakpoint in the loop, and while the switch
   is on, the poll only sets the counter again, here (but with the checks, so that tests hand
   it over).
   Out of line, so that the compiler does not see the jump back leave the loop: a loop whose
   last block leaves it is not rotated, and loses what that proves of its variables. */
static no_inline BOOL nat_poll_hand_over(JSContext *ctx)
{
#ifndef CONFIG_NATIVE_VERIFY
    if (!ctx->rt->interrupt_handler && !js_debugger_active(ctx->rt) && ctx->rt->native_enabled) {
        ctx->interrupt_counter = JS_INTERRUPT_COUNTER_INIT;
        return FALSE;
    }
#endif
    return TRUE;
}

static inline BOOL nat_is_number(JSValueConst v)
{
    int tag = JS_VALUE_GET_TAG(v);
    return tag == JS_TAG_INT || JS_TAG_IS_FLOAT64(tag);
}

/* of a value for which nat_is_number() holds */
static inline double nat_to_double(JSValueConst v)
{
    return JS_VALUE_GET_TAG(v) == JS_TAG_INT ? (double)JS_VALUE_GET_INT(v) : JS_VALUE_GET_FLOAT64(v);
}

static no_inline int32_t nat_double_to_int32_slow(double d)
{
    JSFloat64Union u;
    int e;
    uint64_t v;
    int32_t ret;

    u.d = d;
    e = (u.u64 >> 52) & 0x7ff;
    if (e <= (1023 + 30)) {
        ret = (int32_t)d;
    } else if (e <= (1023 + 30 + 53)) {
        v = (u.u64 & (((uint64_t)1 << 52) - 1)) | ((uint64_t)1 << 52);
        v = v << ((e - 1023) - 52 + 32);
        ret = v >> 32;
        if (u.u64 >> 63)
            ret = -(uint32_t)ret;
    } else {
        ret = 0; /* also for NaN and the infinities */
    }
    return ret;
}

/* ToInt32 */
static inline int32_t nat_double_to_int32(double d)
{
    if (likely(d >= -9007199254740992.0 && d <= 9007199254740992.0))
        return (int32_t)(uint32_t)(uint64_t)(int64_t)d;
    return nat_double_to_int32_slow(d);
}

/* ToBoolean, without releasing the value */
static inline int nat_to_bool(JSContext *ctx, JSValueConst v)
{
    if ((uint32_t)JS_VALUE_GET_TAG(v) <= JS_TAG_UNDEFINED)
        return JS_VALUE_GET_INT(v) != 0;
    return JS_ToBoolFree(ctx, JS_DupValue(ctx, v)) != 0;
}

static inline BOOL nat_is_string8(JSValueConst v)
{
    return JS_VALUE_GET_TAG(v) == JS_TAG_STRING && !JS_VALUE_GET_STRING(v)->is_wide_char;
}

static inline BOOL nat_is_string16(JSValueConst v)
{
    return JS_VALUE_GET_TAG(v) == JS_TAG_STRING && JS_VALUE_GET_STRING(v)->is_wide_char;
}

static inline BOOL nat_is_class(JSValueConst v, int class_id)
{
    return JS_VALUE_GET_TAG(v) == JS_TAG_OBJECT && JS_VALUE_GET_OBJ(v)->class_id == class_id;
}

/* the elements of a typed array object, and how many: 0 once its buffer is detached */
static inline void *nat_ta_ptr(JSValueConst v)
{
    return JS_VALUE_GET_OBJ(v)->u.array.u.ptr;
}

static inline uint32_t nat_ta_len(JSValueConst v)
{
    return JS_VALUE_GET_OBJ(v)->u.array.count;
}

/* The types native code reads and writes the elements of typed arrays as. Views of different
   element types can share a buffer, so an element must not be taken for other memory than the
   elements of another type (as strict aliasing would let the compiler, which could then keep a
   value across a write through the other view): an access through a may_alias type can alias
   any other. */
typedef int8_t __attribute__((may_alias)) nat_int8;
typedef uint8_t __attribute__((may_alias)) nat_uint8;
typedef int16_t __attribute__((may_alias)) nat_int16;
typedef uint16_t __attribute__((may_alias)) nat_uint16;
typedef int32_t __attribute__((may_alias)) nat_int32;
typedef uint32_t __attribute__((may_alias)) nat_uint32;
typedef float __attribute__((may_alias)) nat_float32;
typedef double __attribute__((may_alias)) nat_float64;

/* the value of the property 'atom' of the String prototype if it is the builtin 'func',
   else JS_UNDEFINED; not counted */
static inline JSValue nat_string_method(JSContext *ctx, JSAtom atom, JSCFunction *func)
{
    JSValueConst proto = ctx->class_proto[JS_CLASS_STRING];
    JSObject *f;
    JSProperty *pr;
    JSShapeProperty *prs;

    /* a context without the base objects has none */
    if (JS_VALUE_GET_TAG(proto) != JS_TAG_OBJECT)
        return JS_UNDEFINED;
    prs = find_own_property(&pr, JS_VALUE_GET_OBJ(proto), atom);
    if (prs && (prs->flags & JS_PROP_TMASK) == JS_PROP_NORMAL &&
        JS_VALUE_GET_TAG(pr->u.value) == JS_TAG_OBJECT) {
        f = JS_VALUE_GET_OBJ(pr->u.value);
        if (f->class_id == JS_CLASS_C_FUNCTION && f->u.cfunc.c_function.generic == func)
            return pr->u.value;
    }
    return JS_UNDEFINED;
}

/* Caches for the properties native code reads and writes by name: one per instruction,
   per runtime, allocated for an entry of the table when a function gets its code
   (js_native_ic_alloc()). See js_shape_new_id() and JSRuntime.ic_epoch for what keeps them
   right. */
enum {
    JS_NATIVE_IC_NONE,
    JS_NATIVE_IC_OWN, /* data property of the receiver */
    JS_NATIVE_IC_PROTO, /* data property of the holder */
    JS_NATIVE_IC_UNDEFINED, /* not found */
    JS_NATIVE_IC_PUT_OWN, /* writable data property of the receiver */
    JS_NATIVE_IC_PUT_ADD, /* a property that a put adds to the receiver */
    JS_NATIVE_IC_TA_LENGTH, /* the builtin 'length' getter of typed arrays, on the holder */
};

typedef struct JSNativeIC {
    uint32_t shape_id; /* of the receiver; 0 if unused */
    uint32_t holder_shape_id;
    JSObject *holder; /* not counted: a prototype of the receiver's shape */
    uint32_t epoch; /* JSRuntime.ic_epoch[] of the atom */
    uint16_t index; /* of the property in the holder, or in the receiver */
    uint8_t kind;
    uint8_t index_exotic_ok; /* the atom is no index of arrays or typed arrays */
} JSNativeIC;

#define JS_NATIVE_IC_BLOCK 64

/* the caches of the code of 'b' */
static inline JSNativeIC *nat_ics(JSRuntime *rt, const JSFunctionBytecode *b)
{
    return rt->native_ics[b->native_index / JS_NATIVE_IC_BLOCK][b->native_index % JS_NATIVE_IC_BLOCK];
}

static BOOL js_class_has_index_exotic(JSClassID class_id)
{
    return class_id == JS_CLASS_ARRAY || class_id == JS_CLASS_ARGUMENTS ||
        class_id == JS_CLASS_MAPPED_ARGUMENTS ||
        (class_id >= JS_CLASS_UINT8C_ARRAY && class_id <= JS_CLASS_FLOAT64_ARRAY);
}

/* whether 'atom' cannot be an index or a canonical numeric string, the names that arrays
   and typed arrays do not look up as ordinary objects do; errs on the side of "can" */
static BOOL js_native_atom_is_name(JSRuntime *rt, JSAtom atom)
{
    const JSAtomStruct *p;
    uint32_t c;

    if (__JS_AtomIsTaggedInt(atom) || atom >= rt->atom_size)
        return FALSE;
    p = rt->atom_array[atom];
    if (atom_is_free(p) || p->atom_type != JS_ATOM_TYPE_STRING || p->len == 0)
        return FALSE;
    c = p->is_wide_char ? p->u.str16[0] : p->u.str8[0];
    return !((c >= '0' && c <= '9') || c == '-' || c == 'I' || c == 'N');
}

/* whether a property is the builtin 'length' getter of typed arrays */
static BOOL js_native_is_ta_length(const JSShapeProperty *prs, const JSProperty *pr)
{
    return (prs->flags & JS_PROP_TMASK) == JS_PROP_GETSET && pr->u.getset->getter &&
        pr->u.getset->getter->class_id == JS_CLASS_C_FUNCTION &&
        pr->u.getset->getter->u.cfunc.c_function.getter == js_typed_array_get_length;
}

static no_inline BOOL nat_ic_get_proto(JSRuntime *rt, const JSNativeIC *c, JSObject *p,
                                       JSAtom atom, JSValue *pv)
{
    if (c->kind != JS_NATIVE_IC_PROTO && c->kind != JS_NATIVE_IC_UNDEFINED &&
        c->kind != JS_NATIVE_IC_TA_LENGTH)
        return FALSE;
    if (rt->ic_epoch[atom & (JS_NATIVE_EPOCH_COUNT - 1)] != c->epoch)
        return FALSE;
    /* an exotic object with the same shape as an ordinary one */
    if (unlikely(p->is_exotic) &&
        !(c->index_exotic_ok && js_class_has_index_exotic(p->class_id)))
        return FALSE;
    if (c->kind == JS_NATIVE_IC_UNDEFINED) {
        *pv = JS_UNDEFINED;
        return TRUE;
    }
    if (c->holder->shape->id != c->holder_shape_id)
        return FALSE;
    if (c->kind == JS_NATIVE_IC_TA_LENGTH) {
        /* what js_typed_array_get_length() gives */
        if (p->class_id < JS_CLASS_UINT8C_ARRAY || p->class_id > JS_CLASS_FLOAT64_ARRAY)
            return FALSE;
        *pv = JS_NewInt32(NULL, p->u.array.count);
        return TRUE;
    }
    *pv = c->holder->prop[c->index].u.value;
    return TRUE;
}

#ifdef CONFIG_NATIVE_VERIFY
/* what a cache of kind 'kind' gave against the lookup */
static void nat_verify_get(JSObject *p, JSAtom atom, JSValue v, int kind)
{
    JSObject *p1;
    JSProperty *pr;
    JSShapeProperty *prs;

    for (p1 = p; p1; p1 = p1->shape->proto) {
        prs = find_own_property(&pr, p1, atom);
        if (prs) {
            if (kind == JS_NATIVE_IC_TA_LENGTH) {
                if (!js_native_is_ta_length(prs, pr))
                    nat_verify_failed("cached typed array length", atom);
            } else if ((prs->flags & JS_PROP_TMASK) != JS_PROP_NORMAL ||
                       memcmp(&pr->u.value, &v, sizeof(v))) {
                /* the same slot's value: the same bits, whichever JSValue the build has */
                nat_verify_failed("cached property read", atom);
            }
            return;
        }
        if (p1->is_exotic && !js_class_has_index_exotic(p1->class_id))
            nat_verify_failed("cached property read through an exotic object", atom);
    }
    if (kind == JS_NATIVE_IC_TA_LENGTH || !JS_IsUndefined(v))
        nat_verify_failed("cached missing property", atom);
}
#endif

/* the value of the property 'atom' of 'p' if the cache knows where it is; not counted */
static force_inline BOOL nat_ic_get(JSRuntime *rt, const JSNativeIC *c, JSObject *p,
                              JSAtom atom, JSValue *pv)
{
    if (unlikely(p->shape->id != c->shape_id))
        return FALSE;
    if (likely(c->kind == JS_NATIVE_IC_OWN)) {
        *pv = p->prop[c->index].u.value;
    } else if (!nat_ic_get_proto(rt, c, p, atom, pv)) {
        return FALSE;
    }
#ifdef CONFIG_NATIVE_VERIFY
    nat_verify_get(p, atom, *pv, c->kind);
#endif
    return TRUE;
}

/* looks 'atom' up from 'p' without running anything and notes in 'c' where it is, if it
   is a place that a cache can describe */
static no_inline void js_native_ic_fill_get(JSContext *ctx, JSNativeIC *c, JSObject *p,
                                            JSAtom atom)
{
    JSRuntime *rt = ctx->rt;
    JSObject *p1 = p;
    JSProperty *pr;
    JSShapeProperty *prs;
    int depth = 0, kind, index_exotic_ok = -1;

    for(;;) {
        if (depth)
            p1->ic_watched = TRUE;
        prs = find_own_property(&pr, p1, atom);
        if (prs) {
            if (depth && js_native_is_ta_length(prs, pr) &&
                p->class_id >= JS_CLASS_UINT8C_ARRAY && p->class_id <= JS_CLASS_FLOAT64_ARRAY) {
                kind = JS_NATIVE_IC_TA_LENGTH;
                break;
            }
            if ((prs->flags & JS_PROP_TMASK) != JS_PROP_NORMAL)
                return;
            kind = depth ? JS_NATIVE_IC_PROTO : JS_NATIVE_IC_OWN;
            break;
        }
        if (unlikely(p1->is_exotic)) {
            if (!js_class_has_index_exotic(p1->class_id))
                return;
            if (index_exotic_ok < 0)
                index_exotic_ok = js_native_atom_is_name(rt, atom);
            if (!index_exotic_ok)
                return;
        }
        p1 = p1->shape->proto;
        if (!p1) {
            kind = JS_NATIVE_IC_UNDEFINED;
            pr = NULL;
            break;
        }
        depth++;
    }
    if (pr && pr - (depth ? p1 : p)->prop > UINT16_MAX)
        return;
    c->shape_id = p->shape->id;
    c->kind = kind;
    c->holder = depth && pr ? p1 : NULL;
    c->holder_shape_id = depth && pr ? p1->shape->id : 0;
    c->index = pr ? pr - (depth ? p1 : p)->prop : 0;
    c->epoch = rt->ic_epoch[atom & (JS_NATIVE_EPOCH_COUNT - 1)];
    c->index_exotic_ok = index_exotic_ok > 0;
}

/* get_field when the cache does not apply: as the interpreter does it, after noting in
   the cache where the property is */
static no_inline JSValue nat_get_field_slow(JSContext *ctx, JSNativeIC *c, JSValueConst obj,
                                            JSAtom atom)
{
    if (JS_VALUE_GET_TAG(obj) == JS_TAG_OBJECT)
        js_native_ic_fill_get(ctx, c, JS_VALUE_GET_OBJ(obj), atom);
    return JS_GetPropertyInternal(ctx, obj, atom, obj, 0);
}

/* where a put of the property stores, if the cache knows */
static force_inline BOOL nat_ic_put(const JSNativeIC *c, JSObject *p, JSAtom atom, JSValue **pslot)
{
    if (unlikely(p->shape->id != c->shape_id || c->kind != JS_NATIVE_IC_PUT_OWN))
        return FALSE;
    *pslot = &p->prop[c->index].u.value;
#ifdef CONFIG_NATIVE_VERIFY
    {
        JSProperty *pr;
        JSShapeProperty *prs = find_own_property(&pr, p, atom);
        if (!prs || &pr->u.value != *pslot ||
            (prs->flags & (JS_PROP_TMASK | JS_PROP_WRITABLE | JS_PROP_LENGTH)) != JS_PROP_WRITABLE)
            nat_verify_failed("cached property write", atom);
    }
#endif
    return TRUE;
}

/* whether a put of 'atom' on 'p', which has no such property, adds a data property: its
   prototypes have none, or the first that has one ('*pholder') has a writable data
   property; marks the prototypes */
static BOOL js_native_put_adds(JSObject *p, JSAtom atom, JSObject **pholder)
{
    JSObject *p1;
    JSProperty *pr;
    JSShapeProperty *prs;

    *pholder = NULL;
    if (p->is_exotic || p->is_global_object || __JS_AtomIsTaggedInt(atom) || !p->extensible)
        return FALSE;
    for(p1 = p->shape->proto; p1; p1 = p1->shape->proto) {
        p1->ic_watched = TRUE;
        prs = find_own_property(&pr, p1, atom);
        if (prs) {
            /* it stays one as long as the shape of that prototype is the same */
            *pholder = p1;
            return (prs->flags & (JS_PROP_TMASK | JS_PROP_WRITABLE)) == JS_PROP_WRITABLE;
        }
        /* exotic objects whose [[Set]] of a name is that of ordinary ones */
        if (p1->is_exotic &&
            (!js_class_has_index_exotic(p1->class_id) ||
             (p1->class_id >= JS_CLASS_UINT8C_ARRAY &&
              p1->class_id <= JS_CLASS_FLOAT64_ARRAY)))
            return FALSE;
    }
    return TRUE;
}

/* put_field when the cache does not say where to store: takes 'val'. A put that adds a
   data property to an ordinary object is done at once the next time, the shape it gives
   coming from add_property(). */
static no_inline int nat_put_field_slow(JSContext *ctx, JSNativeIC *c, JSValueConst obj,
                                        JSAtom atom, JSValue val)
{
    JSRuntime *rt = ctx->rt;
    JSObject *p;
    JSProperty *pr;
    JSShapeProperty *prs;
    JSObject *holder;

    if (JS_VALUE_GET_TAG(obj) != JS_TAG_OBJECT)
        goto generic;
    p = JS_VALUE_GET_OBJ(obj);
    /* the holder is read once the epoch says that the prototypes are the same objects */
    if (p->shape->id == c->shape_id && c->kind == JS_NATIVE_IC_PUT_ADD &&
        !p->is_exotic && !p->is_global_object && p->extensible &&
        rt->ic_epoch[atom & (JS_NATIVE_EPOCH_COUNT - 1)] == c->epoch &&
        (!c->holder || c->holder->shape->id == c->holder_shape_id)) {
#ifdef CONFIG_NATIVE_VERIFY
        if (find_own_property(&pr, p, atom) || !js_native_put_adds(p, atom, &holder) ||
            holder != c->holder)
            nat_verify_failed("cached property add", atom);
#endif
    add:
        /* as JS_SetPropertyInternal() does */
        pr = add_property(ctx, p, atom, JS_PROP_C_W_E);
        if (unlikely(!pr)) {
            JS_FreeValue(ctx, val);
            return -1;
        }
        pr->u.value = val;
        return TRUE;
    }
    prs = find_own_property(&pr, p, atom);
    if (prs) {
        if ((prs->flags & (JS_PROP_TMASK | JS_PROP_WRITABLE | JS_PROP_LENGTH)) == JS_PROP_WRITABLE &&
            pr - p->prop <= UINT16_MAX) {
            c->shape_id = p->shape->id;
            c->kind = JS_NATIVE_IC_PUT_OWN;
            c->index = pr - p->prop;
            set_value(ctx, &pr->u.value, val);
            return TRUE;
        }
    } else if (js_native_put_adds(p, atom, &holder)) {
        c->shape_id = p->shape->id;
        c->kind = JS_NATIVE_IC_PUT_ADD;
        c->epoch = rt->ic_epoch[atom & (JS_NATIVE_EPOCH_COUNT - 1)];
        c->holder = holder;
        c->holder_shape_id = holder ? holder->shape->id : 0;
        goto add;
    }
 generic:
    return JS_SetPropertyInternal(ctx, obj, atom, val, obj, JS_PROP_THROW_STRICT);
}

/* whether 'v' is the builtin C function 'func' */
static inline BOOL nat_is_cfunc(JSValueConst v, int cproto, void *func, int magic)
{
    JSObject *p;
    if (JS_VALUE_GET_TAG(v) != JS_TAG_OBJECT)
        return FALSE;
    p = JS_VALUE_GET_OBJ(v);
    return p->class_id == JS_CLASS_C_FUNCTION && p->u.cfunc.cproto == cproto &&
        (void *)p->u.cfunc.c_function.generic == func && p->u.cfunc.magic == magic;
}

/* Math.min and Math.max of two numbers */
static inline double nat_math_min(double r, double a)
{
    if (isnan(r))
        return r;
    if (isnan(a))
        return a;
    return js_fmin(r, a);
}

static inline double nat_math_max(double r, double a)
{
    if (isnan(r))
        return r;
    if (isnan(a))
        return a;
    return js_fmax(r, a);
}

/* The Math functions whose results IEEE 754 leaves to the library, as native code calls them:
   through a pointer whose value the compiler cannot know, so that it neither computes a call with
   constant arguments itself (GCC rounds correctly, clang computes with the library of the machine
   that builds) nor replaces the function, and native code gets what the interpreter's call of the
   builtin gets. Native code calls those that IEEE 754 defines exactly directly. */
#define NAT_OPAQUE_F_F(f)                                       \
    static inline double nat_opaque_ ## f(double a)             \
    {                                                           \
        static double (*const volatile p)(double) = f;          \
        return p(a);                                            \
    }
#define NAT_OPAQUE_F_F_F(f)                                     \
    static inline double nat_opaque_ ## f(double a, double b)   \
    {                                                           \
        static double (*const volatile p)(double, double) = f;  \
        return p(a, b);                                         \
    }
NAT_OPAQUE_F_F(sin)
NAT_OPAQUE_F_F(cos)
NAT_OPAQUE_F_F(tan)
NAT_OPAQUE_F_F(atan)
NAT_OPAQUE_F_F(exp)
NAT_OPAQUE_F_F(log)
NAT_OPAQUE_F_F_F(atan2)
NAT_OPAQUE_F_F_F(js_pow)
#undef NAT_OPAQUE_F_F
#undef NAT_OPAQUE_F_F_F

/* whether a number is what JS_NewFloat64() makes an int of */
static inline BOOL nat_double_is_int32(double d, int32_t *pi)
{
    int32_t i;
    JSFloat64Union u, t;
    if (!(d >= INT32_MIN && d <= INT32_MAX))
        return FALSE;
    i = (int32_t)d;
    u.d = d;
    t.d = i;
    *pi = i;
    return u.u64 == t.u64;
}

/* entering at a loop: whether a value of the frame is of one of the kinds (JS_NATIVE_T_x)
   and, if an object, of the class (0: any) that the code there was made for */
static inline BOOL nat_enter_is(JSValueConst v, uint32_t kinds, int class_id)
{
    uint32_t k;
    switch (JS_VALUE_GET_NORM_TAG(v)) {
    case JS_TAG_INT:
        k = JS_NATIVE_T_INT;
        break;
    case JS_TAG_FLOAT64:
        k = JS_NATIVE_T_FLOAT;
        break;
    case JS_TAG_BOOL:
        k = JS_NATIVE_T_BOOL;
        break;
    case JS_TAG_NULL:
        k = JS_NATIVE_T_NULL;
        break;
    case JS_TAG_UNDEFINED:
        k = JS_NATIVE_T_UNDEFINED;
        break;
    case JS_TAG_STRING:
        k = JS_VALUE_GET_STRING(v)->is_wide_char ? JS_NATIVE_T_STRING16 : JS_NATIVE_T_STRING8;
        break;
    case JS_TAG_STRING_ROPE:
        k = JS_NATIVE_T_ROPE;
        break;
    case JS_TAG_SYMBOL:
        k = JS_NATIVE_T_SYMBOL;
        break;
    case JS_TAG_BIG_INT:
    case JS_TAG_SHORT_BIG_INT:
        k = JS_NATIVE_T_BIGINT;
        break;
    case JS_TAG_OBJECT:
        if (class_id && JS_VALUE_GET_OBJ(v)->class_id != class_id)
            return FALSE;
        k = JS_NATIVE_T_OBJECT;
        break;
    default:
        k = JS_NATIVE_T_OTHER;
        break;
    }
    return (k & kinds) != 0;
}

/* a number leaving a C variable: an int when it is one, as code that expects the int
   the interpreter would have had there finds it */
static inline JSValue nat_new_number(JSContext *ctx, double d)
{
    int32_t i;
    if (nat_double_is_int32(d, &i))
        return JS_MKVAL(JS_TAG_INT, i);
    return __JS_NewFloat64(ctx, d);
}

/* a number as the interpreter stores it into a Float32Array or a Float64Array: it boxes every
   number, which gives every NaN the bits of its one NaN (JS_NAN) */
static inline double nat_store_double(double d)
{
    return d != d ? JS_VALUE_GET_FLOAT64(JS_NAN) : d;
}

/* For functions made small rather than fast: the same, not inline. */
static no_inline void nat_free(JSContext *ctx, JSValue v)
{
    JS_FreeValue(ctx, v);
}

static no_inline JSValue nat_dup(JSContext *ctx, JSValueConst v)
{
    return JS_DupValue(ctx, v);
}

static no_inline void nat_set_value(JSContext *ctx, JSValue *pval, JSValue new_val)
{
    set_value(ctx, pval, new_val);
}

static no_inline JSValue nat_new_number_o(JSContext *ctx, double d)
{
    return nat_new_number(ctx, d);
}

static no_inline BOOL nat_ic_get_o(JSRuntime *rt, const JSNativeIC *c, JSObject *p,
                                   JSAtom atom, JSValue *pv)
{
    return nat_ic_get(rt, c, p, atom, pv);
}

static no_inline BOOL nat_ic_put_o(const JSNativeIC *c, JSObject *p, JSAtom atom, JSValue **pslot)
{
    return nat_ic_put(c, p, atom, pslot);
}
