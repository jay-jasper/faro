/* What the part of std/ui for this system does with an input method, with many controls, and with a
 * window that closes. The window shows for a moment only with FARO_UI_SHOW=1. */
#ifdef __APPLE__
#include "../../runtime/faro_ui_macos.c"
#elif defined(_WIN32)
#include "../../runtime/faro_ui_win32.c"
#else
#include "../../runtime/faro_ui_gtk.c"
#endif

#include <stdio.h>

static int n_text;
static int n_submitted;
static int n_again;
static int n_slept;
static int n_heard;
static int64_t scrolled_to = -1;
static char last[64];
static bool was_visible;

static FaroStr c(const char *s) {
    return faro_str_static(s, strlen(s));
}

static FaroUnit heard(void *env, int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)env;
    (void)id;
    if (event == FARO_UI_E_TEXT) {
        n_text++;
        size_t n = text.len < sizeof(last) - 1 ? text.len : sizeof(last) - 1;
        memcpy(last, text.data, n);
        last[n] = 0;
    } else if (event == FARO_UI_E_SUBMITTED) {
        n_submitted++;
    } else if (event == FARO_UI_E_AGAIN) {
        n_again++;
    } else if (event == FARO_UI_E_SCROLLED) {
        scrolled_to = num;
    }
    faro_str_drop(text);
    return (FaroUnit){0};
}

/* A task that waits twice for a short time, and then for longer than the window is there. */
static FaroUnit sleeps(void *env, int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)env;
    (void)id;
    (void)event;
    (void)num;
    faro_str_drop(text);
    for (int i = 0; i < 2; i++) {
        faro_clock_sleep_ms(50);
        n_slept++;
    }
    faro_clock_sleep_ms(3600000);
    n_slept = -n_slept;
    return (FaroUnit){0};
}

/* A task that waits for the network, and one that makes it wait. */
static int32_t server;

static FaroUnit listens(void *env, int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)env;
    (void)id;
    (void)event;
    (void)num;
    faro_str_drop(text);
    int32_t peer = -1;
    int32_t err = 0;
    if (faro_net_tcp_accept(server, &peer, &err)) {
        FaroStr got = faro_str_static("", 0);
        if (faro_net_tcp_read(peer, 64, &got, &err)) {
            n_heard = (int)got.len;
        }
        faro_str_drop(got);
        faro_net_tcp_close(peer);
    }
    return (FaroUnit){0};
}

static FaroUnit speaks(void *env, int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)env;
    (void)id;
    (void)event;
    (void)num;
    faro_str_drop(text);
    int32_t peer = -1;
    int32_t err = 0;
    int64_t sent = 0;
    faro_clock_sleep_ms(50);
    if (faro_net_tcp_connect(faro_str_static("127.0.0.1", 9), faro_net_tcp_local_port(server), &peer, &err)) {
        faro_clock_sleep_ms(50);
        (void)faro_net_tcp_write(peer, faro_str_static("hello", 5), &sent, &err);
        /* Nothing but the network wakes the window until the other task is done. */
        faro_clock_sleep_ms(3600000);
        faro_net_tcp_close(peer);
    }
    return (FaroUnit){0};
}

static int n_looks;

/* The first picture of a window can take longer than the task sleeps. A task that never goes on fails after 20 s. */
/* What happens in other windows while the first one shows. */
static int n_panes;
static int n_closed;
static bool has_panes;

static FaroUnit pane_heard(void *env, int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)env;
    (void)num;
    faro_str_drop(text);
    int64_t base = id >> 32 << 32;
    if (event == FARO_UI_E_PRESSED || event == FARO_UI_E_CLOSED) {
        /* The first one goes with the button that a person presses in it. */
        faro_ui_remove(base + 1);
        faro_ui_less(base >> 32);
        n_closed++;
    }
    return (FaroUnit){0};
}

static int64_t open_pane(void) {
    int64_t number = faro_ui_more(c("More"), 200, 100, pane_heard, NULL);
    faro_ui_create((number << 32) + 1, FARO_UI_BUTTON, 0);
    faro_ui_set_text((number << 32) + 1, FARO_UI_P_TEXT, c("Close"));
    faro_ui_place((number << 32) + 1, 10, 10, 100, 26);
    n_panes++;
    return number;
}

