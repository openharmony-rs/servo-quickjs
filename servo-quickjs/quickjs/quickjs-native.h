/*
 * Servo: native code for bytecode functions (Q96). Included at the end of quickjs.c.
 *
 * A build can carry native code for known functions, made ahead of time from their
 * bytecode and a profile (tools/qjs-native) and compiled with the engine
 * (CONFIG_NATIVE_INCLUDE). A function gets its native code the first time it is called,
 * if the fingerprint of its bytecode is in the table. Native code runs on the
 * interpreter's frame and can hand the frame back to the interpreter at any instruction
 * (JSNativeState), so everything it does not handle is left to the interpreter.
 */

/* the identity of the engine sources the generated code relies on beyond the bytecode,
   which profiles carry and the generated code checks (servo-quickjs/build.rs) */
#ifndef CONFIG_NATIVE_ENGINE_ID
#error "CONFIG_NATIVE needs CONFIG_NATIVE_ENGINE_ID, the identity of the engine sources (servo-quickjs/build.rs)"
#endif

/* the kinds of values a profile tells apart */
enum {
    JS_NATIVE_T_INT = 1 << 0,
    JS_NATIVE_T_FLOAT = 1 << 1,
    JS_NATIVE_T_BOOL = 1 << 2,
    JS_NATIVE_T_NULL = 1 << 3,
    JS_NATIVE_T_UNDEFINED = 1 << 4,
    JS_NATIVE_T_STRING8 = 1 << 5,
    JS_NATIVE_T_STRING16 = 1 << 6,
    JS_NATIVE_T_ROPE = 1 << 7,
    JS_NATIVE_T_SYMBOL = 1 << 8,
    JS_NATIVE_T_BIGINT = 1 << 9,
    JS_NATIVE_T_OBJECT = 1 << 10,
    JS_NATIVE_T_SLOW_ARRAY = 1 << 11, /* with JS_NATIVE_T_OBJECT: an array that is not a fast array */
    JS_NATIVE_T_OTHER = 1 << 15,
};

#define JS_NATIVE_FP_INIT 0xcbf29ce484222325ull

static const uint32_t js_native_sha256_k[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
};

#define JS_NATIVE_ROTR(x, n) (((x) >> (n)) | ((x) << (32 - (n))))

/* the SHA-256 state 'st' plus its compression of the block whose words are w[0..15];
   w[16..63] receive the message schedule */
static void js_native_sha256_compress(uint32_t st[8], uint32_t w[64])
{
    uint32_t a, b, c, d, e, f, g, h, t1, t2;
    int i;

    for (i = 16; i < 64; i++) {
        uint32_t s0 = JS_NATIVE_ROTR(w[i - 15], 7) ^ JS_NATIVE_ROTR(w[i - 15], 18) ^ (w[i - 15] >> 3);
        uint32_t s1 = JS_NATIVE_ROTR(w[i - 2], 17) ^ JS_NATIVE_ROTR(w[i - 2], 19) ^ (w[i - 2] >> 10);
        w[i] = s1 + w[i - 7] + s0 + w[i - 16];
    }
    a = st[0]; b = st[1]; c = st[2]; d = st[3];
    e = st[4]; f = st[5]; g = st[6]; h = st[7];
    for (i = 0; i < 64; i++) {
        t1 = h + (JS_NATIVE_ROTR(e, 6) ^ JS_NATIVE_ROTR(e, 11) ^ JS_NATIVE_ROTR(e, 25)) +
            ((e & f) ^ (~e & g)) + js_native_sha256_k[i] + w[i];
        t2 = (JS_NATIVE_ROTR(a, 2) ^ JS_NATIVE_ROTR(a, 13) ^ JS_NATIVE_ROTR(a, 22)) +
            ((a & b) ^ (a & c) ^ (b & c));
        h = g; g = f; f = e; e = d + t1;
        d = c; c = b; b = a; a = t1 + t2;
    }
    st[0] += a; st[1] += b; st[2] += c; st[3] += d;
    st[4] += e; st[5] += f; st[6] += g; st[7] += h;
}

/* What native code made for a function relies on (its instructions with the names they
   use, its constants, the layout of its frame) is put through two hashes: a quick one for
   every function when it is first called, to find the candidates, and SHA-256 for those,
   since a function must never get the native code of another one. */
typedef struct JSNativeHash {
    uint64_t h;
    BOOL sha;
    uint32_t st[8];
    uint8_t block[64];
    int n;
    uint64_t len;
} JSNativeHash;

static void js_native_hash_init(JSNativeHash *s, BOOL sha)
{
    static const uint32_t init[8] = {
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    };
    s->h = JS_NATIVE_FP_INIT;
    s->sha = sha;
    memcpy(s->st, init, sizeof(init));
    s->n = 0;
    s->len = 0;
}

static void js_native_hash_block(JSNativeHash *s)
{
    uint32_t w[64];
    int i;
    for (i = 0; i < 16; i++)
        w[i] = (uint32_t)s->block[4 * i] << 24 | (uint32_t)s->block[4 * i + 1] << 16 |
            (uint32_t)s->block[4 * i + 2] << 8 | s->block[4 * i + 3];
    js_native_sha256_compress(s->st, w);
    s->n = 0;
}

static no_inline void js_native_hash_bytes(JSNativeHash *s, uint64_t v)
{
    int i;
    for (i = 0; i < 8; i++) {
        s->block[s->n++] = v >> (8 * i);
        if (s->n == 64)
            js_native_hash_block(s);
    }
    s->len += 8;
}

static inline void js_native_hash(JSNativeHash *s, uint64_t v)
{
    if (likely(!s->sha)) {
        s->h ^= v;
        s->h *= 0x100000001b3ull;
        s->h ^= s->h >> 29;
    } else {
        js_native_hash_bytes(s, v);
    }
}

/* the first 16 bytes of the SHA-256 */
static void js_native_hash_final(JSNativeHash *s, uint8_t out[16])
{
    uint64_t bits = s->len * 8;
    int i;
    s->block[s->n++] = 0x80;
    if (s->n > 56) {
        memset(s->block + s->n, 0, 64 - s->n);
        js_native_hash_block(s);
    }
    memset(s->block + s->n, 0, 56 - s->n);
    for (i = 0; i < 8; i++)
        s->block[56 + i] = bits >> (56 - 8 * i);
    js_native_hash_block(s);
    for (i = 0; i < 16; i++)
        out[i] = s->st[i / 4] >> (24 - 8 * (i % 4));
}

