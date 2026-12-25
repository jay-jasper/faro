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

static void tell(int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (on_event != NULL) {
        (void)on_event(event_env, id, event, text, num);
    } else {
        faro_str_drop(text);
    }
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
    } else if (slot != NULL) {
        tell(id, FARO_UI_E_PRESSED, faro_str_static("", 0), 0);
    }
}

/* Whether an input method still puts letters together, which nobody may disturb. */
static bool is_composing(id field) {
    id editor = msg(field, "currentEditor");
    return editor != NULL && msg_is(editor, "hasMarkedText");
}

static void text_changed(id self, SEL cmd, id note) {
    (void)self;
    (void)cmd;
    id field = msg(note, "object");
    if (!is_composing(field)) {
        tell(msg_get(field, "tag"), FARO_UI_E_TEXT, from_ns(msg(field, "stringValue")), 0);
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
    add_method(t, "controlTextDidChange:", (IMP)text_changed, "v@:@");
    add_method(t, "control:textView:doCommandBySelector:", (IMP)field_command, "c@:@@:");
    add_method(t, "windowDidResize:", (IMP)window_resized, "v@:@");
    add_method(t, "windowWillClose:", (IMP)window_closes, "v@:@");
    add_method(t, "applicationShouldTerminate:", (IMP)wants_to_quit, "Q@:@");
    objc_registerClassPair((Class)t);
}

/* ---- The window. */

static id c_ns(const char *s) {
    return to_ns(faro_str_static(s, strlen(s)));
}

static id add_menu(id bar, const char *title) {
    id item = msg(msg(msg(cls("NSMenuItem"), "alloc"), "init"), "autorelease");
    id menu = msg(msg_id(msg(cls("NSMenu"), "alloc"), "initWithTitle:", c_ns(title)), "autorelease");
    msg_id(item, "setSubmenu:", menu);
    msg_id(bar, "addItem:", item);
    return menu;
}

static void add_item(id menu, id title, const char *action, const char *key) {
    CALL(id, id, SEL, id)(menu, sel_registerName("addItemWithTitle:action:keyEquivalent:"), title, sel_registerName(action), c_ns(key));
}

/* Without these, Command-C and its kind do nothing in a text field. */
static void make_menus(id app, FaroStr title) {
    id bar = msg(msg(msg(cls("NSMenu"), "alloc"), "init"), "autorelease");
    id own = add_menu(bar, "");
    add_item(own, msg_id(c_ns("Quit "), "stringByAppendingString:", to_ns(title)), "terminate:", "q");
    id edit = add_menu(bar, "Edit");
    add_item(edit, c_ns("Undo"), "undo:", "z");
    add_item(edit, c_ns("Redo"), "redo:", "Z");
    add_item(edit, c_ns("Cut"), "cut:", "x");
    add_item(edit, c_ns("Copy"), "copy:", "c");
    add_item(edit, c_ns("Paste"), "paste:", "v");
    add_item(edit, c_ns("Select All"), "selectAll:", "a");
    msg_id(app, "setMainMenu:", bar);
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
    make_menus(app, title);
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
    objc_autoreleasePoolPop(pool);
}

void faro_ui_loop(void) {
    void *pool = objc_autoreleasePoolPush();
    id app = msg(cls("NSApplication"), "sharedApplication");
    msg_int(app, "setActivationPolicy:", 0);
    msg(window, "center");
    msg_id(window, "makeKeyAndOrderFront:", NULL);
    msg_bool(app, "activateIgnoringOtherApps:", true);
    msg(app, "run");
    objc_autoreleasePoolPop(pool);
}

void faro_ui_close(void) {
    void *pool = objc_autoreleasePoolPush();
    on_event = NULL;
    event_env = NULL;
    msg_id(window, "setDelegate:", NULL);
    msg_id(msg(cls("NSApplication"), "sharedApplication"), "setDelegate:", NULL);
    msg(window, "close");
    msg(content, "release");
    msg(window, "release");
    msg(target, "release");
    window = NULL;
    content = NULL;
    target = NULL;
    faro_ui_table_free(&table);
    objc_autoreleasePoolPop(pool);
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
    } else {
        const char *name = kind == FARO_UI_BUTTON ? "buttonWithTitle:target:action:" : "checkboxWithTitle:target:action:";
        v = CALL(id, id, id, SEL)(cls("NSButton"), sel_registerName(name), none, target, sel_registerName("used:"));
    }
    if (kind != FARO_UI_SCROLL) {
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
    if (prop == FARO_UI_P_LABEL) {
        msg_id(v, "setAccessibilityLabel:", to_ns(text));
    } else if (kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX) {
        msg_id(v, "setTitle:", to_ns(text));
    } else if (kind != FARO_UI_FIELD || !is_composing(v)) {
        /* While somebody composes, the text that they get comes as an event soon. */
        msg_id(v, "setStringValue:", to_ns(text));
        id editor = kind == FARO_UI_FIELD ? msg(v, "currentEditor") : NULL;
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
    if (prop == FARO_UI_P_CONTENT) {
        id inside = msg(v, "documentView");
        CGSize size = {msg_get_rect(v, "frame").size.width, (double)value};
        CALL(void, CGSize)(inside, sel_registerName("setFrameSize:"), size);
    } else if (kind == FARO_UI_SCROLL) {
        /* A scroll has no text and is never off. */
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
    } else if (prop == FARO_UI_P_TONE && kind != FARO_UI_CHECKBOX) {
        const char *color = value == 1 ? "secondaryLabelColor" : value == 2 ? "controlAccentColor" : value == 3 ? "systemRedColor" : "labelColor";
        msg_id(v, "setTextColor:", msg(cls("NSColor"), color));
    }
    objc_autoreleasePoolPop(pool);
}

int64_t faro_ui_measure(int64_t id_, int64_t max_width) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    CGSize size;
    if (faro_ui_slot(&table, id_)->kind == FARO_UI_TEXT) {
        CGRect room = CGRectMake(0, 0, max_width > 0 ? (double)max_width : 1, 1e6);
        size = CALL(CGSize, CGRect)(msg(v, "cell"), sel_registerName("cellSizeForBounds:"), room);
    } else {
        size = msg_size(v, "intrinsicContentSize");
        /* A field has no width of its own. */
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
    if (slot->kind == FARO_UI_FIELD) {
        msg_id(v, "setDelegate:", NULL);
    }
    faro_ui_table_remove(&table, slot);
    msg(v, "removeFromSuperview");
    objc_autoreleasePoolPop(pool);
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
    id v = control_of(id_);
    if (event == FARO_UI_E_TEXT) {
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
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    const char *name = prop == FARO_UI_P_LABEL ? "accessibilityLabel" : kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX ? "title" : "stringValue";
    id s = kind == FARO_UI_SCROLL && prop != FARO_UI_P_LABEL ? NULL : msg(v, name);
    FaroStr out = s == NULL ? faro_str_static("", 0) : from_ns(s);
    objc_autoreleasePoolPop(pool);
    return out;
}

int64_t faro_ui_num_of(int64_t id_, int64_t prop) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t out = 0;
    if (prop == FARO_UI_P_ENABLED) {
        out = msg_is(v, "isEnabled");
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