static bool can_quit(void) {
    if (has_panes && n_panes < 4) {
        int64_t number = open_pane();
        if (n_panes == 3) {
            faro_ui_poke((number << 32) + 1, FARO_UI_E_PRESSED, c(""), 0);
        } else if (n_panes == 4) {
            faro_ui_poke(number << 32, FARO_UI_E_CLOSED, c(""), 0);
        }
        return false;
    }
    n_looks++;
    return n_slept >= 2 || n_heard > 0 || n_looks == 40;
}

static void check(bool ok, const char *what) {
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    if (!ok) {
        exit(1);
    }
}

static bool shows(int64_t id, const char *want) {
    FaroStr have = faro_ui_text_of(id, FARO_UI_P_TEXT);
    bool ok = have.len == strlen(want) && memcmp(have.data, want, have.len) == 0;
    faro_str_drop(have);
    return ok;
}

#ifdef __APPLE__

static id editor(int64_t id_) {
    return editor_of(control_of(id_), faro_ui_slot(&table, id_)->kind);
}

static bool composing(int64_t id_) {
    return is_composing(editor(id_));
}

/* What an input method does with the letters that are not finished yet. */
static void mark(int64_t id_, const char *text) {
    Range at = {strlen(text), 0};
    Range all = {0x7FFFFFFFFFFFFFFF, 0};
    CALL(void, id, Range, Range)(editor(id_), sel_registerName("setMarkedText:selectedRange:replacementRange:"), c_ns(text), at, all);
}

static void finish(int64_t id_, const char *text) {
    Range all = {0x7FFFFFFFFFFFFFFF, 0};
    CALL(void, id, Range)(editor(id_), sel_registerName("insertText:replacementRange:"), c_ns(text), all);
}

static bool focus(int64_t id_) {
    bool is_area = faro_ui_slot(&table, id_)->kind == FARO_UI_AREA;
    bool ok = CALL(BOOL, id)(window, sel_registerName("makeFirstResponder:"), is_area ? editor(id_) : control_of(id_));
    return ok && editor(id_) != NULL;
}

static void press_enter(int64_t id_) {
    CALL(void, SEL)(editor(id_), sel_registerName("doCommandBySelector:"), sel_registerName("insertNewline:"));
}

enum { N = 10000 };
extern id objc_initWeak(id *place, id object);
extern id objc_loadWeak(id *place);
static id seen[N];

/* The memory in use says less: AppKit keeps notes of its own about each control in the parent view,
 * about 500 bytes, until that view goes. A plain `addSubview:` and `removeFromSuperview` do the same. */
static void watch(int64_t id_, int i) {
    objc_initWeak(&seen[i], control_of(id_));
}

static int count_alive(void) {
    /* What waits for the end of an event. */
    (void)CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0, false);
    void *pool = objc_autoreleasePoolPush();
    int alive = 0;
    for (int i = 0; i < N; i++) {
        alive += objc_loadWeak(&seen[i]) != NULL;
    }
    objc_autoreleasePoolPop(pool);
    return alive;
}

static void quit_now(CFRunLoopTimerRef timer, void *info) {
    (void)info;
    if (!can_quit()) {
        return;
    }
    CFRunLoopTimerInvalidate(timer);
    was_visible = msg_is(window, "isVisible");
    msg_id(msg(cls("NSApplication"), "sharedApplication"), "terminate:", NULL);
}

static void quit_soon(void) {
    CFRunLoopTimerRef timer = CFRunLoopTimerCreate(NULL, CFAbsoluteTimeGetCurrent() + 0.5, 0.5, 0, 0, quit_now, NULL);
    CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopCommonModes);
    CFRelease(timer);
}

#elif defined(_WIN32)

static bool composing(int64_t id) {
    return control_of(id)->is_composing;
}

/* There is no input method in a test, so its messages come from here. */
static void mark(int64_t id, const char *text) {
    (void)text;
    if (!composing(id)) {
        (void)SendMessageW(control_of(id)->hwnd, WM_IME_STARTCOMPOSITION, 0, 0);
    }
}

static void finish(int64_t id, const char *text) {
    HWND field = control_of(id)->hwnd;
    if (text[0] != 0) {
        wchar_t *s = wide(c(text), PLAIN);
        (void)SendMessageW(field, EM_REPLACESEL, TRUE, (LPARAM)s);
        free(s);
    }
    (void)SendMessageW(field, WM_IME_ENDCOMPOSITION, 0, 0);
}