static void js_native_hash_string(JSNativeHash *s, const JSString *p)
{
    uint32_t i;
    js_native_hash(s, p->len | (uint64_t)p->is_wide_char << 32);
    for (i = 0; i < p->len; i++)
        js_native_hash(s, p->is_wide_char ? p->u.str16[i] : p->u.str8[i]);
}

static void js_native_hash_atom(JSRuntime *rt, JSNativeHash *s, JSAtom atom)
{
    const JSAtomStruct *p;

    if (__JS_AtomIsTaggedInt(atom)) {
        js_native_hash(s, 0x100);
        js_native_hash(s, __JS_AtomToUInt32(atom));
        return;
    }
    if (atom >= rt->atom_size || atom_is_free(rt->atom_array[atom])) {
        js_native_hash(s, 0x101);
        return;
    }
    p = rt->atom_array[atom];
    js_native_hash(s, p->atom_type);
    js_native_hash_string(s, p);
}

/* the opcode without CONFIG_DEBUGGER's OP_breakpoint, so that both builds agree */
#ifdef CONFIG_DEBUGGER
#define JS_NATIVE_NORM_OP(op) ((op) > OP_breakpoint ? (op) - 1 : (op))
#else
#define JS_NATIVE_NORM_OP(op) (op)
#endif

static inline int js_native_norm_op(int op)
{
    return JS_NATIVE_NORM_OP(op);
}

/* the size of the instruction at 'pos', or 0 if no instruction starts there that ends
   within the bytecode */
static int js_native_insn_size(const JSFunctionBytecode *b, int pos)
{
    int op = b->byte_code_buf[pos], size;

    if (op >= OP_COUNT)
        return 0;
    size = short_opcode_info(op).size;
    if (size <= 0 || size > b->byte_code_len - pos)
        return 0;
    return size;
}

/* FALSE if the bytecode is not what it should be, or not only instructions: the operands
   of an instruction that a breakpoint replaced would be read as instructions. The
   translator computes the same from a profile (function_words() of
   tools/qjs-native/src/hash.rs) and refuses a function for which it gets other values than
   the profile's: keep the two definitions, and what js_native_profile_dump() writes of what
   they hash, the same. */
static BOOL js_native_hash_function(JSRuntime *rt, JSFunctionBytecode *b, JSNativeHash *s)
{
    const uint8_t *bc = b->byte_code_buf;
    const JSOpCode *oi;
    int pos, len, op, i;

    if (b->has_breakpoints)
        return FALSE;
    js_native_hash(s, b->byte_code_len);
    js_native_hash(s, b->arg_count | (uint64_t)b->var_count << 16 |
                   (uint64_t)b->stack_size << 32 | (uint64_t)b->var_ref_count << 48);
    js_native_hash(s, b->closure_var_count | (uint64_t)b->cpool_count << 16 |
                   (uint64_t)b->js_mode << 40 | (uint64_t)b->func_kind << 48 |
                   (uint64_t)b->is_derived_class_constructor << 52 |
                   (uint64_t)b->need_home_object << 53 |
                   (uint64_t)b->has_simple_parameter_list << 54 |
                   (uint64_t)b->arguments_allowed << 55);
    for (i = 0; i < b->arg_count + b->var_count; i++) {
        const JSBytecodeVarDef *vd = &b->vardefs[i];
        js_native_hash(s, vd->is_captured | vd->is_lexical << 1 | vd->is_const << 2 |
                       vd->var_kind << 3 | (uint32_t)vd->var_ref_idx << 8);
    }
    for (i = 0; i < b->closure_var_count; i++) {
        const JSClosureVar *cv = &b->closure_var[i];
        js_native_hash(s, cv->closure_type | cv->is_lexical << 3 | cv->is_const << 4 |
                       cv->var_kind << 5 | (uint32_t)cv->var_idx << 9);
    }
    for (pos = 0; pos < b->byte_code_len; pos += len) {
        len = js_native_insn_size(b, pos);
        if (!len)
            return FALSE;
        op = bc[pos];
        oi = &short_opcode_info(op);
        js_native_hash(s, js_native_norm_op(op));
        switch (oi->fmt) {
        case OP_FMT_atom:
        case OP_FMT_atom_u8:
        case OP_FMT_atom_u16:
        case OP_FMT_atom_label_u8:
        case OP_FMT_atom_label_u16:
            js_native_hash_atom(rt, s, get_u32(bc + pos + 1));
            for (i = 5; i < len; i++)
                js_native_hash(s, bc[pos + i]);
            break;
        default:
            for (i = 1; i < len; i++)
                js_native_hash(s, bc[pos + i]);
            break;
        }
    }
    for (i = 0; i < b->cpool_count; i++) {
        JSValue v = b->cpool[i];
        int tag = JS_VALUE_GET_NORM_TAG(v);
        js_native_hash(s, (uint32_t)tag);
        switch (tag) {
        case JS_TAG_INT:
            js_native_hash(s, (uint32_t)JS_VALUE_GET_INT(v));
            break;
        case JS_TAG_FLOAT64:
            {
                JSFloat64Union u;
                u.d = JS_VALUE_GET_FLOAT64(v);
                js_native_hash(s, u.u64);
            }
            break;
        case JS_TAG_STRING:
            js_native_hash_string(s, JS_VALUE_GET_STRING(v));
            break;
        case JS_TAG_FUNCTION_BYTECODE:
            {
                const JSFunctionBytecode *b1 = JS_VALUE_GET_PTR(v);
                js_native_hash(s, b1->byte_code_len | (uint64_t)b1->arg_count << 32);
            }
            break;
        default:
            break;
        }
    }
    return TRUE;
}

static uint64_t js_native_fingerprint(JSRuntime *rt, JSFunctionBytecode *b)
{
    JSNativeHash s;
    js_native_hash_init(&s, FALSE);
    if (!js_native_hash_function(rt, b, &s))
        return 0;
    return s.h ? s.h : 1;
}

