/*
 * Servo (Q96): the body of a function of generated native code that runs one instruction
 * as JS_CallInternal() runs it, for what native code leaves to the interpreter's text:
 * st->pc is after the opcode and st->sp is the interpreter's. Generated code includes it
 * after the declarator, with JS_NATIVE_OP the opcode:
 *
 *     static int nat_g_add(JSContext *ctx, JSNativeState *st)
 *     #define JS_NATIVE_OP OP_add
 *     #include "quickjs-native-op.h"
 *
 * The opcode is a constant of the function itself, so the compiler keeps only the text of
 * that instruction before it inlines anything: no function with the whole interpreter
 * text exists, whose calls would keep the helpers of JS_CallInternal() from being inlined
 * into it (see also the force_inline declarations under CONFIG_NATIVE_INCLUDE in quickjs.c).
 */
#undef SWITCH
#undef CASE
#undef DEFAULT
#undef BREAK
#undef REDISPATCH
#undef JS_POLL_INTERRUPTS_LOOP
#define CASE(op)        case op
#define DEFAULT         default
#define BREAK           goto op_done
#define REDISPATCH(op)  goto op_done
#define JS_POLL_INTERRUPTS_LOOP() do {                  \
        if (unlikely(js_poll_interrupts(ctx)))          \
            goto exception;                             \
    } while (0)
{
    JSRuntime *rt = ctx->rt;
    JSContext *caller_ctx = st->caller_ctx;
    JSFunctionBytecode *b = st->b;
    JSStackFrame *sf = st->sf;
    JSValue *var_buf = st->var_buf, *arg_buf = st->arg_buf, *stack_buf = st->stack_buf;
    JSVarRef **var_refs = st->var_refs;
    JSValue *sp = st->sp, ret_val, *pval, *call_argv;
    const uint8_t *pc = st->pc;
    JSValue this_obj = st->this_obj, new_target = st->new_target, func_obj = st->func_obj;
    JSValue *argv = st->argv;
    int argc = st->argc, i, call_argc;
    JSObject *p = JS_VALUE_GET_OBJ(func_obj);
    int opcode = JS_NATIVE_OP;
    /* native code makes the jumps, which poll for interrupts, itself: the handler must not run
       while it keeps values of the frame (JS_NATIVE_POLL) */
    _Static_assert(JS_NATIVE_OP != OP_goto && JS_NATIVE_OP != OP_if_true && JS_NATIVE_OP != OP_if_false
#if SHORT_OPCODES
                   && JS_NATIVE_OP != OP_goto8 && JS_NATIVE_OP != OP_goto16 &&
                   JS_NATIVE_OP != OP_if_true8 && JS_NATIVE_OP != OP_if_false8
#endif
                   , "a jump is not left to the interpreter's code");

    switch (opcode) {
#define JS_INTERP_OPS_PASS
#include "quickjs.c"
#undef JS_INTERP_OPS_PASS
    }
 op_done:
    st->sp = sp;
    st->pc = pc;
    return JS_NATIVE_RESUME;
 exception:
    st->sp = sp;
    st->pc = pc;
    return JS_NATIVE_EXCEPTION;
 done:
    st->sp = sp;
    st->pc = pc;
    st->ret_val = ret_val;
    return JS_NATIVE_RETURN;
 done_generator:
    abort();
}
#undef CASE
#undef DEFAULT
#undef BREAK
#undef REDISPATCH
#undef JS_POLL_INTERRUPTS_LOOP
#undef JS_NATIVE_OP
