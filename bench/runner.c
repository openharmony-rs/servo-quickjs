/*
 * Benchmark runner: evaluates scripts and calls global functions in one fresh process, and
 * prints one JSON object with the user-mode instructions, cycles and CPU time of each phase,
 * the heap counters at the end and the workload's result.
 *
 * runner [-D name=string] [-N name=number] [--from-bytecode] [--result function]
 *        (file.js | -c function)...
 *
 * Each file is a phase "compile:<file>" and a phase "eval:<file>"; with --from-bytecode the
 * compiled script is written out and freed first, and reading it back is a phase "read:<file>".
 * Each -c is a phase "call:<function>". Jobs and the timers of a workload prelude
 * (__runOneTimer) are drained inside the phase that queued them. The function named by
 * --result is called after the last phase, outside every phase.
 *
 * Uses only the public quickjs.h API, so it builds against an older engine too. With
 * CONFIG_DEBUGGER, for the tests of native code (tools/qjs-native/check.py), __breakpoint(f, pc,
 * values) sets a breakpoint at offset pc of f's code that, when it is hit, reads every variable of
 * every frame as a debugger does, sets every argument and local whose name the object values has
 * (if given) to its value there, and clears itself; it returns whether an instruction starts there.
 * With CONFIG_NATIVE, for the same tests, QJS_NATIVE_KERNELS=1 turns the native kernels (Q86) on,
 * and with QJS_NATIVE_STATS the number of times a kernel ran is printed on stderr. With
 * RUNNER_TESTS, which those tests define for every build, __interrupt(f, g) calls g with an
 * interrupt handler that calls f (not while f runs) and returns what f returns as an int (1 ends
 * the script, a negative number leaves the interrupt for the next poll, Q36; an exception in f
 * ends the script); it returns what g returns or, if g threw or was ended, the exception and its
 * stack as a string; __snapshot() raises SIGUSR2 where a handler takes it, as a profiling build
 * of the tier with QJS_NATIVE_PROFILE_DIR does, which then writes its profile.
 */
#define _GNU_SOURCE
#include <inttypes.h>
#include <linux/perf_event.h>
#include <malloc.h>
#include <pthread.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#include "quickjs.h"

#define MALLOC_OVERHEAD 8

static size_t heap_peak;

/* The engine's default allocator, with the peak of its accounted size recorded. */
static void *bench_malloc(JSMallocState *s, size_t size)
{
    void *ptr;
    if (size == 0 || s->malloc_size + size > s->malloc_limit)
        return NULL;
    ptr = malloc(size);
    if (!ptr)
        return NULL;
    s->malloc_count++;
    s->malloc_size += malloc_usable_size(ptr) + MALLOC_OVERHEAD;
    if (s->malloc_size > heap_peak)
        heap_peak = s->malloc_size;
    return ptr;
}

static void bench_free(JSMallocState *s, void *ptr)
{
    if (!ptr)
        return;
    s->malloc_count--;
    s->malloc_size -= malloc_usable_size(ptr) + MALLOC_OVERHEAD;
    free(ptr);
}

static void *bench_realloc(JSMallocState *s, void *ptr, size_t size)
{
    size_t old_size;
    if (!ptr)
        return bench_malloc(s, size);
    old_size = malloc_usable_size(ptr);
    if (size == 0) {
        s->malloc_count--;
        s->malloc_size -= old_size + MALLOC_OVERHEAD;
        free(ptr);
        return NULL;
    }
    if (s->malloc_size + size - old_size > s->malloc_limit)
        return NULL;
    ptr = realloc(ptr, size);
    if (!ptr)
        return NULL;
    s->malloc_size += malloc_usable_size(ptr) - old_size;
    if (s->malloc_size > heap_peak)
        heap_peak = s->malloc_size;
    return ptr;
}

static size_t bench_usable_size(const void *ptr)
{
    return malloc_usable_size((void *)ptr);
}

static const JSMallocFunctions bench_malloc_functions = {
    bench_malloc,
    bench_free,
    bench_realloc,
    bench_usable_size,
};

typedef struct {
    uint64_t instructions, cycles, cpu_ns;
} Sample;

typedef struct {
    char name[160];
    Sample cost;
} Phase;

static int perf_fd = -1, perf_cycles;
static Phase phases[64];
static int phase_count;

