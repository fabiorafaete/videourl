#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <time.h>
#endif
#include "quickjs.h"

typedef struct {
    uint64_t deadline_ms;
} QjsTimeoutState;

static uint64_t qjs_now_ms(void) {
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == 0) {
        return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000ULL);
    }
    return 0;
#endif
}

static int qjs_interrupt_cb(JSContext *ctx, void *opaque) {
    (void)ctx;
    QjsTimeoutState *st = (QjsTimeoutState *)opaque;
    if (!st || st->deadline_ms == 0) return 0;
    return qjs_now_ms() > st->deadline_ms ? 1 : 0;
}

static void qjs_copy_val_str(JSContext *ctx, JSValueConst val, char **out_str, size_t *out_len) {
    size_t len = 0;
    const char *s = JS_ToCStringLen(ctx, &len, val);
    if (!s) {
        *out_str = NULL;
        *out_len = 0;
        return;
    }
    char *buf = (char *)malloc(len + 1);
    if (buf) {
        memcpy(buf, s, len);
        buf[len] = '\0';
        *out_str = buf;
        *out_len = len;
    } else {
        *out_str = NULL;
        *out_len = 0;
    }
    JS_FreeCString(ctx, s);
}

int qjs_eval_str(const char *code, size_t code_len,
                 size_t mem_limit, size_t stack_limit, int timeout_ms,
                 char **out_str, size_t *out_len) {
    if (!out_str || !out_len) return 0;
    *out_str = NULL;
    *out_len = 0;
    if (!code || code_len == 0) return 0;

    JSRuntime *rt = JS_NewRuntime();
    if (!rt) return 0;

    if (mem_limit > 0) JS_SetMemoryLimit(rt, mem_limit);
    if (stack_limit > 0) JS_SetMaxStackSize(rt, stack_limit);

    QjsTimeoutState tstate;
    tstate.deadline_ms = (timeout_ms > 0) ? (qjs_now_ms() + (uint64_t)timeout_ms) : 0;
    if (tstate.deadline_ms > 0) {
        JS_SetInterruptHandler(rt, qjs_interrupt_cb, &tstate);
    }

    JSContext *ctx = JS_NewContext(rt);
    if (!ctx) {
        JS_FreeRuntime(rt);
        return 0;
    }

    JSValue val = JS_Eval(ctx, code, code_len, "<eval>", JS_EVAL_TYPE_GLOBAL);
    int ok = 1;
    if (JS_IsException(val)) {
        ok = 0;
        JSValue exc = JS_GetException(ctx);
        qjs_copy_val_str(ctx, exc, out_str, out_len);
        JS_FreeValue(ctx, exc);
    } else {
        qjs_copy_val_str(ctx, val, out_str, out_len);
    }

    JS_FreeValue(ctx, val);
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);
    return ok;
}

void qjs_free_str(char *p) {
    if (p) free(p);
}