static bool focus(int64_t id) {
    (void)SetFocus(control_of(id)->hwnd);
    return GetFocus() == control_of(id)->hwnd;
}

static void press_enter(int64_t id) {
    MSG m = {.hwnd = control_of(id)->hwnd, .message = WM_KEYDOWN, .wParam = VK_RETURN};
    check(take_key(&m), "a field gives Enter to the program");
}

enum { N = 10000 };
static HWND seen[N];

static void watch(int64_t id, int i) {
    seen[i] = control_of(id)->hwnd;
}

static int count_alive(void) {
    int alive = 0;
    for (int i = 0; i < N; i++) {
        alive += IsWindow(seen[i]) != 0;
    }
    return alive;
}

static void CALLBACK quit_now(HWND hwnd, UINT m, UINT_PTR timer, DWORD now) {
    (void)m;
    (void)now;
    if (can_quit()) {
        (void)KillTimer(hwnd, timer);
        was_visible = IsWindowVisible(window) != 0;
        (void)PostMessageW(window, WM_CLOSE, 0, 0);
    }
}

static void quit_soon(void) {
    (void)SetTimer(NULL, 0, 500, quit_now);
}

/* Tab goes as a person reads, also into a scroll, which shows what it goes to. */
static void test_tab(void) {
    faro_ui_create(40001, FARO_UI_SCROLL, 0);
    faro_ui_create(40002, FARO_UI_BUTTON, 40001);
    faro_ui_create(40003, FARO_UI_FIELD, 0);
    faro_ui_create(40004, FARO_UI_BUTTON, 0);
    faro_ui_create(40005, FARO_UI_TEXT, 0);
    faro_ui_place(40001, 0, 100, 200, 100);
    faro_ui_set_num(40001, FARO_UI_P_CONTENT, 500);
    faro_ui_place(40002, 0, 400, 100, 26);
    faro_ui_place(40003, 0, 50, 100, 24);
    faro_ui_place(40004, 0, 0, 100, 26);
    faro_ui_place(40005, 0, 26, 100, 20);
    /* It skips what does not show, and here that is the whole window. */
    (void)ShowWindow(window, SW_SHOWNOACTIVATE);
    (void)focus(40004);
    static const int64_t order[] = {40003, 40002, 40004};
    for (int i = 0; i < 3; i++) {
        next_control(window, false);
        check(GetFocus() == control_of(order[i])->hwnd, "Tab goes to the next control");
        if (i == 1) {
            int top = control_of(40001)->top;
            const Space *in = &main_space;
            check(top <= px(in, 400) && top + px(in, 100) >= px(in, 426), "and that one shows");
        }
    }
    (void)ShowWindow(window, SW_HIDE);
    for (int64_t id = 40002; id <= 40005; id++) {
        faro_ui_remove(id);
    }
    faro_ui_remove(40001);
}

/* The marks of menus, and lines. */
static void test_words(void) {
    faro_ui_create(41000, FARO_UI_BUTTON, 0);
    faro_ui_set_text(41000, FARO_UI_P_TEXT, c("Save & close && more"));
    check(shows(41000, "Save & close && more"), "a button shows an ampersand");
    check(faro_ui_measure(41000, 1000) >> 32 > 100, "and has a size");
    faro_ui_remove(41000);
    faro_ui_create(41001, FARO_UI_TEXT, 0);
    faro_ui_set_text(41001, FARO_UI_P_TEXT, c("some words that need more than one line here"));
    int64_t one = faro_ui_measure(41001, 1000);
    int64_t more = faro_ui_measure(41001, 100);
    check(more >> 32 <= 100 && (more & 0xFFFFFFFF) + 2 >= 2 * (one & 0xFFFFFFFF), "a long text gets more lines");
    faro_ui_remove(41001);
}

#else

static bool composing(int64_t id) {
    return composing_of(control_of(id))->is_composing;
}

static bool is_area(int64_t id) {
    return faro_ui_slot(&table, id)->kind == FARO_UI_AREA;
}

static gpointer editor(int64_t id) {
    GtkWidget *v = control_of(id);
    return is_area(id) ? g_object_get_data(G_OBJECT(v), "faro-inside") : (gpointer)gtk_editable_get_delegate(GTK_EDITABLE(v));
}