static BOOL js_native_sha(JSRuntime *rt, JSFunctionBytecode *b, uint8_t out[16])
{
    JSNativeHash s;
    js_native_hash_init(&s, TRUE);
    if (!js_native_hash_function(rt, b, &s))
        return FALSE;
    js_native_hash_final(&s, out);
    return TRUE;
}

#ifdef CONFIG_NATIVE_PROFILE
/* what a profile records per instruction: how often it ran, and for the three values on
   top of the stack before it, their kinds (JS_NATIVE_T_x) and the class if all the
   objects had the same; for calls the function called, for property instructions the
   shape of the object */
typedef struct JSNativeProfSlot {
    uint32_t count;
    uint16_t mask[3];
    uint16_t cls[3];
    uint8_t aux_kind; /* JS_NATIVE_AUX_x */
    uint32_t aux2;
    uintptr_t aux;
} JSNativeProfSlot;

enum {
    JS_NATIVE_AUX_NONE,
    JS_NATIVE_AUX_BYTECODE, /* aux: JSFunctionBytecode */
    JS_NATIVE_AUX_CFUNC, /* aux: the C function, aux2: cproto << 16 | magic */
    JS_NATIVE_AUX_OTHER_FUNC,
    JS_NATIVE_AUX_SHAPE, /* aux: JSShape */
    JS_NATIVE_AUX_SEVERAL,
};

static void js_native_profile_alloc(JSRuntime *rt, JSFunctionBytecode *b)
{
    if (b->prof)
        return;
    if (rt->prof_count == rt->prof_size) {
        int new_size = max_int(rt->prof_size * 2, 256);
        JSFunctionBytecode **t = js_realloc_rt(rt, rt->prof_funcs, sizeof(*t) * new_size);
        if (!t)
            return;
        rt->prof_funcs = t;
        rt->prof_size = new_size;
    }
    b->prof = js_mallocz_rt(rt, sizeof(JSNativeProfSlot) * b->byte_code_len);
    if (!b->prof)
        return;
    js_rc(b)->ref_count++; /* kept until the profile is written or dropped */
    rt->prof_funcs[rt->prof_count++] = b;
}

static void js_native_profile_release(JSRuntime *rt)
{
    int i;
    for (i = 0; i < rt->prof_count; i++) {
        JSFunctionBytecode *b = rt->prof_funcs[i];
        js_free_rt(rt, b->prof);
        b->prof = NULL;
        b->native_state = JS_NATIVE_STATE_UNKNOWN;
        JS_FreeValueRT(rt, JS_MKPTR(JS_TAG_FUNCTION_BYTECODE, b));
    }
    js_free_rt(rt, rt->prof_funcs);
    rt->prof_funcs = NULL;
    rt->prof_count = rt->prof_size = 0;
}

static inline uint16_t js_native_classify(JSValueConst v, uint16_t *pcls)
{
    switch (JS_VALUE_GET_NORM_TAG(v)) {
    case JS_TAG_INT:
        return JS_NATIVE_T_INT;
    case JS_TAG_FLOAT64:
        return JS_NATIVE_T_FLOAT;
    case JS_TAG_BOOL:
        return JS_NATIVE_T_BOOL;
    case JS_TAG_NULL:
        return JS_NATIVE_T_NULL;
    case JS_TAG_UNDEFINED:
        return JS_NATIVE_T_UNDEFINED;
    case JS_TAG_STRING:
        return JS_VALUE_GET_STRING(v)->is_wide_char ? JS_NATIVE_T_STRING16 : JS_NATIVE_T_STRING8;
    case JS_TAG_STRING_ROPE:
        return JS_NATIVE_T_ROPE;
    case JS_TAG_SYMBOL:
        return JS_NATIVE_T_SYMBOL;
    case JS_TAG_BIG_INT:
    case JS_TAG_SHORT_BIG_INT:
        return JS_NATIVE_T_BIGINT;
    case JS_TAG_OBJECT:
        {
            JSObject *p = JS_VALUE_GET_OBJ(v);
            if (*pcls == 0)
                *pcls = p->class_id;
            else if (*pcls != p->class_id)
                *pcls = 0xffff;
            if (p->class_id == JS_CLASS_ARRAY && !p->fast_array)
                return JS_NATIVE_T_OBJECT | JS_NATIVE_T_SLOW_ARRAY;
            return JS_NATIVE_T_OBJECT;
        }
    default:
        return JS_NATIVE_T_OTHER;
    }
}

static void js_native_profile_aux(JSNativeProfSlot *s, int kind, uintptr_t aux, uint32_t aux2)
{
    if (s->aux_kind == JS_NATIVE_AUX_NONE) {
        s->aux_kind = kind;
        s->aux = aux;
        s->aux2 = aux2;
    } else if (s->aux_kind != kind || s->aux != aux || s->aux2 != aux2) {
        s->aux_kind = JS_NATIVE_AUX_SEVERAL;
    }
}

static void js_native_profile_func(JSNativeProfSlot *s, JSValueConst func)
{
    JSObject *p;
    if (JS_VALUE_GET_TAG(func) != JS_TAG_OBJECT) {
        js_native_profile_aux(s, JS_NATIVE_AUX_OTHER_FUNC, 0, 0);
        return;
    }
    p = JS_VALUE_GET_OBJ(func);
    if (p->class_id == JS_CLASS_BYTECODE_FUNCTION)
        js_native_profile_aux(s, JS_NATIVE_AUX_BYTECODE, (uintptr_t)p->u.func.function_bytecode, 0);
    else if (p->class_id == JS_CLASS_C_FUNCTION)
        js_native_profile_aux(s, JS_NATIVE_AUX_CFUNC, (uintptr_t)p->u.cfunc.c_function.generic,
                              (uint32_t)p->u.cfunc.cproto << 16 | (uint16_t)p->u.cfunc.magic);
    else
        js_native_profile_aux(s, JS_NATIVE_AUX_OTHER_FUNC, p->class_id, 0);
}

