/* What the backends for macOS and iOS share: the Objective-C runtime in plain C11, and the tasks in the
 * run loop. Only faro_ui_macos.c and faro_ui_ios.c include this. */
#ifndef FARO_UI_APPLE_H
#define FARO_UI_APPLE_H

#define FARO_UI 1
#include "faro_ui.h"

#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <math.h>
#include <objc/message.h>
#include <objc/runtime.h>

extern void *objc_autoreleasePoolPush(void);
extern void objc_autoreleasePoolPop(void *pool);

typedef struct {
    unsigned long at;
    unsigned long len;
} Range;

static FaroUiTable table;
static FaroUiHandler on_event;
static void *event_env;
static FaroUiTasks tasks;
/* Rings when a task has slept enough; only while the window shows. */
static CFRunLoopTimerRef alarm_clock;

/* ---- Messages. A call needs the exact C types of the method, so there is one function for each. */

#define CALL(ret, ...) ((ret(*)(id, SEL, __VA_ARGS__))objc_msgSend)

static id cls(const char *name) {
    return (id)objc_getClass(name);
}
static id msg(id o, const char *name) {
    return ((id(*)(id, SEL))objc_msgSend)(o, sel_registerName(name));
}
static id msg_id(id o, const char *name, id a) {
    return CALL(id, id)(o, sel_registerName(name), a);
}
static void msg_int(id o, const char *name, long a) {
    CALL(void, long)(o, sel_registerName(name), a);
}
static void msg_bool(id o, const char *name, bool a) {
    CALL(void, BOOL)(o, sel_registerName(name), a);
}
static long msg_get(id o, const char *name) {
    return ((long (*)(id, SEL))objc_msgSend)(o, sel_registerName(name));
}
static bool msg_is(id o, const char *name) {
    return ((BOOL(*)(id, SEL))objc_msgSend)(o, sel_registerName(name));
}
static void msg_double(id o, const char *name, double a) {
    CALL(void, double)(o, sel_registerName(name), a);
}
static CGSize msg_size(id o, const char *name) {
    return ((CGSize(*)(id, SEL))objc_msgSend)(o, sel_registerName(name));
}
static void msg_rect(id o, const char *name, CGRect r) {
    CALL(void, CGRect)(o, sel_registerName(name), r);
}
#if defined(__x86_64__)
#define SEND_RECT objc_msgSend_stret
#else
#define SEND_RECT objc_msgSend
#endif
static CGRect msg_get_rect(id o, const char *name) {
    return ((CGRect(*)(id, SEL))SEND_RECT)(o, sel_registerName(name));
}

static id to_ns(FaroStr s) {
    id made = CALL(id, const void *, unsigned long, unsigned long)(
        msg(cls("NSString"), "alloc"), sel_registerName("initWithBytes:length:encoding:"), s.data, s.len, 4);
    return made == NULL ? msg(cls("NSString"), "string") : msg(made, "autorelease");
}

static FaroStr from_ns(id s) {
    const char *bytes = ((const char *(*)(id, SEL))objc_msgSend)(s, sel_registerName("UTF8String"));
    return bytes == NULL ? faro_str_static("", 0) : faro_str_from_bytes(bytes, strlen(bytes));
}

/* A task can have begun to sleep. */
static void set_alarm(void) {
    if (alarm_clock != NULL) {
        int64_t ns = faro_loop_next();
        CFRunLoopTimerSetNextFireDate(alarm_clock, CFAbsoluteTimeGetCurrent() + (ns < 0 ? 1e9 : (double)ns / 1e9));
    }
}

static void tell(int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (on_event != NULL) {
        (void)on_event(event_env, id, event, text, num);
    } else {
        faro_str_drop(text);
    }
    set_alarm();
}

static void run_tasks(void) {
    void *pool = objc_autoreleasePoolPush();
    if (faro_loop_turn(0)) {
        tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
    } else {
        set_alarm();
    }
    objc_autoreleasePoolPop(pool);
}

static void alarm_rings(CFRunLoopTimerRef timer, void *info) {
    (void)timer;
    (void)info;
    run_tasks();
}

static void poller_ready(CFFileDescriptorRef poller, CFOptionFlags what, void *info) {
    (void)info;
    run_tasks();
    CFFileDescriptorEnableCallBacks(poller, what);
}

static int64_t pack(CGSize s) {
    return (int64_t)ceil(s.width) << 32 | (int64_t)ceil(s.height);
}

/* Lets the tasks run while the system waits for events. */
static CFFileDescriptorRef tasks_in_loop(void) {
    /* Repeats, so that it stays good after it rings; set_alarm says when. */
    alarm_clock = CFRunLoopTimerCreate(NULL, 0, 1e9, 0, 0, alarm_rings, NULL);
    CFRunLoopAddTimer(CFRunLoopGetMain(), alarm_clock, kCFRunLoopCommonModes);
    set_alarm();
    if (tasks.poller < 0) {
        return NULL;
    }
    CFFileDescriptorRef poller = CFFileDescriptorCreate(NULL, tasks.poller, false, poller_ready, NULL);
    CFRunLoopSourceRef source = CFFileDescriptorCreateRunLoopSource(NULL, poller, 0);
    CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
    CFRelease(source);
    CFFileDescriptorEnableCallBacks(poller, kCFFileDescriptorReadCallBack);
    return poller;
}

static id control_of(int64_t id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id);
    if (slot == NULL) {
        faro_trap("ui", "no control has this number", __FILE__, (uint32_t)__LINE__);
    }
    return slot->control;
}

/* Lets the tasks run for `ms` milliseconds without the loop of the system. */
static void wait_for_tasks(int64_t ms) {
    int64_t end = faro_clock_monotonic_ns() + ms * 1000000;
    for (int64_t left = ms * 1000000; left > 0; left = end - faro_clock_monotonic_ns()) {
        if (faro_loop_turn(left)) {
            tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
        }
    }
}

static id new_class(const char *name, const char *parent) {
    return (id)objc_allocateClassPair(objc_getClass(parent), name, 0);
}

static void add_method(id class, const char *name, IMP code, const char *types) {
    class_addMethod((Class)class, sel_registerName(name), code, types);
}

static id c_ns(const char *s) {
    return to_ns(faro_str_static(s, strlen(s)));
}

#endif
