/* std/ui on macOS: AppKit through the Objective-C runtime, in plain C11. */
#define FARO_UI 1
#include "faro_ui.h"

#include <CoreGraphics/CoreGraphics.h>
#include <math.h>
#include <objc/message.h>
#include <objc/runtime.h>

extern id const NSFontTextStyleBody;
extern id const NSFontTextStyleTitle1;
extern id const NSFontTextStyleHeadline;
extern id const NSFontTextStyleCaption1;
extern id const NSPasteboardTypeString;
extern id const NSViewBoundsDidChangeNotification;
extern void *objc_autoreleasePoolPush(void);
extern void objc_autoreleasePoolPop(void *pool);

typedef struct {
    unsigned long at;
    unsigned long len;
} Range;

static FaroUiTable table;
static FaroUiHandler on_event;
static void *event_env;
static id window;
static id content;
static id target;
/* The items of the program's own menus, in order. */
static id menu_items;
/* The clipboard of a window that nobody sees. */
static id own_board;
static FaroUiAsk *waiting;
static bool is_shown;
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
static double msg_get_double(id o, const char *name) {
    return ((double (*)(id, SEL))objc_msgSend)(o, sel_registerName(name));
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

/* ---- What the system calls. */

static BOOL is_flipped(id self, SEL cmd) {
    (void)self;
    (void)cmd;
    return YES;
}

static void control_used(id self, SEL cmd, id sender) {
    (void)self;
    (void)cmd;
    int64_t id = msg_get(sender, "tag");
    FaroUiSlot *slot = faro_ui_slot(&table, id);
    if (slot != NULL && slot->kind == FARO_UI_CHECKBOX) {
        tell(id, FARO_UI_E_TOGGLED, faro_str_static("", 0), msg_get(sender, "state") == 1);
    } else if (slot != NULL && slot->kind == FARO_UI_SELECT) {
        tell(id, FARO_UI_E_PICKED, faro_str_static("", 0), msg_get(sender, "indexOfSelectedItem"));
    } else if (slot != NULL && slot->kind == FARO_UI_SLIDER) {
        tell(id, FARO_UI_E_PICKED, faro_str_static("", 0), (int64_t)round(msg_get_double(sender, "doubleValue")));
    } else if (slot != NULL) {
        tell(id, FARO_UI_E_PRESSED, faro_str_static("", 0), 0);
    }
}

static void item_chosen(id self, SEL cmd, id item) {
    (void)self;
    (void)cmd;
    tell(0, FARO_UI_E_CHOSEN, faro_str_static("", 0), msg_get(item, "tag"));
}

/* What a person writes in, if they do: for a field that is one text view for all of the window. */
static id editor_of(id v, int64_t kind) {
    return kind == FARO_UI_AREA ? msg(v, "documentView") : kind == FARO_UI_FIELD ? msg(v, "currentEditor") : NULL;
}

/* Whether an input method still puts letters together, which nobody may disturb. */
static bool is_composing(id editor) {
    return editor != NULL && msg_is(editor, "hasMarkedText");
}

static void text_changed(id self, SEL cmd, id note) {
    (void)self;
    (void)cmd;
    id field = msg(note, "object");
    if (!is_composing(msg(field, "currentEditor"))) {
        tell(msg_get(field, "tag"), FARO_UI_E_TEXT, from_ns(msg(field, "stringValue")), 0);
    }
}

static void area_changed(id self, SEL cmd, id note) {
    (void)self;
    (void)cmd;
    id editor = msg(note, "object");
    for (size_t i = 0; i < table.len && !is_composing(editor); i++) {
        FaroUiSlot slot = table.slots[i];
        if (slot.kind == FARO_UI_AREA && slot.control != NULL && msg(slot.control, "documentView") == editor) {
            tell(slot.id, FARO_UI_E_TEXT, from_ns(msg(editor, "string")), 0);
            return;
        }
    }
}

static void inside_moved(id self, SEL cmd, id note) {
    (void)self;
    (void)cmd;
    id clip = msg(note, "object");
    id v = msg(clip, "superview");
    for (size_t i = 0; i < table.len; i++) {
        FaroUiSlot slot = table.slots[i];
        if (slot.control != NULL && slot.control == (void *)v) {
            tell(slot.id, FARO_UI_E_SCROLLED, faro_str_static("", 0), (int64_t)msg_get_rect(clip, "bounds").origin.y);
            return;
        }
    }
}

static BOOL field_command(id self, SEL cmd, id field, id editor, SEL command) {
    (void)self;
    (void)cmd;
    (void)editor;
    if (command != sel_registerName("insertNewline:")) {
        return NO;
    }
    tell(msg_get(field, "tag"), FARO_UI_E_SUBMITTED, faro_str_static("", 0), 0);
    return YES;
}

static void window_resized(id self, SEL cmd, id note) {
    (void)self;
    (void)cmd;
    (void)note;
    tell(0, FARO_UI_E_RESIZED, faro_str_static("", 0), pack(msg_get_rect(content, "frame").size));
}

static void window_closes(id self, SEL cmd, id note) {
    (void)self;
    (void)cmd;
    (void)note;
    id app = msg(cls("NSApplication"), "sharedApplication");
    msg_id(app, "stop:", NULL);
    /* `stop:` counts only after the next event, so make one. */
    id wake = CALL(id, unsigned long, CGPoint, unsigned long, double, long, id, short, long, long)(
        cls("NSEvent"),
        sel_registerName("otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:"),
        15, CGPointMake(0, 0), 0, 0, 0, NULL, 0, 0, 0);
    CALL(void, id, BOOL)(app, sel_registerName("postEvent:atStart:"), wake, YES);
}

/* Quit closes the window, so that the program goes on after `ui_run` and can clean up.
 * shortcut: a logout sees a refusal once and has to be asked for again; answer later when it matters. */
static unsigned long wants_to_quit(id self, SEL cmd, id app) {
    (void)self;
    (void)cmd;
    (void)app;
    msg(window, "close");
    return 0;
}

static void answer(FaroUiAsk *a, bool is_yes, FaroStr path) {
    faro_ui_answer(a, is_yes, path);
    tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
}

/* Shows a question and waits, in a run loop of its own. */
static void show_question(id self, SEL cmd, id pointer) {
    (void)self;
    (void)cmd;
    FaroUiAsk *a = ((void *(*)(id, SEL))objc_msgSend)(pointer, sel_registerName("pointerValue"));
    if (a->kind == FARO_UI_OPEN || a->kind == FARO_UI_SAVE) {
        id panel = a->kind == FARO_UI_OPEN ? msg(cls("NSOpenPanel"), "openPanel") : msg(cls("NSSavePanel"), "savePanel");
        msg_id(panel, "setMessage:", to_ns(a->title));
        if (a->kind == FARO_UI_SAVE) {
            msg_id(panel, "setNameFieldStringValue:", to_ns(a->detail));
        }
        bool is_yes = msg_get(panel, "runModal") == 1;
        answer(a, is_yes, is_yes ? from_ns(msg(msg(panel, "URL"), "path")) : faro_str_static("", 0));
        return;
    }
    id alert = msg(msg(msg(cls("NSAlert"), "alloc"), "init"), "autorelease");
    msg_id(alert, "setMessageText:", to_ns(a->title));
    msg_id(alert, "setInformativeText:", to_ns(a->detail));
    msg_id(alert, "addButtonWithTitle:", to_ns(a->yes));
    if (a->kind == FARO_UI_CONFIRM) {
        id no = msg_id(alert, "addButtonWithTitle:", to_ns(a->no));
        /* Escape says no, in every language. */
        msg_id(no, "setKeyEquivalent:", to_ns(faro_str_static("\033", 1)));
    }
    answer(a, msg_get(alert, "runModal") == 1000, faro_str_static("", 0));
}

static id new_class(const char *name, const char *parent) {
    return (id)objc_allocateClassPair(objc_getClass(parent), name, 0);
}

static void add_method(id class, const char *name, IMP code, const char *types) {
    class_addMethod((Class)class, sel_registerName(name), code, types);
}

static void make_classes(void) {
    if (objc_getClass("FaroUiView") != Nil) {
        return;
    }
    id view = new_class("FaroUiView", "NSView");
    add_method(view, "isFlipped", (IMP)is_flipped, "c@:");
    objc_registerClassPair((Class)view);
    id t = new_class("FaroUiTarget", "NSObject");
    add_method(t, "used:", (IMP)control_used, "v@:@");
    add_method(t, "chose:", (IMP)item_chosen, "v@:@");
    add_method(t, "ask:", (IMP)show_question, "v@:@");
    add_method(t, "textDidChange:", (IMP)area_changed, "v@:@");
    add_method(t, "controlTextDidChange:", (IMP)text_changed, "v@:@");
    add_method(t, "control:textView:doCommandBySelector:", (IMP)field_command, "c@:@@:");
    add_method(t, "moved:", (IMP)inside_moved, "v@:@");
    add_method(t, "windowDidResize:", (IMP)window_resized, "v@:@");
    add_method(t, "windowWillClose:", (IMP)window_closes, "v@:@");
    add_method(t, "applicationShouldTerminate:", (IMP)wants_to_quit, "Q@:@");
    objc_registerClassPair((Class)t);
}

/* ---- The window. */

static id c_ns(const char *s) {
    return to_ns(faro_str_static(s, strlen(s)));
}

static id add_menu(id bar, id title) {
    id item = msg(msg(msg(cls("NSMenuItem"), "alloc"), "init"), "autorelease");
    id menu = msg(msg_id(msg(cls("NSMenu"), "alloc"), "initWithTitle:", title), "autorelease");
    msg_id(item, "setSubmenu:", menu);
    msg_id(bar, "addItem:", item);
    return menu;
}

static id add_item(id menu, id title, const char *action, id key) {
    return CALL(id, id, SEL, id)(menu, sel_registerName("addItemWithTitle:action:keyEquivalent:"), title, sel_registerName(action), key);
}

/* Without these, Command-C and its kind do nothing in a text field. */
static void add_edit_menu(id bar) {
    id edit = add_menu(bar, c_ns("Edit"));
    add_item(edit, c_ns("Undo"), "undo:", c_ns("z"));
    add_item(edit, c_ns("Redo"), "redo:", c_ns("Z"));
    add_item(edit, c_ns("Cut"), "cut:", c_ns("x"));
    add_item(edit, c_ns("Copy"), "copy:", c_ns("c"));
    add_item(edit, c_ns("Paste"), "paste:", c_ns("v"));
    add_item(edit, c_ns("Select All"), "selectAll:", c_ns("a"));
}

void faro_ui_menus(FaroStr lines) {
    void *pool = objc_autoreleasePoolPush();
    id bar = msg(msg(msg(cls("NSMenu"), "alloc"), "init"), "autorelease");
    id own = add_menu(bar, c_ns(""));
    add_item(own, msg_id(c_ns("Quit "), "stringByAppendingString:", msg(window, "title")), "terminate:", c_ns("q"));
    msg(menu_items, "removeAllObjects");
    id menu = NULL;
    int n_menus = 0;
    FaroStr rest = faro_str_static(lines.data, lines.len);
    while (rest.len > 0) {
        FaroStr line = faro_ui_cut(&rest, '\n');
        if (line.len == 0 || line.data[0] != '\t') {
            /* This menu belongs behind the first one of the program. */
            if (n_menus++ == 1) {
                add_edit_menu(bar);
            }
            menu = add_menu(bar, to_ns(line));
            msg_bool(menu, "setAutoenablesItems:", false);
            continue;
        }
        (void)faro_ui_cut(&line, '\t');
        FaroStr title = faro_ui_cut(&line, '\t');
        FaroStr key = faro_ui_cut(&line, '\t');
        id item = title.len == 0 ? msg(cls("NSMenuItem"), "separatorItem") : add_item(menu, to_ns(title), "chose:", to_ns(key));
        if (title.len == 0) {
            msg_id(menu, "addItem:", item);
        }
        msg_id(item, "setTarget:", target);
        msg_int(item, "setTag:", msg_get(menu_items, "count"));
        msg_bool(item, "setEnabled:", line.len > 0 && line.data[0] == '1');
        msg_id(menu_items, "addObject:", item);
    }
    if (n_menus < 2) {
        add_edit_menu(bar);
    }
    msg_id(msg(cls("NSApplication"), "sharedApplication"), "setMainMenu:", bar);
    objc_autoreleasePoolPop(pool);
}

void faro_ui_open(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    void *pool = objc_autoreleasePoolPush();
    if (window != NULL) {
        faro_trap("ui", "a program has one window", __FILE__, (uint32_t)__LINE__);
    }
    make_classes();
    id app = msg(cls("NSApplication"), "sharedApplication");
    target = msg(msg((id)objc_getClass("FaroUiTarget"), "alloc"), "init");
    msg_id(app, "setDelegate:", target);
    menu_items = msg(msg(cls("NSMutableArray"), "alloc"), "init");
    CGRect frame = CGRectMake(0, 0, (double)width, (double)height);
    /* Titled, closable, minimizable, resizable. */
    window = CALL(id, CGRect, unsigned long, unsigned long, BOOL)(
        msg(cls("NSWindow"), "alloc"), sel_registerName("initWithContentRect:styleMask:backing:defer:"), frame, 15, 2, YES);
    msg_bool(window, "setReleasedWhenClosed:", false);
    msg_bool(window, "setAutorecalculatesKeyViewLoop:", true);
    msg_id(window, "setTitle:", to_ns(title));
    content = CALL(id, CGRect)(msg(cls("FaroUiView"), "alloc"), sel_registerName("initWithFrame:"), frame);
    msg_id(window, "setContentView:", content);
    msg_id(window, "setDelegate:", target);
    on_event = handler;
    event_env = env;
    faro_ui_tasks_begin(&tasks);
    faro_ui_menus(faro_str_static("", 0));
    objc_autoreleasePoolPop(pool);
}

void faro_ui_loop(void) {
    void *pool = objc_autoreleasePoolPush();
    id app = msg(cls("NSApplication"), "sharedApplication");
    msg_int(app, "setActivationPolicy:", 0);
    msg(window, "center");
    msg_id(window, "makeKeyAndOrderFront:", NULL);
    msg_bool(app, "activateIgnoringOtherApps:", true);
    is_shown = true;
    /* Repeats, so that it stays good after it rings; set_alarm says when. */
    alarm_clock = CFRunLoopTimerCreate(NULL, 0, 1e9, 0, 0, alarm_rings, NULL);
    CFRunLoopAddTimer(CFRunLoopGetMain(), alarm_clock, kCFRunLoopCommonModes);
    set_alarm();
    CFFileDescriptorRef poller = NULL;
    if (tasks.poller >= 0) {
        poller = CFFileDescriptorCreate(NULL, tasks.poller, false, poller_ready, NULL);
        CFRunLoopSourceRef source = CFFileDescriptorCreateRunLoopSource(NULL, poller, 0);
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
        CFRelease(source);
        CFFileDescriptorEnableCallBacks(poller, kCFFileDescriptorReadCallBack);
    }
    msg(app, "run");
    if (poller != NULL) {
        CFFileDescriptorInvalidate(poller);
        CFRelease(poller);
    }
    CFRunLoopTimerInvalidate(alarm_clock);
    CFRelease(alarm_clock);
    alarm_clock = NULL;
    is_shown = false;
    objc_autoreleasePoolPop(pool);
}

void faro_ui_close(void) {
    void *pool = objc_autoreleasePoolPush();
    on_event = NULL;
    event_env = NULL;
    msg_id(window, "setDelegate:", NULL);
    msg_id(msg(cls("NSApplication"), "sharedApplication"), "setDelegate:", NULL);
    msg(window, "close");
    faro_ui_tasks_end(&tasks);
    msg_id(msg(cls("NSNotificationCenter"), "defaultCenter"), "removeObserver:", target);
    msg(content, "release");
    msg(window, "release");
    msg(target, "release");
    msg(menu_items, "release");
    menu_items = NULL;
    if (own_board != NULL) {
        msg(own_board, "releaseGlobally");
        msg(own_board, "release");
        own_board = NULL;
    }
    faro_ui_ask_free(waiting);
    waiting = NULL;
    window = NULL;
    content = NULL;
    target = NULL;
    faro_ui_table_free(&table);
    objc_autoreleasePoolPop(pool);
}

/* ---- Questions and the clipboard. */

void faro_ui_ask(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *env) {
    FaroUiAsk *a = faro_ui_ask_new(kind, title, detail, yes, no, handler, env);
    if (!is_shown) {
        faro_ui_ask_free(waiting);
        waiting = a;
        return;
    }
    void *pool = objc_autoreleasePoolPush();
    /* Not from here, since what happened before is not handled to its end yet. */
    id pointer = CALL(id, const void *)(cls("NSValue"), sel_registerName("valueWithPointer:"), a);
    CALL(void, SEL, id, double)(target, sel_registerName("performSelector:withObject:afterDelay:"), sel_registerName("ask:"), pointer, 0);
    objc_autoreleasePoolPop(pool);
}

static id board(void) {
    if (is_shown) {
        return msg(cls("NSPasteboard"), "generalPasteboard");
    }
    if (own_board == NULL) {
        own_board = msg(msg(cls("NSPasteboard"), "pasteboardWithUniqueName"), "retain");
    }
    return own_board;
}

void faro_ui_copy(FaroStr text) {
    void *pool = objc_autoreleasePoolPush();
    id b = board();
    msg(b, "clearContents");
    CALL(BOOL, id, id)(b, sel_registerName("setString:forType:"), to_ns(text), NSPasteboardTypeString);
    objc_autoreleasePoolPop(pool);
}

void faro_ui_paste(FaroUiHandler handler, void *env) {
    void *pool = objc_autoreleasePoolPush();
    id s = msg_id(board(), "stringForType:", NSPasteboardTypeString);
    FaroStr text = s == NULL ? faro_str_static("", 0) : from_ns(s);
    /* A handler that waits must not do it inside of the pool, which belongs to the thread. */
    objc_autoreleasePoolPop(pool);
    (void)handler(env, 0, 0, text, 1);
    tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
}

/* ---- The controls. */

static id control_of(int64_t id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id);
    if (slot == NULL) {
        faro_trap("ui", "no control has this number", __FILE__, (uint32_t)__LINE__);
    }
    return slot->control;
}