static void __js_native_profile_step(JSFunctionBytecode *b, const uint8_t *pc,
                                     JSValue *sp, JSValue *stack_buf)
{
    JSNativeProfSlot *s = &b->prof[pc - b->byte_code_buf];
    int op = *pc, i, n = min_int(sp - stack_buf, 3);
    JSValue v;

    if (s->count != UINT32_MAX)
        s->count++;
    for (i = 0; i < n; i++)
        s->mask[i] |= js_native_classify(sp[-1 - i], &s->cls[i]);
    switch (op) {
    case OP_call:
    case OP_tail_call:
    case OP_call_method:
    case OP_tail_call_method:
    case OP_call_constructor:
    case OP_call_method_char_code_at:
        n = get_u16(pc + 1) + (op == OP_call_constructor ? 2 : 1);
        if (sp - stack_buf >= n)
            js_native_profile_func(s, sp[-n]);
        break;
#if SHORT_OPCODES
    case OP_call0:
    case OP_call1:
    case OP_call2:
    case OP_call3:
        n = op - OP_call0 + 1;
        if (sp - stack_buf >= n)
            js_native_profile_func(s, sp[-n]);
        break;
    case OP_get_length:
#endif
    case OP_get_field:
    case OP_get_field2:
    case OP_put_field:
    case OP_define_field:
        if (sp > stack_buf) {
            v = sp[op == OP_put_field || op == OP_define_field ? -2 : -1];
            if (op == OP_put_field && sp - stack_buf < 2)
                break;
            if (JS_VALUE_GET_TAG(v) == JS_TAG_OBJECT)
                js_native_profile_aux(s, JS_NATIVE_AUX_SHAPE, (uintptr_t)JS_VALUE_GET_OBJ(v)->shape, 0);
        }
        break;
    default:
        break;
    }
}

static void js_native_json_chars(FILE *f, const JSString *p)
{
    uint32_t i, c;
    fputc('"', f);
    for (i = 0; i < p->len; i++) {
        c = p->is_wide_char ? p->u.str16[i] : p->u.str8[i];
        if (c < 0x20 || c == '"' || c == '\\' || c >= 0x7f)
            fprintf(f, "\\u%04x", c);
        else
            fputc(c, f);
    }
    fputc('"', f);
}

static void js_native_json_atom(FILE *f, JSRuntime *rt, JSAtom atom)
{
    if (__JS_AtomIsTaggedInt(atom))
        fprintf(f, "\"%u\"", __JS_AtomToUInt32(atom));
    else if (atom >= rt->atom_size || atom_is_free(rt->atom_array[atom]))
        fprintf(f, "\"\"");
    else
        js_native_json_chars(f, rt->atom_array[atom]);
}

/* a string as js_native_hash_string() hashes it: its width, and its characters as 2 or 4
   hex digits each */
static void js_native_json_hashed_string(FILE *f, const JSString *p)
{
    uint32_t i;
    fprintf(f, "\"wide\":%d,\"chars\":\"", p->is_wide_char);
    for (i = 0; i < p->len; i++) {
        if (p->is_wide_char)
            fprintf(f, "%04x", p->u.str16[i]);
        else
            fprintf(f, "%02x", p->u.str8[i]);
    }
    fputc('"', f);
}

/* an atom as js_native_hash_atom() hashes it */
static void js_native_json_hashed_atom(FILE *f, JSRuntime *rt, JSAtom atom)
{
    if (__JS_AtomIsTaggedInt(atom)) {
        fprintf(f, "{\"int\":%u}", __JS_AtomToUInt32(atom));
    } else if (atom >= rt->atom_size || atom_is_free(rt->atom_array[atom])) {
        fprintf(f, "{\"free\":1}");
    } else {
        fprintf(f, "{\"type\":%d,", rt->atom_array[atom]->atom_type);
        js_native_json_hashed_string(f, rt->atom_array[atom]);
        fputc('}', f);
    }
}

/* the C functions a profile names, for native code that does their work in place */
static const struct {
    const char *name;
    void *func;
    int cproto, magic;
} js_native_cfuncs[] = {
#define JS_NATIVE_CFUNC(name, func, cproto, magic) { name, (void *)(func), cproto, magic },
#include "quickjs-native-cfuncs.h"
#undef JS_NATIVE_CFUNC
};

static int js_native_prof_cmp(const void *a, const void *b)
{
    uintptr_t x = (uintptr_t)*(JSFunctionBytecode * const *)a;
    uintptr_t y = (uintptr_t)*(JSFunctionBytecode * const *)b;
    return x < y ? -1 : x > y;
}

void JS_SetNativeProfile(JSRuntime *rt, JS_BOOL enable)
{
    rt->native_profile = enable;
}

/* Writes the profile of the runtime as JSON: the opcodes, then per function that was
   called its bytecode, the names and constants it uses, and what the profile recorded;
   not the functions that have breakpoints. With 'release', ends the profile once it is
   written. */
