/* What the macOS part of std/ui does with an input method, with many controls, and with a window that
 * closes. The window shows for a moment only
 * with FARO_UI_SHOW=1. */
#include "../../runtime/faro_ui_macos.c"

#include <stdio.h>

static int n_text;
static int n_submitted;
static char last[64];

static FaroUnit heard(void *env, int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)env;
    (void)id;
    (void)num;
    if (event == FARO_UI_E_TEXT) {
        n_text++;
        size_t n = text.len < sizeof(last) - 1 ? text.len : sizeof(last) - 1;
        memcpy(last, text.data, n);
        last[n] = 0;
    } else if (event == FARO_UI_E_SUBMITTED) {
        n_submitted++;
    }
    faro_str_drop(text);
    return (FaroUnit){0};
}

static void check(bool ok, const char *what) {
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    if (!ok) {
        exit(1);
    }
}

static FaroStr c(const char *s) {
    return faro_str_static(s, strlen(s));
}

static bool shows(int64_t id, const char *want) {
    FaroStr have = faro_ui_text_of(id, FARO_UI_P_TEXT);
    bool ok = have.len == strlen(want) && memcmp(have.data, want, have.len) == 0;
    faro_str_drop(have);
    return ok;
}

/* What an input method does with the letters that are not finished yet. */
static void mark(id editor, const char *text) {
    Range at = {strlen(text), 0};
    Range all = {0x7FFFFFFFFFFFFFFF, 0};
    CALL(void, id, Range, Range)(editor, sel_registerName("setMarkedText:selectedRange:replacementRange:"), c_ns(text), at, all);
}

static void finish(id editor, const char *text) {
    Range all = {0x7FFFFFFFFFFFFFFF, 0};
    CALL(void, id, Range)(editor, sel_registerName("insertText:replacementRange:"), c_ns(text), all);
}

static id focus(int64_t id_) {
    id v = control_of(id_);
    CALL(BOOL, id)(window, sel_registerName("makeFirstResponder:"), v);
    return msg(v, "currentEditor");
}

static void test_composing(void) {
    faro_ui_create(1, FARO_UI_FIELD, 0);
    faro_ui_create(2, FARO_UI_FIELD, 0);
    faro_ui_place(1, 10, 10, 200, 24);
    faro_ui_place(2, 10, 50, 200, 24);
    id editor = focus(1);
    check(editor != NULL, "a field gets the keyboard");
    mark(editor, "ni");
    mark(editor, "nihao");
    check(is_composing(control_of(1)) && n_text == 0, "unfinished letters are no event");
    faro_ui_set_text(1, FARO_UI_P_TEXT, c("other"));
    check(is_composing(control_of(1)) && shows(1, "nihao"), "the program cannot break them off");
    finish(editor, "你好");
    check(!is_composing(control_of(1)) && n_text == 1 && strcmp(last, "你好") == 0, "the finished word is one event");
    faro_ui_set_text(1, FARO_UI_P_TEXT, c("你好吗"));
    check(shows(1, "你好吗") && focus(1) != NULL, "after that the program can write again");
    n_text = 0;
    mark(focus(1), "a");
    (void)focus(2);
    check(!is_composing(control_of(1)) && n_text == 1, "leaving the field finishes the word");
    finish(focus(2), "x");
    CALL(void, SEL)(focus(2), sel_registerName("doCommandBySelector:"), sel_registerName("insertNewline:"));
    check(n_submitted == 1 && shows(2, "x"), "Enter in a field is an event");
    faro_ui_remove(1);
    faro_ui_remove(2);
}

extern id objc_initWeak(id *place, id object);
extern id objc_loadWeak(id *place);

/* The memory in use says less: AppKit keeps notes of its own about each control in the parent view,
 * about 500 bytes, until that view goes. A plain `addSubview:` and `removeFromSuperview` do the same. */
static void test_many(void) {
    enum { N = 10000 };
    static id seen[N];
    for (int64_t i = 0; i < N; i++) {
        void *pool = objc_autoreleasePoolPush();
        int64_t id_ = i + 100;
        faro_ui_create(id_, i % 5, 0);
        objc_initWeak(&seen[i], control_of(id_));
        faro_ui_set_text(id_, i % 5 == FARO_UI_SCROLL ? FARO_UI_P_LABEL : FARO_UI_P_TEXT, c("text"));
        faro_ui_set_num(id_, FARO_UI_P_TONE, i % 4);
        faro_ui_place(id_, 0, 0, 100, 20);
        faro_ui_remove(id_);
        objc_autoreleasePoolPop(pool);
    }
    /* What waits for the end of an event. */
    (void)CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0, false);
    int alive = 0;
    void *pool = objc_autoreleasePoolPush();
    for (int i = 0; i < N; i++) {
        alive += objc_loadWeak(&seen[i]) != NULL;
    }
    objc_autoreleasePoolPop(pool);
    check(faro_ui_count() == 0 && alive == 0, "10000 controls that are removed are gone");
}

static void press_later(CFRunLoopTimerRef timer, void *info) {
    (void)timer;
    (void)info;
    msg_id(msg(cls("NSApplication"), "sharedApplication"), "terminate:", NULL);
}

static void test_quit(void) {
    CFRunLoopTimerRef timer = CFRunLoopTimerCreate(NULL, CFAbsoluteTimeGetCurrent() + 0.2, 0, 0, 0, press_later, NULL);
    CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopCommonModes);
    CFRelease(timer);
    faro_ui_loop();
    check(true, "Quit closes the window and the program goes on");
}

int main(void) {
    faro_ui_open(c("Test"), 300, 200, heard, NULL);
    test_composing();
    test_many();
    if (getenv("FARO_UI_SHOW") != NULL) {
        test_quit();
    }
    faro_ui_close();
    return 0;
}