static id make_scroll(void) {
    CGRect zero = CGRectMake(0, 0, 0, 0);
    id scroll = msg(CALL(id, CGRect)(msg(cls("NSScrollView"), "alloc"), sel_registerName("initWithFrame:"), zero), "autorelease");
    id inside = msg(CALL(id, CGRect)(msg(cls("FaroUiView"), "alloc"), sel_registerName("initWithFrame:"), zero), "autorelease");
    msg_bool(scroll, "setHasVerticalScroller:", true);
    msg_bool(scroll, "setAutohidesScrollers:", true);
    msg_bool(scroll, "setDrawsBackground:", false);
    /* Bars above the content, so that they take no width from it. */
    msg_int(scroll, "setScrollerStyle:", 1);
    msg_id(scroll, "setDocumentView:", inside);
    return scroll;
}

void faro_ui_create(int64_t id_, int64_t kind, int64_t parent) {
    void *pool = objc_autoreleasePoolPush();
    id none = c_ns("");
    id v = NULL;
    if (kind == FARO_UI_TEXT) {
        v = msg_id(cls("NSTextField"), "wrappingLabelWithString:", none);
        msg_bool(v, "setSelectable:", false);
    } else if (kind == FARO_UI_FIELD) {
        v = msg_id(cls("NSTextField"), "textFieldWithString:", none);
        msg_id(v, "setDelegate:", target);
    } else if (kind == FARO_UI_SCROLL) {
        v = make_scroll();
        CALL(void, id, SEL, id, id)(
            msg(cls("NSNotificationCenter"), "defaultCenter"), sel_registerName("addObserver:selector:name:object:"), target,
            sel_registerName("moved:"), NSViewBoundsDidChangeNotification, msg(v, "contentView"));
    } else if (kind == FARO_UI_AREA) {
        v = msg(cls("NSTextView"), "scrollableTextView");
        id editor = msg(v, "documentView");
        msg_int(v, "setBorderType:", 2);
        msg_bool(editor, "setRichText:", false);
        msg_bool(editor, "setAllowsUndo:", true);
        msg_id(editor, "setDelegate:", target);
    } else if (kind == FARO_UI_SELECT) {
        v = msg(CALL(id, CGRect, BOOL)(msg(cls("NSPopUpButton"), "alloc"), sel_registerName("initWithFrame:pullsDown:"), CGRectMake(0, 0, 0, 0), NO), "autorelease");
        msg_id(v, "setTarget:", target);
        CALL(void, SEL)(v, sel_registerName("setAction:"), sel_registerName("used:"));
    } else if (kind == FARO_UI_SLIDER) {
        v = CALL(id, double, double, double, id, SEL)(
            cls("NSSlider"), sel_registerName("sliderWithValue:minValue:maxValue:target:action:"), 0, 0, 0, target, sel_registerName("used:"));
    } else if (kind == FARO_UI_PROGRESS) {
        v = msg(msg(msg(cls("NSProgressIndicator"), "alloc"), "init"), "autorelease");
        msg_double(v, "setMaxValue:", 1000);
        msg_bool(v, "setIndeterminate:", false);
    } else if (kind == FARO_UI_IMAGE) {
        v = msg(msg(msg(cls("NSImageView"), "alloc"), "init"), "autorelease");
        /* Smaller or larger, but never out of shape. */
        msg_int(v, "setImageScaling:", 3);
        msg_bool(v, "setAccessibilityElement:", false);
    } else {
        /* `buttonWithTitle:target:action:` does the same, but also measures the button, which takes long. */
        v = msg(CALL(id, CGRect)(msg(cls("NSButton"), "alloc"), sel_registerName("initWithFrame:"), CGRectMake(0, 0, 0, 0)), "autorelease");
        msg_int(v, "setButtonType:", kind == FARO_UI_BUTTON ? 7 : 3);
        if (kind == FARO_UI_BUTTON) {
            msg_int(v, "setBezelStyle:", 1);
        }
        msg_id(v, "setTitle:", none);
        msg_id(v, "setTarget:", target);
        CALL(void, SEL)(v, sel_registerName("setAction:"), sel_registerName("used:"));
    }
    if (kind != FARO_UI_SCROLL && kind != FARO_UI_AREA && kind != FARO_UI_PROGRESS) {
        msg_int(v, "setTag:", (long)id_);
    }
    msg_id(parent == 0 ? content : msg(control_of(parent), "documentView"), "addSubview:", v);
    faro_ui_table_add(&table, id_, kind, v);
    objc_autoreleasePoolPop(pool);
}