static int js_native_profile_dump(JSRuntime *rt, const char *filename, BOOL release)
{
    FILE *f = fopen(filename, "w");
    JSFunctionBytecode **sorted;
    int i, j, pos, len, first, write_error;
    uint32_t id = 0;

    if (!f)
        return -1;
    sorted = js_malloc_rt(rt, sizeof(*sorted) * max_int(rt->prof_count, 1));
    if (!sorted) {
        fclose(f);
        return -1;
    }
    for (i = 0; i < rt->prof_count; i++) {
        JSFunctionBytecode *b = rt->prof_funcs[i];
        /* the ids of the functions written, -1 for the others */
        b->prof_id = js_native_fingerprint(rt, b) ? id++ : UINT32_MAX;
        sorted[i] = b;
    }
    qsort(sorted, rt->prof_count, sizeof(*sorted), js_native_prof_cmp);
    /* the operands of the bytecode are written in the engine's byte order */
    fprintf(f, "{\"version\":1,\"engine\":\"%016llx\",\"nan_boxing\":%d,\"debugger\":%d,\"little_endian\":%d,\n\"opcodes\":[",
            (unsigned long long)CONFIG_NATIVE_ENGINE_ID,
#ifdef JS_NAN_BOXING
            1,
#else
            0,
#endif
#ifdef CONFIG_DEBUGGER
            1,
#else
            0,
#endif
            !is_be());
    for (i = 0; i < OP_COUNT; i++) {
        static const char * const fmt_names[] = {
#define FMT(f) #f,
#define DEF(id, size, n_pop, n_push, f)
#include "quickjs-opcode.h"
#undef DEF
#undef FMT
        };
        static const char * const op_names[] = {
#define FMT(f)
#define DEF(id, size, n_pop, n_push, f) #id,
#define def(id, size, n_pop, n_push, f)
#include "quickjs-opcode.h"
#undef def
#undef DEF
#undef FMT
        };
        const JSOpCode *oi = &short_opcode_info(i);
        fprintf(f, "%s[\"%s\",%d,%d,%d,\"%s\"]", i ? "," : "", op_names[i], oi->size,
                oi->n_pop, oi->n_push, fmt_names[oi->fmt]);
    }
    fprintf(f, "],\n\"classes\":{\"array\":%d,\"uint8c\":%d,\"int8\":%d,\"uint8\":%d,\"int16\":%d,"
            "\"uint16\":%d,\"int32\":%d,\"uint32\":%d,\"float16\":%d,\"float32\":%d,\"float64\":%d,"
            "\"bytecode_function\":%d,\"c_function\":%d,\"object\":%d},\n\"functions\":[\n",
            JS_CLASS_ARRAY, JS_CLASS_UINT8C_ARRAY, JS_CLASS_INT8_ARRAY, JS_CLASS_UINT8_ARRAY,
            JS_CLASS_INT16_ARRAY, JS_CLASS_UINT16_ARRAY, JS_CLASS_INT32_ARRAY,
            JS_CLASS_UINT32_ARRAY, JS_CLASS_FLOAT16_ARRAY, JS_CLASS_FLOAT32_ARRAY,
            JS_CLASS_FLOAT64_ARRAY, JS_CLASS_BYTECODE_FUNCTION, JS_CLASS_C_FUNCTION,
            JS_CLASS_OBJECT);
    for (i = 0; i < rt->prof_count; i++) {
        JSFunctionBytecode *b = rt->prof_funcs[i];
        const uint8_t *bc = b->byte_code_buf;
        int line = 0, col = 0;

        uint8_t sha[16];
        if (b->prof_id == UINT32_MAX)
            continue;
        memset(sha, 0, sizeof(sha));
        js_native_sha(rt, b, sha);
        fprintf(f, "%s{\"id\":%d,\"fp\":\"%016" PRIx64 "\",\"sha\":\"", b->prof_id ? ",\n" : "",
                (int)b->prof_id, js_native_fingerprint(rt, b));
        for (j = 0; j < 16; j++)
            fprintf(f, "%02x", sha[j]);
        fprintf(f, "\",\"name\":");
        js_native_json_atom(f, rt, b->func_name);
        if (b->has_debug) {
            line = find_line_num(NULL, b, -1, &col);
            fprintf(f, ",\"file\":");
            js_native_json_atom(f, rt, b->debug.filename);
        }
        fprintf(f, ",\"line\":%d,\"col\":%d,\"js_mode\":%d,\"func_kind\":%d,\"arg_count\":%d,"
                "\"var_count\":%d,\"stack_size\":%d,\"var_ref_count\":%d,\"closure_var_count\":%d,"
                "\"derived_class_constructor\":%d,\"need_home_object\":%d,"
                "\"simple_parameter_list\":%d,\"arguments_allowed\":%d,"
                "\"has_breakpoints\":%d,\n\"bytecode\":\"",
                line, col, b->js_mode, b->func_kind, b->arg_count, b->var_count, b->stack_size,
                b->var_ref_count, b->closure_var_count, b->is_derived_class_constructor,
                b->need_home_object, b->has_simple_parameter_list, b->arguments_allowed,
                b->has_breakpoints);
        for (pos = 0; pos < b->byte_code_len; pos++)
            fprintf(f, "%02x", bc[pos]);
        fprintf(f, "\",\n\"atoms\":{");
        first = 1;
        for (pos = 0; pos < b->byte_code_len; pos += len) {
            const JSOpCode *oi;
            len = js_native_insn_size(b, pos);
            if (!len)
                break;
            oi = &short_opcode_info(bc[pos]);
            switch (oi->fmt) {
            case OP_FMT_atom:
            case OP_FMT_atom_u8:
            case OP_FMT_atom_u16:
            case OP_FMT_atom_label_u8:
            case OP_FMT_atom_label_u16:
                fprintf(f, "%s\"%d\":", first ? "" : ",", pos);
                js_native_json_hashed_atom(f, rt, get_u32(bc + pos + 1));
                first = 0;
                break;
            default:
                break;
            }
        }
        fprintf(f, "},\n\"cpool\":[");
        for (j = 0; j < b->cpool_count; j++) {
            JSValue v = b->cpool[j];
            fprintf(f, "%s", j ? "," : "");
            switch (JS_VALUE_GET_NORM_TAG(v)) {
            case JS_TAG_INT:
                fprintf(f, "{\"t\":\"int\",\"v\":%d}", JS_VALUE_GET_INT(v));
                break;
            case JS_TAG_FLOAT64:
                {
                    JSFloat64Union u;
                    u.d = JS_VALUE_GET_FLOAT64(v);
                    fprintf(f, "{\"t\":\"float\",\"bits\":\"%016" PRIx64 "\"}", u.u64);
                }
                break;
            case JS_TAG_STRING:
                fprintf(f, "{\"t\":\"string\",");
                js_native_json_hashed_string(f, JS_VALUE_GET_STRING(v));
                fputc('}', f);
                break;
            case JS_TAG_FUNCTION_BYTECODE:
                {
                    JSFunctionBytecode *b1 = JS_VALUE_GET_PTR(v);
                    fprintf(f, "{\"t\":\"func\",\"id\":%d,\"len\":%d,\"args\":%d}",
                            b1->prof ? (int)b1->prof_id : -1, b1->byte_code_len, b1->arg_count);
                }
                break;
            default:
                fprintf(f, "{\"t\":\"other\",\"tag\":%d}", JS_VALUE_GET_NORM_TAG(v));
                break;
            }
        }
        fprintf(f, "],\n\"vardefs\":[");
        for (j = 0; j < b->arg_count + b->var_count; j++) {
            const JSBytecodeVarDef *vd = &b->vardefs[j];
            fprintf(f, "%s{\"name\":", j ? "," : "");
            js_native_json_atom(f, rt, vd->var_name);
            fprintf(f, ",\"captured\":%d,\"lexical\":%d,\"const\":%d,\"kind\":%d,\"ref_idx\":%d}",
                    vd->is_captured, vd->is_lexical, vd->is_const, vd->var_kind, vd->var_ref_idx);
        }
        fprintf(f, "],\n\"closure_vars\":[");
        for (j = 0; j < b->closure_var_count; j++) {
            const JSClosureVar *cv = &b->closure_var[j];
            fprintf(f, "%s{\"name\":", j ? "," : "");
            js_native_json_atom(f, rt, cv->var_name);
            fprintf(f, ",\"type\":%d,\"idx\":%d,\"lexical\":%d,\"const\":%d,\"kind\":%d}",
                    cv->closure_type, cv->var_idx, cv->is_lexical, cv->is_const, cv->var_kind);
        }
        fprintf(f, "],\n\"prof\":[");
        first = 1;
        for (pos = 0; pos < b->byte_code_len; pos += len) {
            const JSNativeProfSlot *s = &b->prof[pos];
            len = js_native_insn_size(b, pos);
            if (!len)
                break;
            if (!s->count)
                continue;
            fprintf(f, "%s[%d,%u,%d,%d,%d,%d,%d,%d,%d,", first ? "" : ",", pos, s->count,
                    s->mask[0], s->mask[1], s->mask[2], s->cls[0], s->cls[1], s->cls[2],
                    s->aux_kind);
            first = 0;
            if (s->aux_kind == JS_NATIVE_AUX_BYTECODE) {
                JSFunctionBytecode *key = (JSFunctionBytecode *)s->aux, **r;
                r = bsearch(&key, sorted, rt->prof_count, sizeof(*sorted), js_native_prof_cmp);
                fprintf(f, "%d]", r ? (int)(*r)->prof_id : -1);
            } else if (s->aux_kind == JS_NATIVE_AUX_CFUNC) {
                const char *name = "?";
                for (j = 0; j < (int)countof(js_native_cfuncs); j++) {
                    if ((uintptr_t)js_native_cfuncs[j].func == s->aux &&
                        js_native_cfuncs[j].cproto == (int)(s->aux2 >> 16) &&
                        js_native_cfuncs[j].magic == (int16_t)s->aux2) {
                        name = js_native_cfuncs[j].name;
                        break;
                    }
                }
                fprintf(f, "\"%s\"]", name);
            } else {
                fprintf(f, "0]");
            }
        }
        fprintf(f, "]}");
    }
    fprintf(f, "\n]}\n");
    js_free_rt(rt, sorted);
    write_error = ferror(f);
    if (fclose(f) || write_error)
        return -1;
    if (release)
        js_native_profile_release(rt);
    return 0;
}