static void perf_init(void)
{
    struct perf_event_attr a;
    memset(&a, 0, sizeof(a));
    a.size = sizeof(a);
    a.type = PERF_TYPE_HARDWARE;
    a.config = PERF_COUNT_HW_INSTRUCTIONS;
    a.exclude_kernel = 1;
    a.exclude_hv = 1;
    a.read_format = PERF_FORMAT_GROUP;
    perf_fd = (int)syscall(SYS_perf_event_open, &a, 0, -1, -1, 0);
    if (perf_fd < 0)
        return;
    a.config = PERF_COUNT_HW_CPU_CYCLES;
    perf_cycles = syscall(SYS_perf_event_open, &a, 0, -1, perf_fd, 0) >= 0;
}

static void sample(Sample *s)
{
    struct timespec ts;
    uint64_t buf[3] = { 0, 0, 0 };
    if (perf_fd >= 0 && read(perf_fd, buf, sizeof(buf)) < (ssize_t)(2 * sizeof(uint64_t)))
        buf[1] = buf[2] = 0;
    s->instructions = buf[1];
    s->cycles = buf[2];
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts);
    s->cpu_ns = (uint64_t)ts.tv_sec * 1000000000u + ts.tv_nsec;
}

static void end_phase(const char *kind, const char *what, const Sample *start)
{
    Sample end;
    Phase *p;
    sample(&end);
    if (phase_count == (int)(sizeof(phases) / sizeof(phases[0]))) {
        fprintf(stderr, "too many phases\n");
        exit(2);
    }
    p = &phases[phase_count++];
    snprintf(p->name, sizeof(p->name), "%s:%s", kind, what);
    p->cost.instructions = end.instructions - start->instructions;
    p->cost.cycles = end.cycles - start->cycles;
    p->cost.cpu_ns = end.cpu_ns - start->cpu_ns;
}

static JSValue js_log(JSContext *ctx, JSValueConst this_val, int argc, JSValueConst *argv)
{
    int i;
    for (i = 0; i < argc; i++) {
        const char *s = JS_ToCString(ctx, argv[i]);
        if (!s)
            return JS_EXCEPTION;
        fputs(s, stderr);
        fputc(i + 1 < argc ? ' ' : '\n', stderr);
        JS_FreeCString(ctx, s);
    }
    return JS_UNDEFINED;
}

#ifdef CONFIG_DEBUGGER
/* the values of the last __breakpoint, until it is hit */
static JSValue breakpoint_values;

static int read_frames(JSContext *ctx, JSValueConst script, uint32_t pc, void *opaque)
{
    JSStackFrame *sf;
    for (sf = JS_GetCurrentFrame(JS_GetRuntime(ctx)); sf; sf = JS_GetOlderFrame(sf)) {
        JSScriptInfo info;
        JSScriptVariable var;
        JSValue v;
        int i;
        if (JS_GetScriptInfo(JS_GetFrameScript(sf), &info) < 0)
            continue;
        for (i = 0; i < info.arg_count + info.var_count; i++) {
            JSVariableKind kind = i < info.arg_count ? JS_VARIABLE_ARG : JS_VARIABLE_LOCAL;
            int idx = kind == JS_VARIABLE_ARG ? i : i - info.arg_count;
            if (!JS_GetFrameVariable(ctx, sf, kind, idx, &v))
                JS_FreeValue(ctx, v);
            if (!JS_IsObject(breakpoint_values) || JS_GetScriptVariable(JS_GetFrameScript(sf), kind, idx, &var) < 0 ||
                var.name == JS_ATOM_NULL)
                continue;
            v = JS_GetProperty(ctx, breakpoint_values, var.name);
            if (!JS_IsUndefined(v))
                JS_SetFrameVariable(ctx, sf, kind, idx, v);
        }
    }
    JS_FreeValue(ctx, breakpoint_values);
    breakpoint_values = JS_UNDEFINED;
    JS_ClearBreakpoint(JS_GetRuntime(ctx), script, pc);
    return 0;
}

static JSValue js_breakpoint(JSContext *ctx, JSValueConst this_val, int argc, JSValueConst *argv)
{
    uint32_t pc;
    if (JS_ToUint32(ctx, &pc, argv[1]))
        return JS_EXCEPTION;
    JS_FreeValue(ctx, breakpoint_values);
    breakpoint_values = JS_DupValue(ctx, argv[2]);
    JS_SetBreakpointHandler(JS_GetRuntime(ctx), read_frames, NULL);
    return JS_NewBool(ctx, JS_SetBreakpoint(ctx, JS_GetFunctionScript(argv[0]), pc) == 0);
}
#endif

#ifdef RUNNER_TESTS
/* the function that the interrupt handler calls, and whether it runs */
static JSValueConst interrupt_function;
static int interrupt_running;