void faro_ui_set_text(int64_t id_, int64_t prop, FaroStr text) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    id none = c_ns("");
    if (prop == FARO_UI_P_LABEL) {
        msg_id(kind == FARO_UI_AREA ? msg(v, "documentView") : v, "setAccessibilityLabel:", to_ns(text));
        if (kind == FARO_UI_IMAGE) {
            msg_bool(v, "setAccessibilityElement:", text.len > 0);
        }
    } else if (prop == FARO_UI_P_ITEMS) {
        id menu = msg(v, "menu");
        msg(v, "removeAllItems");
        FaroStr rest = faro_str_static(text.data, text.len);
        while (rest.len > 0) {
            /* `addItemWithTitle:` of the control itself would drop a second option with the same words. */
            CALL(id, id, SEL, id)(menu, sel_registerName("addItemWithTitle:action:keyEquivalent:"), to_ns(faro_ui_cut(&rest, '\n')), NULL, none);
        }
    } else if (kind == FARO_UI_IMAGE) {
        id image = msg(msg_id(msg(cls("NSImage"), "alloc"), "initWithContentsOfFile:", to_ns(text)), "autorelease");
        msg_id(v, "setImage:", image);
    } else if (kind == FARO_UI_AREA) {
        id editor = msg(v, "documentView");
        if (!is_composing(editor)) {
            msg_id(editor, "setString:", to_ns(text));
        }
    } else if (kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX) {
        msg_id(v, "setTitle:", to_ns(text));
    } else if (kind == FARO_UI_TEXT || (kind == FARO_UI_FIELD && !is_composing(editor_of(v, kind)))) {
        /* While somebody composes, the text that they get comes as an event soon. */
        msg_id(v, "setStringValue:", to_ns(text));
        id editor = editor_of(v, kind);
        if (editor != NULL) {
            Range end = {(unsigned long)msg_get(msg(editor, "string"), "length"), 0};
            CALL(void, Range)(editor, sel_registerName("setSelectedRange:"), end);
        }
    }
    objc_autoreleasePoolPop(pool);
}