int JS_DumpNativeProfile(JSContext *ctx, const char *filename)
{
    return js_native_profile_dump(ctx->rt, filename, TRUE);
}
#else
void JS_SetNativeProfile(JSRuntime *rt, JS_BOOL enable)
{
}

int JS_DumpNativeProfile(JSContext *ctx, const char *filename)
{
    return -1;
}
#endif /* CONFIG_NATIVE_PROFILE */

/* the native functions of the build: helpers for them, then the generated code, which
   ends with js_native_gen_table[], sorted by fingerprint, and js_native_gen_len_filter[],
   a bit per bytecode length (modulo its size) that an entry has, by which most functions
   are seen not to be in the table without being hashed */
#include "quickjs-native-rt.h"
#ifdef CONFIG_NATIVE_INCLUDE
#ifndef JS_NAN_BOXING
#error "native code is made for NaN-boxed values: it would compute other results with the 16-byte JSValue (JS_NO_NAN_BOXING)"
#endif
#include <float.h>
#if FLT_EVAL_METHOD != 0
#error "native code needs FLT_EVAL_METHOD 0: a double it keeps in a variable would round otherwise than the interpreter's"
#endif
/* what an opcode is, for the checks the generated code makes at compile time of the opcodes
   of the bytecode it was made from (with JS_NATIVE_NORM_OP() of their values):
   JS_NATIVE_OP_INFO_<name> */
#define JS_NATIVE_OP_INFO(size, n_pop, n_push, fmt) ((size) | (n_pop) << 8 | (n_push) << 16 | (fmt) << 24)
enum {
#define FMT(f)
#define DEF(id, size, n_pop, n_push, f) JS_NATIVE_OP_INFO_ ## id = JS_NATIVE_OP_INFO(size, n_pop, n_push, OP_FMT_ ## f),
#define def(id, size, n_pop, n_push, f)
#include "quickjs-opcode.h"
#undef def
#undef DEF
#undef FMT
};
#include CONFIG_NATIVE_INCLUDE
#else
static const JSNativeEntry js_native_gen_table[1];
static const uint64_t js_native_gen_len_filter[1];
#define JS_NATIVE_GEN_COUNT 0
#endif

static inline JSNativeFunc *js_native_func(const JSFunctionBytecode *b)
{
    return js_native_gen_table[b->native_index].func;
}

#define JS_NATIVE_IC_BLOCKS ((JS_NATIVE_GEN_COUNT + JS_NATIVE_IC_BLOCK - 1) / JS_NATIVE_IC_BLOCK)

static no_inline void js_native_ic_flush(JSRuntime *rt)
{
    int i, j;
    if (!rt->native_ics)
        return;
    for (i = 0; i < JS_NATIVE_IC_BLOCKS; i++) {
        JSNativeIC **block = rt->native_ics[i];
        if (!block)
            continue;
        for (j = 0; j < JS_NATIVE_IC_BLOCK; j++) {
            if (block[j]) {
                memset(block[j], 0, sizeof(JSNativeIC) *
                       js_native_gen_table[i * JS_NATIVE_IC_BLOCK + j].ic_count);
            }
        }
    }
}

/* the caches of entry 'i' in the runtime, and what holds them the first time; -1 if out of
   memory */