/* There is no input method in a test, so its signals come from here. */
static void mark(int64_t id, const char *text) {
    g_signal_emit_by_name(editor(id), "preedit-changed", text);
}

static void finish(int64_t id, const char *text) {
    mark(id, "");
    if (is_area(id)) {
        gtk_text_buffer_insert_at_cursor(buffer_of(control_of(id)), text, -1);
    } else {
        GtkEditable *field = GTK_EDITABLE(control_of(id));
        int at = gtk_editable_get_position(field);
        gtk_editable_insert_text(field, text, -1, &at);
    }
    while (g_main_context_iteration(NULL, FALSE)) {
    }
}

static bool focus(int64_t id) {
    return gtk_widget_grab_focus(is_area(id) ? GTK_WIDGET(editor(id)) : control_of(id));
}

static void press_enter(int64_t id) {
    g_signal_emit_by_name(editor(id), "activate");
}

enum { N = 10000 };
static int alive;

static void gone(gpointer data, GObject *control) {
    (void)data;
    (void)control;
    alive--;
}

static void watch(int64_t id, int i) {
    (void)i;
    alive++;
    g_object_weak_ref(G_OBJECT(control_of(id)), gone, NULL);
}

static int count_alive(void) {
    while (g_main_context_iteration(NULL, FALSE)) {
    }
    return alive;
}

static gboolean quit_now(gpointer data) {
    (void)data;
    if (!can_quit()) {
        return G_SOURCE_CONTINUE;
    }
    was_visible = gtk_widget_get_mapped(window);
    gtk_window_close(GTK_WINDOW(window));
    return G_SOURCE_REMOVE;
}

static void quit_soon(void) {
    g_timeout_add(500, quit_now, NULL);
}

#endif

static void test_composing(int64_t kind) {
    n_text = 0;
    n_submitted = 0;
    faro_ui_create(1, kind, 0);
    faro_ui_create(2, FARO_UI_FIELD, 0);
    faro_ui_place(1, 10, 10, 200, 24);
    faro_ui_place(2, 10, 50, 200, 24);
    check(focus(1), "a field gets the keyboard");
    mark(1, "ni");
    mark(1, "nihao");
    check(composing(1) && n_text == 0, "unfinished letters are no event");
    faro_ui_set_text(1, FARO_UI_P_TEXT, c("other"));
    check(composing(1) && !shows(1, "other"), "the program cannot break them off");
    finish(1, "你好");
    check(!composing(1) && n_text == 1 && strcmp(last, "你好") == 0, "the finished word is one event");
    faro_ui_set_text(1, FARO_UI_P_TEXT, c("你好吗"));
    check(shows(1, "你好吗") && n_text == 1, "after that the program can write again, which is no event");
    mark(1, "a");
    faro_ui_set_text(1, FARO_UI_P_TEXT, c("other"));
#ifdef __APPLE__
    if (kind == FARO_UI_FIELD) {
        /* This system keeps the letters when the field loses the keyboard. */
        check(focus(2) && !composing(1) && n_text == 2 && !shows(1, "other"), "leaving the field finishes the word");
    } else
#endif
    {
        finish(1, "");
        check(!composing(1) && n_text == 2 && strcmp(last, "你好吗") == 0, "letters that are given up leave the old text");
    }
    check(focus(2), "another field gets the keyboard");
    press_enter(2);
    check(n_submitted == 1, "Enter in a field is an event");
    faro_ui_remove(1);
    faro_ui_remove(2);
}

static void write_words(int64_t id_, int64_t kind, const char *words) {
    bool has_words = kind != FARO_UI_SCROLL && kind != FARO_UI_SLIDER && kind != FARO_UI_PROGRESS;
    faro_ui_set_text(id_, kind == FARO_UI_SELECT ? FARO_UI_P_ITEMS : has_words ? FARO_UI_P_TEXT : FARO_UI_P_LABEL, c(words));
}

static void test_many(void) {
    for (int i = 0; i < N; i++) {
#ifdef __APPLE__
        void *pool = objc_autoreleasePoolPush();
#endif
        int64_t id_ = i + 100;
        int kind = i % FARO_UI_N_CONTROLS;
        faro_ui_create(id_, kind, 0);
        watch(id_, i);
        write_words(id_, kind, "text");
        faro_ui_set_num(id_, FARO_UI_P_TONE, i % 4);
        faro_ui_set_num(id_, FARO_UI_P_STYLE, i % 4);
        (void)faro_ui_measure(id_, 100);
        faro_ui_place(id_, 0, 0, 100, 20);
        faro_ui_remove(id_);
#ifdef __APPLE__
        objc_autoreleasePoolPop(pool);
#endif
    }
    check(faro_ui_count() == 0 && count_alive() == 0, "10000 controls that are removed are gone");
}