static int interrupt_handler(JSRuntime *rt, void *opaque)
{
    JSContext *ctx = opaque;
    JSValue r;
    int32_t ret = 0;
    if (interrupt_running)
        return 0;
    interrupt_running = 1;
    r = JS_Call(ctx, interrupt_function, JS_UNDEFINED, 0, NULL);
    interrupt_running = 0;
    if (JS_IsException(r)) {
        JS_FreeValue(ctx, JS_GetException(ctx));
        return 1;
    }
    if (JS_ToInt32(ctx, &ret, r)) {
        JS_FreeValue(ctx, JS_GetException(ctx));
        ret = 1;
    }
    JS_FreeValue(ctx, r);
    return ret;
}

static JSValue js_interrupt(JSContext *ctx, JSValueConst this_val, int argc, JSValueConst *argv)
{
    JSValue r, e, stack;
    const char *s, *ss;
    char *buf;
    interrupt_function = argv[0];
    JS_SetInterruptHandler(JS_GetRuntime(ctx), interrupt_handler, ctx);
    r = JS_Call(ctx, argv[1], JS_UNDEFINED, 0, NULL);
    JS_SetInterruptHandler(JS_GetRuntime(ctx), NULL, NULL);
    if (!JS_IsException(r))
        return r;
    e = JS_GetException(ctx);
    stack = JS_GetPropertyStr(ctx, e, "stack");
    s = JS_ToCString(ctx, e);
    ss = JS_ToCString(ctx, stack);
    buf = malloc(strlen(s ? s : "?") + strlen(ss ? ss : "?") + 2);
    sprintf(buf, "%s\n%s", s ? s : "?", ss ? ss : "?");
    r = JS_NewString(ctx, buf);
    free(buf);
    JS_FreeCString(ctx, s);
    JS_FreeCString(ctx, ss);
    JS_FreeValue(ctx, stack);
    JS_FreeValue(ctx, e);
    return r;
}

static JSValue js_snapshot(JSContext *ctx, JSValueConst this_val, int argc, JSValueConst *argv)
{
    struct sigaction sa;
    if (sigaction(SIGUSR2, NULL, &sa) == 0 && sa.sa_handler != SIG_DFL && sa.sa_handler != SIG_IGN)
        raise(SIGUSR2);
    return JS_UNDEFINED;
}
#endif

/* A clock that advances by a fixed step per reading, and a seeded Math.random. */
static const char host_prelude[] =
    "(function (g) {\n"
    "    var ticks = 0;\n"
    "    function now() { return ++ticks / 64; }\n"
    "    g.performance = { now: now };\n"
    "    Date.now = function () { return 1767225600000 + Math.floor(now()); };\n"
    "    var rs = 0x2545f491;\n"
    "    Math.random = function () {\n"
    "        rs ^= rs << 13; rs ^= rs >>> 17; rs ^= rs << 5;\n"
    "        return (rs >>> 0) / 4294967296;\n"
    "    };\n"
    "})(globalThis);\n";

static int report(JSContext *ctx, const char *what)
{
    JSValue e = JS_GetException(ctx);
    const char *s = JS_ToCString(ctx, e);
    JSValue st = JS_GetPropertyStr(ctx, e, "stack");
    const char *ss = JS_ToCString(ctx, st);
    fprintf(stderr, "exception in %s: %s\n%s\n", what, s ? s : "?", ss ? ss : "");
    JS_FreeCString(ctx, s);
    JS_FreeCString(ctx, ss);
    JS_FreeValue(ctx, st);
    JS_FreeValue(ctx, e);
    return 1;
}

static int drain(JSRuntime *rt, JSContext *ctx)
{
    JSContext *c;
    JSValue g = JS_GetGlobalObject(ctx), f = JS_GetPropertyStr(ctx, g, "__runOneTimer"), r;
    int rc = 0, more = 1;
    while (more && !rc) {
        for (;;) {
            int j = JS_ExecutePendingJob(rt, &c);
            if (j < 0)
                rc = report(c, "job");
            if (j <= 0)
                break;
        }
        more = 0;
        if (!rc && JS_IsFunction(ctx, f)) {
            r = JS_Call(ctx, f, g, 0, NULL);
            if (JS_IsException(r))
                rc = report(ctx, "__runOneTimer");
            else
                more = JS_ToBool(ctx, r);
            JS_FreeValue(ctx, r);
        }
    }
    JS_FreeValue(ctx, f);
    JS_FreeValue(ctx, g);
    return rc;
}