static int js_native_ic_alloc(JSRuntime *rt, int i)
{
    JSNativeIC **block;
    if (!rt->ic_epoch) {
        /* the epochs, then a pointer per block of entries */
        rt->ic_epoch = js_mallocz_rt(rt, sizeof(rt->ic_epoch[0]) * JS_NATIVE_EPOCH_COUNT +
                                     sizeof(rt->native_ics[0]) * JS_NATIVE_IC_BLOCKS);
        if (!rt->ic_epoch)
            return -1;
        rt->native_ics = (JSNativeIC ***)(rt->ic_epoch + JS_NATIVE_EPOCH_COUNT);
#ifdef CONFIG_NATIVE_VERIFY
        /* they wrap around soon */
        memset(rt->ic_epoch, 0xff, sizeof(rt->ic_epoch[0]) * JS_NATIVE_EPOCH_COUNT);
#endif
    }
    block = rt->native_ics[i / JS_NATIVE_IC_BLOCK];
    if (!block) {
        block = js_mallocz_rt(rt, sizeof(block[0]) * JS_NATIVE_IC_BLOCK);
        if (!block)
            return -1;
        rt->native_ics[i / JS_NATIVE_IC_BLOCK] = block;
    }
    if (!block[i % JS_NATIVE_IC_BLOCK] && js_native_gen_table[i].ic_count) {
        block[i % JS_NATIVE_IC_BLOCK] =
            js_mallocz_rt(rt, sizeof(JSNativeIC) * js_native_gen_table[i].ic_count);
        if (!block[i % JS_NATIVE_IC_BLOCK])
            return -1;
    }
    return 0;
}

static void js_native_ic_free(JSRuntime *rt)
{
    int i, j;
    if (!rt->native_ics)
        return;
    for (i = 0; i < JS_NATIVE_IC_BLOCKS; i++) {
        JSNativeIC **block = rt->native_ics[i];
        if (!block)
            continue;
        for (j = 0; j < JS_NATIVE_IC_BLOCK; j++)
            js_free_rt(rt, block[j]);
        js_free_rt(rt, block);
    }
    js_free_rt(rt, rt->ic_epoch);
}

static void js_native_set(JSRuntime *rt, BOOL enable)
{
    if (!rt->native_max_lefts)
        rt->native_max_lefts = JS_NATIVE_MAX_LEFTS;
    rt->native_enabled = enable;
}

/* whether the native code that 'b' found can run now */
static inline BOOL js_native_runnable(JSRuntime *rt, const JSFunctionBytecode *b)
{
    return b->native_state == JS_NATIVE_STATE_ATTACHED && rt->native_enabled &&
        !b->has_breakpoints && !js_debugger_active(rt);
}

/* the native code of 'b' if it has some that can run now; the first time, finds it */
static no_inline const JSNativeEntry *js_native_lookup(JSRuntime *rt, JSFunctionBytecode *b,
                                                       BOOL in_loop)
{
    /* not looked up while its bytecode is not its own */
    if (b->has_breakpoints)
        return NULL;
    if (b->native_state == JS_NATIVE_STATE_UNKNOWN) {
        uint32_t len = b->byte_code_len % (countof(js_native_gen_len_filter) * 64);
        b->native_state = JS_NATIVE_STATE_NONE;
#ifdef CONFIG_NATIVE_PROFILE
        /* with native code on as well, the profile is of what the interpreter still runs */
        if (rt->native_profile)
            js_native_profile_alloc(rt, b);
#endif
        if (rt->native_enabled && (js_native_gen_len_filter[len / 64] >> (len % 64) & 1)) {
            uint64_t fp = js_native_fingerprint(rt, b);
            int lo = 0, hi = JS_NATIVE_GEN_COUNT - 1;
            while (lo <= hi) {
                int mid = (lo + hi) / 2;
                const JSNativeEntry *e = &js_native_gen_table[mid];
                if (e->fingerprint == fp) {
                    uint8_t sha[16];
                    if (e->byte_code_len == b->byte_code_len && js_native_sha(rt, b, sha) &&
                        !memcmp(sha, e->sha, sizeof(sha)) && js_native_ic_alloc(rt, mid) == 0) {
                        b->native_index = mid;
                        b->native_state = JS_NATIVE_STATE_ATTACHED;
                        rt->native_stats[0]++;
#ifdef CONFIG_NATIVE_ENV
                        if (unlikely(rt->native_trace))
                            fprintf(stderr, "native attached: %016" PRIx64 " %s\n", fp, e->name);
#endif
                    }
                    break;
                } else if (e->fingerprint < fp) {
                    lo = mid + 1;
                } else {
                    hi = mid - 1;
                }
            }
        }
    }
    if (!js_native_runnable(rt, b))
        return NULL;
#ifdef CONFIG_NATIVE_VERIFY
    if (rt->native_loop_only && !in_loop)
        return NULL;
#endif
    rt->native_stats[1]++;
    if (unlikely(++b->native_enters == 0))
        b->native_lefts = 0;
    return &js_native_gen_table[b->native_index];
}

/* native code of 'b' left it to the interpreter where it was not made to: a function
   whose native code does that often no longer runs it */
static void js_native_left(JSRuntime *rt, JSFunctionBytecode *b, const uint8_t *pc)
{
    rt->native_stats[2]++;
#ifdef CONFIG_NATIVE_ENV
    if (unlikely(rt->native_trace == 1)) {
        char buf[ATOM_GET_STR_BUF_SIZE];
        fprintf(stderr, "native left: %s at %d (%s)\n",
                JS_AtomGetStrRT(rt, buf, sizeof(buf), b->func_name),
                (int)(pc - b->byte_code_buf),
                JS_NATIVE_GEN_COUNT ? js_native_gen_table[b->native_index].name : "");
    }
#endif
    /* 255: never */
    if (b->native_lefts < 255 && ++b->native_lefts == rt->native_max_lefts &&
        rt->native_max_lefts != 255) {
        b->native_state = JS_NATIVE_STATE_NONE;
        rt->native_stats[3]++;
    }
}

#ifdef CONFIG_NATIVE_ENV
#include <unistd.h>
#include <signal.h>
#include <pthread.h>
/* For tests and profiling (CONFIG_NATIVE_ENV, which builds for use leave out): QJS_NATIVE=1
   turns native code on in every runtime, for C programs without a switch of their own;
   QJS_NATIVE_STATS, QJS_NATIVE_TRACE and QJS_NATIVE_MAX_LEFTS print the counters (and how
   often native code returned to the interpreter where it was made to, and how often it
   did not refuse to run), trace native code (=attached: only the functions that find it
   and the first time each runs it) and change when it is dropped;
   QJS_NATIVE_PROFILE_DIR makes every runtime record a profile and write it to its file there,
   p<process id>-<number of the runtime>.json, when it is freed. */