void faro_ui_set_num(int64_t id_, int64_t prop, int64_t value) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    if (prop == FARO_UI_P_FOCUS) {
        if (msg(window, "firstResponder") == v) {
            msg_id(window, "makeFirstResponder:", NULL);
        }
    } else if (prop == FARO_UI_P_CONTENT) {
        id inside = msg(v, "documentView");
        CGSize size = {msg_get_rect(v, "frame").size.width, (double)value};
        CALL(void, CGSize)(inside, sel_registerName("setFrameSize:"), size);
    } else if (prop == FARO_UI_P_ENABLED && kind == FARO_UI_AREA) {
        msg_bool(msg(v, "documentView"), "setEditable:", value != 0);
    } else if (kind == FARO_UI_SCROLL || kind == FARO_UI_AREA || (kind == FARO_UI_PROGRESS && prop != FARO_UI_P_VALUE)) {
        /* These have no style and are never off. */
    } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SELECT) {
        msg_int(v, "selectItemAtIndex:", (long)value);
    } else if (prop == FARO_UI_P_VALUE) {
        if (kind == FARO_UI_PROGRESS) {
            msg_bool(v, "setIndeterminate:", value < 0);
            msg_id(v, value < 0 ? "startAnimation:" : "stopAnimation:", NULL);
        }
        msg_double(v, "setDoubleValue:", (double)value);
    } else if (prop == FARO_UI_P_LOW || prop == FARO_UI_P_HIGH) {
        msg_double(v, prop == FARO_UI_P_LOW ? "setMinValue:" : "setMaxValue:", (double)value);
    } else if (kind == FARO_UI_IMAGE) {
        /* Nothing else changes a picture. */
    } else if (prop == FARO_UI_P_ENABLED) {
        msg_bool(v, "setEnabled:", value != 0);
    } else if (prop == FARO_UI_P_CHECKED) {
        msg_int(v, "setState:", (long)value);
    } else if (prop == FARO_UI_P_STYLE) {
        id style = value == 1 ? NSFontTextStyleTitle1 : value == 2 ? NSFontTextStyleHeadline : value == 3 ? NSFontTextStyleCaption1 : NSFontTextStyleBody;
        id font = CALL(id, id, id)(cls("NSFont"), sel_registerName("preferredFontForTextStyle:options:"), style, msg(cls("NSDictionary"), "dictionary"));
        msg_id(v, "setFont:", font);
    } else if (prop == FARO_UI_P_TONE && kind == FARO_UI_BUTTON) {
        msg_id(v, "setBezelColor:", value == 2 ? msg(cls("NSColor"), "controlAccentColor") : NULL);
        msg_bool(v, "setHasDestructiveAction:", value == 3);
    } else if (prop == FARO_UI_P_TONE && (kind == FARO_UI_TEXT || kind == FARO_UI_FIELD)) {
        const char *color = value == 1 ? "secondaryLabelColor" : value == 2 ? "controlAccentColor" : value == 3 ? "systemRedColor" : "labelColor";
        msg_id(v, "setTextColor:", msg(cls("NSColor"), color));
    }
    objc_autoreleasePoolPop(pool);
}