static char *load(const char *path, size_t *plen)
{
    FILE *f = fopen(path, "rb");
    char *buf;
    long n;
    if (!f)
        return NULL;
    fseek(f, 0, SEEK_END);
    n = ftell(f);
    fseek(f, 0, SEEK_SET);
    buf = malloc(n + 1);
    if (fread(buf, 1, n, f) != (size_t)n) {
        fclose(f);
        free(buf);
        return NULL;
    }
    buf[n] = 0;
    fclose(f);
    *plen = n;
    return buf;
}

static int run_file(JSRuntime *rt, JSContext *ctx, const char *path, int from_bytecode)
{
    Sample start;
    size_t len;
    JSValue v;
    int rc;
    char *src = load(path, &len);
    if (!src) {
        fprintf(stderr, "cannot read %s\n", path);
        return 2;
    }
    sample(&start);
    v = JS_Eval(ctx, src, len, path, JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY);
    end_phase("compile", path, &start);
    free(src);
    if (!JS_IsException(v) && from_bytecode) {
        size_t size;
        uint8_t *bytecode = JS_WriteObject(ctx, &size, v, JS_WRITE_OBJ_BYTECODE);
        JS_FreeValue(ctx, v);
        if (!bytecode)
            return report(ctx, path);
        JS_RunGC(rt);
        sample(&start);
        v = JS_ReadObject(ctx, bytecode, size, JS_READ_OBJ_BYTECODE);
        end_phase("read", path, &start);
        js_free(ctx, bytecode);
    }
    if (JS_IsException(v))
        return report(ctx, path);
    sample(&start);
    v = JS_EvalFunction(ctx, v);
    rc = JS_IsException(v) ? report(ctx, path) : drain(rt, ctx);
    end_phase("eval", path, &start);
    JS_FreeValue(ctx, v);
    return rc;
}

static int run_call(JSRuntime *rt, JSContext *ctx, JSValueConst global, const char *name)
{
    Sample start;
    JSValue f = JS_GetPropertyStr(ctx, global, name), v;
    int rc;
    sample(&start);
    v = JS_Call(ctx, f, global, 0, NULL);
    rc = JS_IsException(v) ? report(ctx, name) : drain(rt, ctx);
    end_phase("call", name, &start);
    JS_FreeValue(ctx, v);
    JS_FreeValue(ctx, f);
    return rc;
}

static void print_json_string(const char *s)
{
    putchar('"');
    for (; *s; s++) {
        unsigned char c = (unsigned char)*s;
        if (c == '"' || c == '\\')
            printf("\\%c", c);
        else if (c < 0x20)
            printf("\\u%04x", c);
        else
            putchar(c);
    }
    putchar('"');
}

static void print_results(JSRuntime *rt, const char *result)
{
    JSMemoryUsage mu;
    int i;
    JS_ComputeMemoryUsage(rt, &mu);
    printf("{\"counter\": \"%s\", \"phases\": [", perf_fd < 0 ? "none" : perf_cycles ? "perf" : "perf-instructions");
    for (i = 0; i < phase_count; i++) {
        printf("%s{\"name\": ", i ? ", " : "");
        print_json_string(phases[i].name);
        printf(", \"instructions\": %" PRIu64 ", \"cycles\": %" PRIu64 ", \"cpu_ns\": %" PRIu64 "}",
               phases[i].cost.instructions, phases[i].cost.cycles, phases[i].cost.cpu_ns);
    }
    printf("], \"memory\": {\"heap_peak\": %zu, \"heap_end\": %" PRId64 ", \"objects\": %" PRId64
           ", \"shapes\": %" PRId64 ", \"atoms\": %" PRId64 ", \"strings\": %" PRId64 ", \"functions\": %" PRId64
           ", \"bytecode_size\": %" PRId64 "}, \"result\": ",
           heap_peak, mu.malloc_size, mu.obj_count, mu.shape_count, mu.atom_count, mu.str_count, mu.js_func_count,
           mu.js_func_code_size);
    print_json_string(result ? result : "");
    printf("}\n");
}