/* native code of 'b' was entered and did not refuse the frame */
static void js_native_ran(JSRuntime *rt, JSFunctionBytecode *b)
{
    rt->native_ran++;
    if (unlikely(rt->native_trace) && !b->native_ran) {
        const JSNativeEntry *e = &js_native_gen_table[b->native_index];
        b->native_ran = 1;
        fprintf(stderr, "native ran: %016" PRIx64 " %s\n", e->fingerprint, e->name);
    }
}

#ifdef CONFIG_NATIVE_PROFILE
/* The runtimes that record a profile, and the threads that made them, for those that are
   never freed: at exit, the profiles of the exiting thread's runtimes are written (as they
   are then; nothing is released), not those of other threads, which may still run scripts
   or free them meanwhile. js_native_env_lock guards both arrays. */
static pthread_mutex_t js_native_env_lock = PTHREAD_MUTEX_INITIALIZER;
static JSRuntime *js_native_env_runtimes[64];
static pthread_t js_native_env_owners[64];

/* Writes the profile to the runtime's file, which each write replaces whole: a snapshot is
   counted once, and a write that fails leaves the file as it was. */
static void js_native_env_write(JSRuntime *rt, BOOL release)
{
    const char *dir = getenv("QJS_NATIVE_PROFILE_DIR");
    char name[1024], tmp[1024 + 4];
    if (dir && rt->native_profile && rt->prof_count) {
        snprintf(name, sizeof(name), "%s/p%d-%u.json", dir, (int)getpid(), rt->prof_file);
        snprintf(tmp, sizeof(tmp), "%s.tmp", name);
        if (js_native_profile_dump(rt, tmp, release) || rename(tmp, name))
            unlink(tmp);
    }
}

static void js_native_env_atexit(void)
{
    JSRuntime *mine[countof(js_native_env_runtimes)];
    pthread_t self = pthread_self();
    size_t i, n = 0;
    pthread_mutex_lock(&js_native_env_lock);
    for (i = 0; i < countof(js_native_env_runtimes); i++) {
        if (js_native_env_runtimes[i] && pthread_equal(js_native_env_owners[i], self)) {
            mine[n++] = js_native_env_runtimes[i];
            js_native_env_runtimes[i] = NULL;
        }
    }
    pthread_mutex_unlock(&js_native_env_lock);
    for (i = 0; i < n; i++)
        js_native_env_write(mine[i], FALSE);
}

/* SIGUSR2 asks for the profiles of a process that does not exit by itself. The handler only
   counts the signal: writing is not safe in a signal handler, nor on another thread than the
   runtime's. Each runtime writes its profile (as it is then; nothing is released) on its own
   thread when it next enters a bytecode function and the count is not the one it last saw
   (js_native_env_snapshot()), so once for signals that came meanwhile; a runtime whose
   scripts are idle writes when it next runs script. */
static void js_native_env_signal(int sig)
{
    __atomic_fetch_add(&js_native_env_snapshots, 1, __ATOMIC_RELAXED);
}

static no_inline void js_native_env_snapshot(JSRuntime *rt)
{
    rt->prof_snapshots = __atomic_load_n(&js_native_env_snapshots, __ATOMIC_RELAXED);
    js_native_env_write(rt, FALSE);
}
#endif

static void js_native_env_init(JSRuntime *rt)
{
    const char *native = getenv("QJS_NATIVE"), *trace = getenv("QJS_NATIVE_TRACE");
    if (native && !strcmp(native, "1"))
        js_native_set(rt, TRUE);
    rt->native_trace = !trace ? 0 : strcmp(trace, "attached") ? 1 : 2;
#ifdef CONFIG_NATIVE_VERIFY
    rt->native_loop_always = getenv("QJS_NATIVE_LOOP_ALWAYS") != NULL;
    rt->native_loop_only = getenv("QJS_NATIVE_LOOP_ONLY") != NULL;
#endif
    if (getenv("QJS_NATIVE_MAX_LEFTS"))
        rt->native_max_lefts = atoi(getenv("QJS_NATIVE_MAX_LEFTS"));
#ifdef CONFIG_NATIVE_PROFILE
    rt->prof_snapshots = __atomic_load_n(&js_native_env_snapshots, __ATOMIC_RELAXED);
    if (getenv("QJS_NATIVE_PROFILE_DIR")) {
        static int registered;
        static uint32_t files;
        size_t i;
        rt->native_profile = TRUE;
        rt->prof_file = __atomic_fetch_add(&files, 1, __ATOMIC_RELAXED);
        if (!__sync_lock_test_and_set(&registered, 1)) {
            atexit(js_native_env_atexit);
            signal(SIGUSR2, js_native_env_signal);
        }
        pthread_mutex_lock(&js_native_env_lock);
        for (i = 0; i < countof(js_native_env_runtimes); i++) {
            if (!js_native_env_runtimes[i]) {
                js_native_env_runtimes[i] = rt;
                js_native_env_owners[i] = pthread_self();
                break;
            }
        }
        pthread_mutex_unlock(&js_native_env_lock);
        rt->prof_unlisted = i == countof(js_native_env_runtimes);
    }
#endif
}

static void js_native_env_exit(JSRuntime *rt)
{
#ifdef CONFIG_NATIVE_PROFILE
    BOOL listed = FALSE;
    size_t i;
    pthread_mutex_lock(&js_native_env_lock);
    for (i = 0; i < countof(js_native_env_runtimes); i++) {
        if (js_native_env_runtimes[i] == rt) {
            js_native_env_runtimes[i] = NULL;
            listed = TRUE;
        }
    }
    pthread_mutex_unlock(&js_native_env_lock);
    /* not if the exit took it, which wrote it */
    if (listed || rt->prof_unlisted)
        js_native_env_write(rt, TRUE);
#endif
    if (getenv("QJS_NATIVE_STATS"))
        fprintf(stderr, "native: attached=%" PRIu64 " entered=%" PRIu64 " left=%" PRIu64
                " dropped=%" PRIu64 " handed_over=%" PRIu64 " ran=%" PRIu64 "\n",
                rt->native_stats[0], rt->native_stats[1], rt->native_stats[2], rt->native_stats[3],
                rt->native_handovers, rt->native_ran);
}
#endif