int64_t faro_ui_measure(int64_t id_, int64_t max_width) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    CGSize size;
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    if (kind == FARO_UI_AREA) {
        /* An area has no size of its own; this one shows about four lines. */
        size = CGSizeMake(200, 72);
    } else if (kind == FARO_UI_IMAGE) {
        id image = msg(v, "image");
        size = image == NULL ? CGSizeMake(0, 0) : msg_size(image, "size");
        if (size.width > (double)max_width) {
            size = CGSizeMake((double)max_width, size.height * (double)max_width / size.width);
        }
    } else if (kind == FARO_UI_TEXT) {
        CGRect room = CGRectMake(0, 0, max_width > 0 ? (double)max_width : 1, 1e6);
        size = CALL(CGSize, CGRect)(msg(v, "cell"), sel_registerName("cellSizeForBounds:"), room);
    } else {
        size = msg_size(v, "intrinsicContentSize");
        /* A field or slider has no width of its own. */
        size.width = size.width < 0 ? 100 : size.width;
        size.height = size.height < 0 ? 0 : size.height;
    }
    objc_autoreleasePoolPop(pool);
    return pack(size);
}

void faro_ui_place(int64_t id_, int64_t x, int64_t y, int64_t w, int64_t h) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    CGRect r = CGRectMake((double)x, (double)y, (double)w, (double)h);
    /* The frame of a button has room around it for its shadow. */
    msg_rect(v, "setFrame:", ((CGRect(*)(id, SEL, CGRect))SEND_RECT)(v, sel_registerName("frameForAlignmentRect:"), r));
    objc_autoreleasePoolPop(pool);
}