static int run(int argc, char **argv)
{
    JSRuntime *rt = JS_NewRuntime2(&bench_malloc_functions, NULL);
    JSContext *ctx = JS_NewContext(rt);
    JSValue global = JS_GetGlobalObject(ctx), v, o;
    const char *result_function = NULL;
    char *result = NULL;
    int i, rc = 0, from_bytecode = 0;

    JS_SetMaxStackSize(rt, 4 * 1024 * 1024);
#ifdef CONFIG_NATIVE
    if (getenv("QJS_NATIVE_KERNELS") && !strcmp(getenv("QJS_NATIVE_KERNELS"), "1"))
        JS_SetNativeKernels(rt, 1);
#endif
    o = JS_NewObject(ctx);
    JS_SetPropertyStr(ctx, o, "log", JS_NewCFunction(ctx, js_log, "log", 1));
    JS_SetPropertyStr(ctx, o, "warn", JS_NewCFunction(ctx, js_log, "warn", 1));
    JS_SetPropertyStr(ctx, o, "error", JS_NewCFunction(ctx, js_log, "error", 1));
    JS_SetPropertyStr(ctx, global, "console", o);
#ifdef CONFIG_DEBUGGER
    JS_SetPropertyStr(ctx, global, "__breakpoint", JS_NewCFunction(ctx, js_breakpoint, "__breakpoint", 3));
#endif
#ifdef RUNNER_TESTS
    JS_SetPropertyStr(ctx, global, "__interrupt", JS_NewCFunction(ctx, js_interrupt, "__interrupt", 2));
    JS_SetPropertyStr(ctx, global, "__snapshot", JS_NewCFunction(ctx, js_snapshot, "__snapshot", 0));
#endif
    v = JS_Eval(ctx, host_prelude, sizeof(host_prelude) - 1, "<host>", JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(v))
        return report(ctx, "<host>");
    JS_FreeValue(ctx, v);
    for (i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--from-bytecode"))
            from_bytecode = 1;
        else if (!strcmp(argv[i], "--result") && i + 1 < argc)
            result_function = argv[++i];
        else if (!strcmp(argv[i], "-D") || !strcmp(argv[i], "-N") || !strcmp(argv[i], "-c"))
            i++;
    }
    perf_init();
    for (i = 1; i < argc && !rc; i++) {
        if (!strcmp(argv[i], "--from-bytecode")) {
            continue;
        } else if (!strcmp(argv[i], "--result")) {
            i++;
        } else if ((!strcmp(argv[i], "-D") || !strcmp(argv[i], "-N")) && i + 1 < argc) {
            char *eq = strchr(argv[i + 1], '=');
            if (!eq)
                return 2;
            *eq = 0;
            JS_SetPropertyStr(ctx, global, argv[i + 1],
                              argv[i][1] == 'D' ? JS_NewString(ctx, eq + 1) : JS_NewFloat64(ctx, atof(eq + 1)));
            i++;
        } else if (!strcmp(argv[i], "-c") && i + 1 < argc) {
            rc = run_call(rt, ctx, global, argv[++i]);
        } else if (argv[i][0] == '-') {
            fprintf(stderr, "unknown option %s\n", argv[i]);
            return 2;
        } else {
            rc = run_file(rt, ctx, argv[i], from_bytecode);
        }
    }
    if (!rc && result_function) {
        JSValue f = JS_GetPropertyStr(ctx, global, result_function);
        v = JS_Call(ctx, f, global, 0, NULL);
        if (JS_IsException(v)) {
            rc = report(ctx, result_function);
        } else {
            const char *s = JS_ToCString(ctx, v);
            result = s ? strdup(s) : NULL;
            JS_FreeCString(ctx, s);
        }
        JS_FreeValue(ctx, v);
        JS_FreeValue(ctx, f);
    }
    if (!rc)
        print_results(rt, result);
    free(result);
#ifdef CONFIG_DEBUGGER
    JS_FreeValue(ctx, breakpoint_values);
#endif
#ifdef CONFIG_NATIVE
    if (getenv("QJS_NATIVE_STATS"))
        fprintf(stderr, "native kernels: runs=%" PRIu64 "\n", JS_GetNativeKernelRuns(rt));
#endif
    JS_FreeValue(ctx, global);
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);
    return rc;
}

struct run_args {
    int argc;
    char **argv;
    int rc;
};

static void *run_thread(void *opaque)
{
    struct run_args *a = opaque;
    a->rc = run(a->argc, a->argv);
    return NULL;
}

/* The engine runs on a thread, whose stack is mapped memory: on arm64 Linux with 48-bit addresses
   the main thread's stack is above the 47 bits of a NaN-boxed value, and mapped memory is below
   them in the legacy layout (setarch -L). */
int main(int argc, char **argv)
{
    struct run_args a = { argc, argv, 2 };
    pthread_attr_t attr;
    pthread_t thread;

    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, 16 * 1024 * 1024);
    if (pthread_create(&thread, &attr, run_thread, &a)) {
        perror("pthread_create");
        return 2;
    }
    pthread_join(thread, NULL);
    return a.rc;
}
