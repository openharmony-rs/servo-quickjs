/* qjsmain FILE: evaluates one script and prints the value of its last expression. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "quickjs.h"

int main(int argc, char **argv)
{
    FILE *f = argc > 1 ? fopen(argv[1], "rb") : NULL;
    if (!f) {
        return 2;
    }
    fseek(f, 0, SEEK_END);
    long len = ftell(f);
    fseek(f, 0, SEEK_SET);
    char *src = malloc(len + 1);
    if (fread(src, 1, len, f) != (size_t)len) {
        return 2;
    }
    src[len] = 0;
    fclose(f);
    JSRuntime *rt = JS_NewRuntime();
    JSContext *ctx = JS_NewContext(rt);
    JSValue v = JS_Eval(ctx, src, len, argv[1], JS_EVAL_TYPE_GLOBAL);
    int failed = JS_IsException(v);
    if (failed) {
        JS_FreeValue(ctx, v);
        v = JS_GetException(ctx);
    }
    const char *s = JS_ToCString(ctx, v);
    printf("%s%s\n", failed ? "exception: " : "", s ? s : "?");
    JS_FreeCString(ctx, s);
    JS_FreeValue(ctx, v);
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);
    free(src);
    return failed;
}