void faro_ui_remove(int64_t id_) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    FaroUiSlot *slot = faro_ui_slot(&table, id_);
    if (slot->kind == FARO_UI_FIELD || slot->kind == FARO_UI_AREA) {
        msg_id(slot->kind == FARO_UI_FIELD ? v : msg(v, "documentView"), "setDelegate:", NULL);
    }
    faro_ui_table_remove(&table, slot);
    msg(v, "removeFromSuperview");
    objc_autoreleasePoolPop(pool);
}

void faro_ui_spawn(FaroUiHandler handler, void *env) {
    faro_ui_tasks_spawn(&tasks, handler, env);
}

/* ---- For tests. */

void faro_ui_poke(int64_t id_, int64_t event, FaroStr text, int64_t num) {
    void *pool = objc_autoreleasePoolPush();
    if (event == FARO_UI_E_RESIZED) {
        CGSize size = {(double)(num >> 32), (double)(num & 0xFFFFFFFF)};
        CALL(void, CGSize)(window, sel_registerName("setContentSize:"), size);
        objc_autoreleasePoolPop(pool);
        return;
    }
    if (event == FARO_UI_E_ANSWER) {
        FaroUiAsk *a = waiting;
        waiting = NULL;
        if (a != NULL) {
            answer(a, num != 0, faro_str_dup(text));
        }
        objc_autoreleasePoolPop(pool);
        return;
    }
    if (event == FARO_UI_E_CHOSEN) {
        id item = CALL(id, unsigned long)(menu_items, sel_registerName("objectAtIndex:"), (unsigned long)num);
        msg_int(msg(item, "menu"), "performActionForItemAtIndex:", CALL(long, id)(msg(item, "menu"), sel_registerName("indexOfItem:"), item));
        objc_autoreleasePoolPop(pool);
        return;
    }
    if (event == FARO_UI_E_WAIT) {
        int64_t end = faro_clock_monotonic_ns() + num * 1000000;
        for (int64_t left = num * 1000000; left > 0; left = end - faro_clock_monotonic_ns()) {
            if (faro_loop_turn(left)) {
                tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
            }
        }
        objc_autoreleasePoolPop(pool);
        return;
    }
    id v = control_of(id_);
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    if (event == FARO_UI_E_SCROLLED) {
        CALL(void, CGPoint)(msg(v, "documentView"), sel_registerName("scrollPoint:"), CGPointMake(0, (double)num));
    } else if (event == FARO_UI_E_TEXT && kind == FARO_UI_AREA) {
        id editor = msg(v, "documentView");
        Range all = {0, (unsigned long)msg_get(msg(editor, "string"), "length")};
        CALL(void, id, Range)(editor, sel_registerName("insertText:replacementRange:"), to_ns(text), all);
    } else if (event == FARO_UI_E_PICKED && msg_is(v, "isEnabled")) {
        faro_ui_set_num(id_, FARO_UI_P_VALUE, num);
        CALL(BOOL, SEL, id)(v, sel_registerName("sendAction:to:"), sel_registerName("used:"), target);
    } else if (event == FARO_UI_E_TEXT) {
        msg_id(v, "setStringValue:", to_ns(text));
        id note = CALL(id, id, id)(cls("NSNotification"), sel_registerName("notificationWithName:object:"), c_ns("typed"), v);
        msg_id(target, "controlTextDidChange:", note);
    } else if (event == FARO_UI_E_SUBMITTED) {
        CALL(BOOL, id, id, SEL)(target, sel_registerName("control:textView:doCommandBySelector:"), v, NULL, sel_registerName("insertNewline:"));
    } else {
        msg_id(v, "performClick:", NULL);
    }
    objc_autoreleasePoolPop(pool);
}