/* A window with one of each, so that everything is drawn once. */
static void test_show(void) {
    for (int kind = 0; kind < FARO_UI_N_CONTROLS; kind++) {
        faro_ui_create(20000 + kind, kind, 0);
        write_words(20000 + kind, kind, "Text 文字");
        faro_ui_place(20000 + kind, 10, 10 + kind * 34, 200, 26);
        if (kind == FARO_UI_PROGRESS) {
            faro_ui_set_num(20000 + kind, FARO_UI_P_VALUE, -1);
        }
    }
    faro_ui_create(20010, FARO_UI_TEXT, 20000 + FARO_UI_SCROLL);
    faro_ui_set_text(20010, FARO_UI_P_TEXT, c("inside"));
    faro_ui_set_num(20000 + FARO_UI_SCROLL, FARO_UI_P_CONTENT, 500);
    faro_ui_place(20010, 0, 0, 100, 500);
    faro_ui_menus(c("File\n\tOpen\to\t1\n\t\t\t0\n\tClose\tW\t0\nView\n\tLarger\t+\t1"));
    faro_ui_spawn(sleeps, NULL);
    quit_soon();
    faro_ui_loop();
    check(was_visible, "a window shows, and the program goes on after it closes");
    printf("     the task slept %d times, and the program was told %d times\n", n_slept, n_again);
    check(n_slept == 2, "a task goes on while the system waits for events");
    check(n_again == 2, "and nothing runs without a reason");
}

/* Two are there before the first window shows, and two come later. */
static void test_panes(void) {
    has_panes = true;
    int64_t one = open_pane();
    (void)open_pane();
    check(one == 1 && faro_ui_count() == 2, "other windows have controls of their own");
    faro_ui_poke((one << 32) + 1, FARO_UI_E_PRESSED, c(""), 0);
    check(faro_ui_count() == 1 && n_closed == 1, "a button closes its own window");
    if (getenv("FARO_UI_SHOW") != NULL) {
        quit_soon();
        faro_ui_loop();
        check(was_visible && n_closed == 3, "and does so while they show");
    }
    has_panes = false;
}

static void test_network(void) {
    int32_t err = 0;
    n_slept = 0;
    n_looks = 0;
    check(faro_net_tcp_listen(faro_str_static("127.0.0.1", 9), 0, &server, &err), "a server begins");
    faro_ui_spawn(listens, NULL);
    faro_ui_spawn(speaks, NULL);
    quit_soon();
    faro_ui_loop();
    faro_net_tcp_close(server);
    check(n_heard == 5, "a task of a window hears the network");
}

static void test_scroll(void) {
    faro_ui_create(30000, FARO_UI_SCROLL, 0);
    faro_ui_place(30000, 0, 0, 200, 100);
    faro_ui_set_num(30000, FARO_UI_P_CONTENT, 2400000);
    faro_ui_poke(30000, FARO_UI_E_SCROLLED, c(""), 1200000);
    check(scrolled_to == 1200000, "scrolling is an event");
    faro_ui_remove(30000);
}

int main(void) {
    faro_ui_open(c("Test"), 300, 200, heard, NULL);
    test_composing(FARO_UI_FIELD);
    test_composing(FARO_UI_AREA);
    test_many();
    test_scroll();
#ifdef _WIN32
    test_tab();
    test_words();
#endif
    if (getenv("FARO_UI_SHOW") != NULL) {
        test_show();
    }
    faro_ui_close();
    check(n_slept <= 0, "the tasks end with the window");
    if (getenv("FARO_UI_SHOW") != NULL) {
        faro_ui_open(c("Test"), 300, 200, heard, NULL);
        test_network();
        faro_ui_close();
    }
    faro_ui_open(c("Test"), 300, 200, heard, NULL);
    test_panes();
    int before = n_closed;
    faro_ui_close();
    check(n_closed == before + 1 && faro_ui_count() == 0, "the first window closes the others");
    return 0;
}