FaroStr faro_ui_text_of(int64_t id_, int64_t prop) {
    if (id_ == 0) {
        return waiting == NULL ? faro_str_static("", 0) : faro_str_dup(waiting->title);
    }
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    id s = NULL;
    if (kind == FARO_UI_AREA) {
        s = msg(msg(v, "documentView"), prop == FARO_UI_P_LABEL ? "accessibilityLabel" : "string");
    } else if (prop == FARO_UI_P_LABEL) {
        s = msg(v, "accessibilityLabel");
    } else if (kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX) {
        s = msg(v, "title");
    } else if (kind == FARO_UI_SELECT) {
        s = msg(v, "titleOfSelectedItem");
    } else if (kind == FARO_UI_TEXT || kind == FARO_UI_FIELD) {
        s = msg(v, "stringValue");
    }
    FaroStr out = s == NULL ? faro_str_static("", 0) : from_ns(s);
    objc_autoreleasePoolPop(pool);
    return out;
}

int64_t faro_ui_num_of(int64_t id_, int64_t prop) {
    if (id_ == 0) {
        return tasks.scope != NULL && !faro_task_scope_is_cancelled(tasks.scope);
    }
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t out = 0;
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    if (prop == FARO_UI_P_ENABLED) {
        out = kind == FARO_UI_AREA ? msg_is(msg(v, "documentView"), "isEditable") : msg_is(v, "isEnabled");
    } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SELECT) {
        out = msg_get(v, "indexOfSelectedItem");
    } else if (prop == FARO_UI_P_VALUE) {
        out = kind == FARO_UI_PROGRESS && msg_is(v, "isIndeterminate") ? -1 : (int64_t)round(msg_get_double(v, "doubleValue"));
    } else if (prop == FARO_UI_P_CHECKED) {
        out = msg_get(v, "state");
    } else if (prop == FARO_UI_P_CONTENT) {
        out = (int64_t)msg_get_rect(msg(v, "documentView"), "frame").size.height;
    }
    objc_autoreleasePoolPop(pool);
    return out;
}

int64_t faro_ui_count(void) {
    return (int64_t)table.live;
}
