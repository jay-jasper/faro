/* std/ui on iOS: UIKit through the Objective-C runtime, in plain C11.
 *
 * iOS ends an app without coming back from its loop, so nothing after `ui_run` runs. */
#include "faro_ui_apple.h"

#include <stdio.h>

extern id const UIFontTextStyleBody;
extern id const UIFontTextStyleTitle1;
extern id const UIFontTextStyleHeadline;
extern id const UIFontTextStyleCaption1;
extern id const UTTypeItem;
extern id NSHomeDirectory(void);
int UIApplicationMain(int argc, char **argv, id app_class, id delegate_class);

enum { TAP = 1 << 6, VALUE_CHANGED = 1 << 12, EDITED = 1 << 17 };

/* All controls are in `content`, which is in `root`, the view of the window. */
static id root;
static id content;
static id window;
static id screen;
static id target;
/* Opens the menus of the program, since phones have no menu bar. */
static id menu_button;
static id menu_height;
/* What the program said last; see faro_ui_menus. */
static id menu_lines;
/* Of each item of the menus, whether it is on. */
static char *items_on;
static size_t n_items;
/* Questions, as an array of pointers; the first one shows. */
static id asked;
static FaroUiAsk *waiting;
static CGSize size_told;
static bool is_shown;
/* The clipboard of a window that nobody sees. */
static id own_board;
/* The options of a select. */
static char options_key;
static char chosen_key;

/* ---- Blocks, which UIKit wants for menus and answers: these two take nothing along. */

extern void *_NSConcreteGlobalBlock[];

typedef struct {
    unsigned long reserved;
    unsigned long size;
} BlockInfo;

typedef struct {
    void *isa;
    int flags;
    int reserved;
    void (*run)(void *block, id action);
    const BlockInfo *info;
} Block;

static const BlockInfo block_info = {0, sizeof(Block)};

#define BLOCK(f) {_NSConcreteGlobalBlock, 1 << 28, 0, f, &block_info}

static bool msg_is_able(id o, const char *name) {
    return CALL(BOOL, SEL)(o, sel_registerName("respondsToSelector:"), sel_registerName(name));
}
static float msg_get_float(id o, const char *name) {
    return ((float (*)(id, SEL))objc_msgSend)(o, sel_registerName(name));
}

/* ---- What the system calls. */

static void used(int64_t id_, id sender) {
    FaroUiSlot *slot = faro_ui_slot(&table, id_);
    if (slot != NULL && slot->kind == FARO_UI_CHECKBOX) {
        tell(id_, FARO_UI_E_TOGGLED, faro_str_static("", 0), msg_is(sender, "isOn"));
    } else if (slot != NULL && slot->kind == FARO_UI_SLIDER) {
        tell(id_, FARO_UI_E_PICKED, faro_str_static("", 0), (int64_t)lroundf(msg_get_float(sender, "value")));
    } else if (slot != NULL && slot->kind == FARO_UI_FIELD) {
        /* Not while an input method still puts letters together. */
        if (msg(sender, "markedTextRange") == NULL) {
            tell(id_, FARO_UI_E_TEXT, from_ns(msg(sender, "text")), 0);
        }
    } else if (slot != NULL) {
        tell(id_, FARO_UI_E_PRESSED, faro_str_static("", 0), 0);
    }
}

static void control_used(id self, SEL cmd, id sender) {
    (void)self;
    (void)cmd;
    used(msg_get(sender, "tag"), sender);
}

static BOOL field_returns(id self, SEL cmd, id field) {
    (void)self;
    (void)cmd;
    tell(msg_get(field, "tag"), FARO_UI_E_SUBMITTED, faro_str_static("", 0), 0);
    return NO;
}

static void area_changed(id self, SEL cmd, id area) {
    (void)self;
    (void)cmd;
    if (msg(area, "markedTextRange") == NULL) {
        tell(msg_get(area, "tag"), FARO_UI_E_TEXT, from_ns(msg(area, "text")), 0);
    }
}

static double top_of(id scroll) {
    return ((CGPoint(*)(id, SEL))objc_msgSend)(scroll, sel_registerName("contentOffset")).y;
}

static void scrolled(id self, SEL cmd, id scroll) {
    (void)self;
    (void)cmd;
    FaroUiSlot *slot = faro_ui_slot(&table, msg_get(scroll, "tag"));
    /* An area scrolls too, and at an end the inside can be drawn too far for a moment. */
    if (slot != NULL && slot->kind == FARO_UI_SCROLL) {
        double top = top_of(scroll);
        tell(slot->id, FARO_UI_E_SCROLLED, faro_str_static("", 0), top < 0 ? 0 : (int64_t)top);
    }
}

/* A tap beside the controls puts the keyboard away. */
static void tapped_beside(id self, SEL cmd, id touches, id event) {
    (void)self;
    (void)cmd;
    (void)touches;
    (void)event;
    CALL(BOOL, BOOL)(root, sel_registerName("endEditing:"), YES);
}

/* The window turns, the keyboard comes, or the menus do. */
static void content_laid_out(id self, SEL cmd) {
    struct objc_super super = {self, objc_getClass("UIView")};
    ((void (*)(struct objc_super *, SEL))objc_msgSendSuper)(&super, cmd);
    CGSize size = msg_get_rect(self, "bounds").size;
    if (self == content && (size.width != size_told.width || size.height != size_told.height)) {
        size_told = size;
        tell(0, FARO_UI_E_RESIZED, faro_str_static("", 0), pack(CGSizeMake(floor(size.width), floor(size.height))));
    }
}

static void show_answer(void);

static void answer(bool is_yes, FaroStr text) {
    FaroUiAsk *a = ((void *(*)(id, SEL))objc_msgSend)(msg(asked, "firstObject"), sel_registerName("pointerValue"));
    CALL(void, unsigned long)(asked, sel_registerName("removeObjectAtIndex:"), 0);
    faro_ui_answer(a, is_yes, text);
    tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
    show_answer();
}

static id alert;

static void said_yes(void *block, id action) {
    (void)block;
    (void)action;
    FaroUiAsk *a = ((void *(*)(id, SEL))objc_msgSend)(msg(asked, "firstObject"), sel_registerName("pointerValue"));
    if (a->kind != FARO_UI_SAVE) {
        answer(true, faro_str_static("", 0));
        return;
    }
    id name = msg(msg(msg(msg(alert, "textFields"), "firstObject"), "text"), "lastPathComponent");
    bool is_named = msg_get(name, "length") > 0;
    id documents = msg_id(NSHomeDirectory(), "stringByAppendingPathComponent:", c_ns("Documents"));
    answer(is_named, is_named ? from_ns(msg_id(documents, "stringByAppendingPathComponent:", name)) : faro_str_static("", 0));
}

static void said_no(void *block, id action) {
    (void)block;
    (void)action;
    answer(false, faro_str_static("", 0));
}

static const Block yes_block = BLOCK(said_yes);
static const Block no_block = BLOCK(said_no);

static void files_picked(id self, SEL cmd, id picker, id urls) {
    (void)self;
    (void)cmd;
    (void)picker;
    answer(true, from_ns(msg(msg(urls, "firstObject"), "path")));
}

static void no_file_picked(id self, SEL cmd, id picker) {
    (void)self;
    (void)cmd;
    (void)picker;
    answer(false, faro_str_static("", 0));
}

static void add_answer(id to, id title, long style, const Block *block) {
    id action = CALL(id, id, long, const void *)(cls("UIAlertAction"), sel_registerName("actionWithTitle:style:handler:"), title, style, block);
    msg_id(to, "addAction:", action);
}

/* Shows the first question that waits. */
static void show_answer(void) {
    id first = msg(asked, "firstObject");
    if (first == NULL || !is_shown) {
        return;
    }
    FaroUiAsk *a = ((void *(*)(id, SEL))objc_msgSend)(first, sel_registerName("pointerValue"));
    id shows;
    if (a->kind == FARO_UI_OPEN) {
        id kinds = msg_id(cls("NSArray"), "arrayWithObject:", UTTypeItem);
        shows = msg(CALL(id, id, BOOL)(msg(cls("UIDocumentPickerViewController"), "alloc"), sel_registerName("initForOpeningContentTypes:asCopy:"), kinds, YES), "autorelease");
        msg_id(shows, "setDelegate:", target);
    } else {
        shows = CALL(id, id, id, long)(
            cls("UIAlertController"), sel_registerName("alertControllerWithTitle:message:preferredStyle:"), to_ns(a->title),
            a->kind == FARO_UI_SAVE ? NULL : to_ns(a->detail), 1);
        alert = shows;
        /* Apps have no places for files but their own, so only the name is asked for. */
        if (a->kind == FARO_UI_SAVE) {
            CALL(void, const void *)(shows, sel_registerName("addTextFieldWithConfigurationHandler:"), NULL);
            msg_id(msg(msg(shows, "textFields"), "firstObject"), "setText:", to_ns(a->detail));
        }
        id ok = a->kind == FARO_UI_SAVE ? c_ns("OK") : to_ns(a->yes);
        if (a->kind == FARO_UI_CONFIRM) {
            add_answer(shows, to_ns(a->no), 1, &no_block);
        } else if (a->kind == FARO_UI_SAVE) {
            /* UIKit has this word in every language. */
            id kit = msg_id(cls("NSBundle"), "bundleForClass:", cls("UIApplication"));
            add_answer(shows, CALL(id, id, id, id)(kit, sel_registerName("localizedStringForKey:value:table:"), c_ns("Cancel"), c_ns("Cancel"), NULL), 1, &no_block);
        }
        add_answer(shows, ok, 0, &yes_block);
    }
    CALL(void, id, BOOL, const void *)(screen, sel_registerName("presentViewController:animated:completion:"), shows, YES, NULL);
}

static void show_questions(id self, SEL cmd, id nothing) {
    (void)self;
    (void)cmd;
    (void)nothing;
    show_answer();
}

/* ---- The app. */

static void pin(id view, const char *side, id to, const char *other_side) {
    msg_bool(msg_id(msg(view, side), "constraintEqualToAnchor:", msg(to, other_side)), "setActive:", true);
}

static void scene_connects(id self, SEL cmd, id scene, id session, id options) {
    (void)self;
    (void)cmd;
    (void)session;
    (void)options;
    window = msg_id(msg(cls("UIWindow"), "alloc"), "initWithWindowScene:", scene);
    screen = msg(msg(cls("UIViewController"), "alloc"), "init");
    msg_id(screen, "setView:", root);
    msg_id(window, "setRootViewController:", screen);
    msg(window, "makeKeyAndVisible");
    is_shown = true;
    show_answer();
}

static id scene_settings(id self, SEL cmd, id app, id session, id options) {
    (void)self;
    (void)cmd;
    (void)app;
    (void)options;
    id settings = msg(CALL(id, id, id)(msg(cls("UISceneConfiguration"), "alloc"), sel_registerName("initWithName:sessionRole:"), NULL, msg(session, "role")), "autorelease");
    CALL(void, Class)(settings, sel_registerName("setDelegateClass:"), objc_getClass("FaroUiScene"));
    return settings;
}

static void make_classes(void) {
    if (objc_getClass("FaroUiView") != Nil) {
        return;
    }
    id view = new_class("FaroUiView", "UIView");
    add_method(view, "layoutSubviews", (IMP)content_laid_out, "v@:");
    add_method(view, "touchesEnded:withEvent:", (IMP)tapped_beside, "v@:@@");
    objc_registerClassPair((Class)view);
    id t = new_class("FaroUiTarget", "NSObject");
    class_addProtocol((Class)t, objc_getProtocol("UIDocumentPickerDelegate"));
    add_method(t, "used:", (IMP)control_used, "v@:@");
    add_method(t, "ask:", (IMP)show_questions, "v@:@");
    add_method(t, "textFieldShouldReturn:", (IMP)field_returns, "B@:@");
    add_method(t, "textViewDidChange:", (IMP)area_changed, "v@:@");
    add_method(t, "scrollViewDidScroll:", (IMP)scrolled, "v@:@");
    add_method(t, "documentPicker:didPickDocumentsAtURLs:", (IMP)files_picked, "v@:@@");
    add_method(t, "documentPickerWasCancelled:", (IMP)no_file_picked, "v@:@");
    objc_registerClassPair((Class)t);
    id app = new_class("FaroUiApp", "UIResponder");
    class_addProtocol((Class)app, objc_getProtocol("UIApplicationDelegate"));
    add_method(app, "application:configurationForConnectingSceneSession:options:", (IMP)scene_settings, "@@:@@@");
    objc_registerClassPair((Class)app);
    id scene = new_class("FaroUiScene", "UIResponder");
    class_addProtocol((Class)scene, objc_getProtocol("UIWindowSceneDelegate"));
    add_method(scene, "scene:willConnectToSession:options:", (IMP)scene_connects, "v@:@@@");
    objc_registerClassPair((Class)scene);
}

static id new_view(const char *class, CGRect frame) {
    return msg(CALL(id, CGRect)(msg(cls(class), "alloc"), sel_registerName("initWithFrame:"), frame), "autorelease");
}

/* Has the size of what is in it until the window gives it one. */
void faro_ui_open(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    void *pool = objc_autoreleasePoolPush();
    (void)title; /* the name of an app is in its Info.plist */
    if (root != NULL) {
        faro_trap("ui", "a program has one window", __FILE__, (uint32_t)__LINE__);
    }
    make_classes();
    size_told = CGSizeMake((double)width, (double)height);
    CGRect frame = CGRectMake(0, 0, (double)width, (double)height);
    target = msg(msg(cls("FaroUiTarget"), "alloc"), "init");
    asked = msg(msg(cls("NSMutableArray"), "alloc"), "init");
    root = msg(new_view("UIView", frame), "retain");
    msg_id(root, "setBackgroundColor:", msg(cls("UIColor"), "systemBackgroundColor"));
    content = msg(new_view("FaroUiView", frame), "retain");
    msg_bool(content, "setClipsToBounds:", true);
    msg_id(root, "addSubview:", content);
    on_event = handler;
    event_env = env;
    faro_ui_tasks_begin(&tasks);
    objc_autoreleasePoolPop(pool);
}

void faro_ui_loop(void) {
    void *pool = objc_autoreleasePoolPush();
    menu_button = msg(CALL(id, long)(cls("UIButton"), sel_registerName("buttonWithType:"), 1), "retain");
    CALL(void, id, unsigned long)(menu_button, sel_registerName("setImage:forState:"), msg_id(cls("UIImage"), "systemImageNamed:", c_ns("ellipsis.circle")), 0);
    msg_bool(menu_button, "setShowsMenuAsPrimaryAction:", true);
    msg_id(root, "addSubview:", menu_button);
    msg_bool(menu_button, "setTranslatesAutoresizingMaskIntoConstraints:", false);
    msg_bool(content, "setTranslatesAutoresizingMaskIntoConstraints:", false);
    id safe = msg(root, "safeAreaLayoutGuide");
    menu_height = msg(CALL(id, double)(msg(menu_button, "heightAnchor"), sel_registerName("constraintEqualToConstant:"), 0), "retain");
    msg_bool(menu_height, "setActive:", true);
    msg_bool(CALL(id, double)(msg(menu_button, "widthAnchor"), sel_registerName("constraintEqualToConstant:"), 44), "setActive:", true);
    pin(menu_button, "topAnchor", safe, "topAnchor");
    pin(menu_button, "trailingAnchor", safe, "trailingAnchor");
    pin(content, "topAnchor", menu_button, "bottomAnchor");
    pin(content, "leadingAnchor", safe, "leadingAnchor");
    pin(content, "trailingAnchor", safe, "trailingAnchor");
    /* The top of the keyboard, or the end of the safe area while there is none. */
    pin(content, "bottomAnchor", msg(root, "keyboardLayoutGuide"), "topAnchor");
    faro_ui_menus(faro_str_static(NULL, 0));
    (void)tasks_in_loop();
    objc_autoreleasePoolPop(pool);
    static char name[] = "faro";
    static char *args[] = {name, NULL};
    (void)UIApplicationMain(1, args, NULL, c_ns("FaroUiApp"));
}

/* Only tests come here; see the top. */
void faro_ui_close(void) {
    void *pool = objc_autoreleasePoolPush();
    on_event = NULL;
    event_env = NULL;
    faro_ui_tasks_end(&tasks);
    for (size_t i = 0; i < table.len; i++) {
        FaroUiSlot slot = table.slots[i];
        if (slot.control != NULL && (slot.kind == FARO_UI_FIELD || slot.kind == FARO_UI_AREA || slot.kind == FARO_UI_SCROLL)) {
            msg_id(slot.control, "setDelegate:", NULL);
        }
    }
    msg(content, "removeFromSuperview");
    msg(content, "release");
    msg(root, "release");
    msg(target, "release");
    msg(asked, "release");
    msg(own_board, "release");
    msg(menu_lines, "release");
    faro_ui_ask_free(waiting);
    free(items_on);
    items_on = NULL;
    n_items = 0;
    waiting = NULL;
    content = root = target = asked = own_board = menu_lines = NULL;
    faro_ui_table_free(&table);
    objc_autoreleasePoolPop(pool);
}

/* ---- Menus, questions and the clipboard. */

static void item_chosen(void *block, id action) {
    (void)block;
    tell(0, FARO_UI_E_CHOSEN, faro_str_static("", 0), msg_get(msg(action, "identifier"), "integerValue"));
}

static const Block item_block = BLOCK(item_chosen);

static id new_item(id title, size_t number, const Block *block) {
    char name[24];
    (void)snprintf(name, sizeof name, "%zu", number);
    return CALL(id, id, id, id, const void *)(cls("UIAction"), sel_registerName("actionWithTitle:image:identifier:handler:"), title, NULL, c_ns(name), block);
}

static id new_menu(id title, unsigned long options, id children) {
    return CALL(id, id, id, id, unsigned long, id)(
        cls("UIMenu"), sel_registerName("menuWithTitle:image:identifier:options:children:"), title, NULL, NULL, options, children);
}

static void show_menus(void) {
    id menus = msg(cls("NSMutableArray"), "array");
    id items = NULL;
    id group = NULL;
    id title = NULL;
    size_t number = 0;
    FaroStr all = from_ns(menu_lines);
    FaroStr rest = faro_str_static(all.data, all.len);
    /* A menu is a list of groups, with lines between them. */
    while (rest.len > 0 || items != NULL) {
        FaroStr line = faro_ui_cut(&rest, '\n');
        if (line.len == 0 || line.data[0] != '\t') {
            if (items != NULL) {
                msg_id(items, "addObject:", new_menu(c_ns(""), 1, group));
                msg_id(menus, "addObject:", new_menu(title, 0, items));
            }
            items = line.len == 0 ? NULL : msg(cls("NSMutableArray"), "array");
            group = msg(cls("NSMutableArray"), "array");
            title = to_ns(line);
            continue;
        }
        (void)faro_ui_cut(&line, '\t');
        FaroStr words = faro_ui_cut(&line, '\t');
        (void)faro_ui_cut(&line, '\t');
        if (words.len == 0) {
            msg_id(items, "addObject:", new_menu(c_ns(""), 1, group));
            group = msg(cls("NSMutableArray"), "array");
        } else {
            id item = new_item(to_ns(words), number, &item_block);
            CALL(void, unsigned long)(item, sel_registerName("setAttributes:"), line.len > 0 && line.data[0] == '1' ? 0 : 1);
            msg_id(group, "addObject:", item);
        }
        number++;
    }
    faro_str_drop(all);
    bool has_menus = msg_get(menus, "count") > 0;
    msg_id(menu_button, "setMenu:", has_menus ? new_menu(c_ns(""), 0, menus) : NULL);
    msg_bool(menu_button, "setHidden:", !has_menus);
    msg_double(menu_height, "setConstant:", has_menus ? 44 : 0);
}

/* Without data: shows the ones that are there. */
void faro_ui_menus(FaroStr lines) {
    void *pool = objc_autoreleasePoolPush();
    if (lines.data != NULL) {
        msg(menu_lines, "release");
        menu_lines = msg(to_ns(lines), "retain");
        n_items = 0;
        free(items_on);
        items_on = malloc(lines.len + 1);
        if (items_on == NULL) {
            faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
        }
        FaroStr rest = faro_str_static(lines.data, lines.len);
        while (rest.len > 0) {
            FaroStr line = faro_ui_cut(&rest, '\n');
            if (line.len > 0 && line.data[0] == '\t') {
                items_on[n_items++] = line.data[line.len - 1];
            }
        }
    }
    if (menu_button != NULL) {
        show_menus();
    }
    objc_autoreleasePoolPop(pool);
}

void faro_ui_ask(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *env) {
    FaroUiAsk *a = faro_ui_ask_new(kind, title, detail, yes, no, handler, env);
    if (window == NULL && menu_button == NULL) {
        faro_ui_ask_free(waiting);
        waiting = a;
        return;
    }
    void *pool = objc_autoreleasePoolPush();
    msg_id(asked, "addObject:", CALL(id, const void *)(cls("NSValue"), sel_registerName("valueWithPointer:"), a));
    if (msg_get(asked, "count") == 1) {
        /* Not from here, since what happened before is not handled to its end yet. */
        CALL(void, SEL, id, double)(target, sel_registerName("performSelector:withObject:afterDelay:"), sel_registerName("ask:"), NULL, 0);
    }
    objc_autoreleasePoolPop(pool);
}

void faro_ui_copy(FaroStr text) {
    void *pool = objc_autoreleasePoolPush();
    if (is_shown) {
        msg_id(msg(cls("UIPasteboard"), "generalPasteboard"), "setString:", to_ns(text));
    } else {
        msg(own_board, "release");
        own_board = msg(to_ns(text), "retain");
    }
    objc_autoreleasePoolPop(pool);
}

void faro_ui_paste(FaroUiHandler handler, void *env) {
    void *pool = objc_autoreleasePoolPush();
    id s = is_shown ? msg(msg(cls("UIPasteboard"), "generalPasteboard"), "string") : own_board;
    FaroStr text = s == NULL ? faro_str_static("", 0) : from_ns(s);
    /* A handler that waits must not do it inside of the pool, which belongs to the thread. */
    objc_autoreleasePoolPop(pool);
    (void)handler(env, 0, 0, text, 1);
    tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
}

/* ---- The controls. A checkbox is a stack with its words and a switch, and progress is one with a bar and
 * a wheel, of which one shows. */

static id part(id stack, unsigned long number) {
    return CALL(id, unsigned long)(msg(stack, "arrangedSubviews"), sel_registerName("objectAtIndex:"), number);
}

static id font_of(id style) {
    return msg_id(cls("UIFont"), "preferredFontForTextStyle:", style);
}

static id new_stack(id first, id second) {
    id v = new_view("UIStackView", CGRectMake(0, 0, 0, 0));
    msg_int(v, "setAlignment:", 3);
    msg_double(v, "setSpacing:", 8);
    msg_id(v, "addArrangedSubview:", first);
    msg_id(v, "addArrangedSubview:", second);
    return v;
}

static id new_words(void) {
    id v = new_view("UILabel", CGRectMake(0, 0, 0, 0));
    msg_int(v, "setNumberOfLines:", 0);
    msg_id(v, "setFont:", font_of(UIFontTextStyleBody));
    return v;
}

static void on_use(id v, unsigned long what) {
    CALL(void, id, SEL, unsigned long)(v, sel_registerName("addTarget:action:forControlEvents:"), target, sel_registerName("used:"), what);
}

static void option_chosen(void *block, id action) {
    (void)block;
    id v = msg(action, "sender");
    long chosen = msg_get(msg(action, "identifier"), "integerValue");
    faro_ui_set_num(msg_get(v, "tag"), FARO_UI_P_VALUE, chosen);
    tell(msg_get(v, "tag"), FARO_UI_E_PICKED, faro_str_static("", 0), chosen);
}

static const Block option_block = BLOCK(option_chosen);

static long chosen_of(id v) {
    return msg_get(objc_getAssociatedObject(v, &chosen_key), "integerValue");
}

/* Writes the option that is chosen on the button, and marks it in its menu. */
static void show_options(id v) {
    id options = objc_getAssociatedObject(v, &options_key);
    long chosen = chosen_of(v);
    long count = msg_get(options, "count");
    id items = msg(cls("NSMutableArray"), "array");
    for (long i = 0; i < count; i++) {
        id item = new_item(CALL(id, unsigned long)(options, sel_registerName("objectAtIndex:"), (unsigned long)i), (size_t)i, &option_block);
        msg_int(item, "setState:", i == chosen);
        msg_id(items, "addObject:", item);
    }
    msg_id(v, "setMenu:", new_menu(c_ns(""), 0, items));
    id title = chosen < 0 || chosen >= count ? c_ns("") : CALL(id, unsigned long)(options, sel_registerName("objectAtIndex:"), (unsigned long)chosen);
    CALL(void, id, unsigned long)(v, sel_registerName("setTitle:forState:"), title, 0);
}

static id new_button(const char *look) {
    id v = CALL(id, long)(cls("UIButton"), sel_registerName("buttonWithType:"), 1);
    msg_id(v, "setConfiguration:", msg(cls("UIButtonConfiguration"), look));
    return v;
}

void faro_ui_create(int64_t id_, int64_t kind, int64_t parent) {
    void *pool = objc_autoreleasePoolPush();
    CGRect zero = CGRectMake(0, 0, 0, 0);
    id v = NULL;
    /* What has the number, if not all of it. */
    id used_part = NULL;
    if (kind == FARO_UI_TEXT) {
        v = new_words();
    } else if (kind == FARO_UI_FIELD) {
        v = new_view("UITextField", zero);
        msg_int(v, "setBorderStyle:", 3);
        msg_id(v, "setFont:", font_of(UIFontTextStyleBody));
        msg_id(v, "setDelegate:", target);
        on_use(v, EDITED);
    } else if (kind == FARO_UI_SCROLL) {
        v = new_view("UIScrollView", zero);
        msg_int(v, "setContentInsetAdjustmentBehavior:", 2);
        /* Drawing it down puts the keyboard away. */
        msg_int(v, "setKeyboardDismissMode:", 2);
        msg_bool(v, "setAlwaysBounceVertical:", true);
        msg_id(v, "setDelegate:", target);
    } else if (kind == FARO_UI_AREA) {
        v = new_view("UITextView", zero);
        msg_id(v, "setFont:", font_of(UIFontTextStyleBody));
        msg_id(v, "setBackgroundColor:", msg(cls("UIColor"), "secondarySystemBackgroundColor"));
        msg_double(msg(v, "layer"), "setCornerRadius:", 8);
        msg_id(v, "setDelegate:", target);
    } else if (kind == FARO_UI_SELECT) {
        v = new_button("grayButtonConfiguration");
        msg_bool(v, "setShowsMenuAsPrimaryAction:", true);
        id look = msg(v, "configuration");
        if (msg_is_able(look, "setIndicator:")) {
            msg_int(look, "setIndicator:", 2);
            msg_id(v, "setConfiguration:", look);
        }
    } else if (kind == FARO_UI_SLIDER) {
        v = new_view("UISlider", zero);
        on_use(v, VALUE_CHANGED);
    } else if (kind == FARO_UI_PROGRESS) {
        id wheel = msg(CALL(id, long)(msg(cls("UIActivityIndicatorView"), "alloc"), sel_registerName("initWithActivityIndicatorStyle:"), 100), "autorelease");
        v = new_stack(new_view("UIProgressView", zero), wheel);
    } else if (kind == FARO_UI_IMAGE) {
        v = new_view("UIImageView", zero);
        /* Smaller or larger, but never out of shape. */
        msg_int(v, "setContentMode:", 1);
        msg_bool(v, "setIsAccessibilityElement:", false);
    } else if (kind == FARO_UI_CHECKBOX) {
        used_part = new_view("UISwitch", zero);
        id words = new_words();
        /* The switch says the words. */
        msg_bool(words, "setIsAccessibilityElement:", false);
        v = new_stack(words, used_part);
        on_use(used_part, VALUE_CHANGED);
    } else {
        v = new_button("grayButtonConfiguration");
        on_use(v, TAP);
    }
    msg_int(used_part == NULL ? v : used_part, "setTag:", (long)id_);
    msg_id(parent == 0 ? content : control_of(parent), "addSubview:", v);
    faro_ui_table_add(&table, id_, kind, v);
    objc_autoreleasePoolPop(pool);
}

/* The file at `path`, or the one in the app of that name. */
static id picture(id path) {
    id image = msg_id(cls("UIImage"), "imageWithContentsOfFile:", path);
    if (image == NULL && !msg_is(path, "isAbsolutePath")) {
        id bundle = msg(msg(cls("NSBundle"), "mainBundle"), "bundlePath");
        image = msg_id(cls("UIImage"), "imageWithContentsOfFile:", msg_id(bundle, "stringByAppendingPathComponent:", path));
    }
    return image;
}

void faro_ui_set_text(int64_t id_, int64_t prop, FaroStr text) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    if (prop == FARO_UI_P_LABEL) {
        id named = kind == FARO_UI_CHECKBOX ? part(v, 1) : kind == FARO_UI_PROGRESS ? part(v, 0) : v;
        msg_id(named, "setAccessibilityLabel:", to_ns(text));
        if (kind == FARO_UI_IMAGE) {
            msg_bool(v, "setIsAccessibilityElement:", text.len > 0);
        }
    } else if (prop == FARO_UI_P_ITEMS) {
        id options = msg(cls("NSMutableArray"), "array");
        FaroStr rest = faro_str_static(text.data, text.len);
        while (rest.len > 0) {
            msg_id(options, "addObject:", to_ns(faro_ui_cut(&rest, '\n')));
        }
        objc_setAssociatedObject(v, &options_key, options, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        show_options(v);
    } else if (kind == FARO_UI_IMAGE) {
        msg_id(v, "setImage:", picture(to_ns(text)));
    } else if (kind == FARO_UI_BUTTON) {
        CALL(void, id, unsigned long)(v, sel_registerName("setTitle:forState:"), to_ns(text), 0);
    } else if (kind == FARO_UI_CHECKBOX) {
        msg_id(part(v, 0), "setText:", to_ns(text));
        if (msg_get(msg(part(v, 1), "accessibilityLabel"), "length") == 0) {
            msg_id(part(v, 1), "setAccessibilityLabel:", to_ns(text));
        }
    } else if (kind == FARO_UI_TEXT || ((kind == FARO_UI_FIELD || kind == FARO_UI_AREA) && msg(v, "markedTextRange") == NULL)) {
        /* While somebody composes, the text that they get comes as an event soon. */
        msg_id(v, "setText:", to_ns(text));
    }
    objc_autoreleasePoolPop(pool);
}

static void set_float(id v, const char *name, double value) {
    CALL(void, float)(v, sel_registerName(name), (float)value);
}

void faro_ui_set_num(int64_t id_, int64_t prop, int64_t value) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    if (prop == FARO_UI_P_FOCUS) {
        if (msg_is(v, "isFirstResponder")) {
            (void)msg_is(v, "resignFirstResponder");
        }
    } else if (prop == FARO_UI_P_CONTENT) {
        CGSize size = {msg_get_rect(v, "frame").size.width, (double)value};
        CALL(void, CGSize)(v, sel_registerName("setContentSize:"), size);
    } else if (prop == FARO_UI_P_ENABLED && kind == FARO_UI_AREA) {
        msg_bool(v, "setEditable:", value != 0);
    } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SELECT) {
        id chosen = CALL(id, long)(cls("NSNumber"), sel_registerName("numberWithLong:"), (long)value);
        objc_setAssociatedObject(v, &chosen_key, chosen, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        show_options(v);
    } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_PROGRESS) {
        msg_bool(part(v, 0), "setHidden:", value < 0);
        msg_bool(part(v, 1), "setHidden:", value >= 0);
        msg(part(v, 1), value < 0 ? "startAnimating" : "stopAnimating");
        set_float(part(v, 0), "setProgress:", (double)value / 1000);
    } else if (kind == FARO_UI_SCROLL || kind == FARO_UI_AREA || kind == FARO_UI_PROGRESS || kind == FARO_UI_IMAGE) {
        /* These have no style and are never off. */
    } else if (prop == FARO_UI_P_VALUE) {
        set_float(v, "setValue:", (double)value);
    } else if (prop == FARO_UI_P_LOW || prop == FARO_UI_P_HIGH) {
        set_float(v, prop == FARO_UI_P_LOW ? "setMinimumValue:" : "setMaximumValue:", (double)value);
    } else if (prop == FARO_UI_P_ENABLED) {
        msg_bool(kind == FARO_UI_CHECKBOX ? part(v, 1) : v, "setEnabled:", value != 0);
    } else if (prop == FARO_UI_P_CHECKED) {
        msg_bool(part(v, 1), "setOn:", value != 0);
    } else if (prop == FARO_UI_P_STYLE && (kind == FARO_UI_TEXT || kind == FARO_UI_FIELD || kind == FARO_UI_CHECKBOX)) {
        id style = value == 1 ? UIFontTextStyleTitle1 : value == 2 ? UIFontTextStyleHeadline : value == 3 ? UIFontTextStyleCaption1 : UIFontTextStyleBody;
        msg_id(kind == FARO_UI_CHECKBOX ? part(v, 0) : v, "setFont:", font_of(style));
    } else if (prop == FARO_UI_P_TONE && kind == FARO_UI_BUTTON) {
        id title = CALL(id, unsigned long)(v, sel_registerName("titleForState:"), 0);
        msg_id(v, "setConfiguration:", msg(cls("UIButtonConfiguration"), value == 2 ? "filledButtonConfiguration" : "grayButtonConfiguration"));
        CALL(void, id, unsigned long)(v, sel_registerName("setTitle:forState:"), title, 0);
        msg_id(v, "setTintColor:", value == 3 ? msg(cls("UIColor"), "systemRedColor") : NULL);
    } else if (prop == FARO_UI_P_TONE && (kind == FARO_UI_TEXT || kind == FARO_UI_FIELD)) {
        const char *color = value == 1 ? "secondaryLabelColor" : value == 2 ? "tintColor" : value == 3 ? "systemRedColor" : "labelColor";
        msg_id(v, "setTextColor:", msg(cls("UIColor"), color));
    }
    objc_autoreleasePoolPop(pool);
}

int64_t faro_ui_measure(int64_t id_, int64_t max_width) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    CGSize size;
    CGSize room = {max_width > 0 ? (double)max_width : 1, 1e6};
    int64_t kind = faro_ui_slot(&table, id_)->kind;
    if (kind == FARO_UI_SCROLL) {
        size = CGSizeMake(0, 0);
    } else if (kind == FARO_UI_AREA) {
        /* An area has no size of its own; this one shows about four lines. */
        size = CGSizeMake(200, 104);
    } else if (kind == FARO_UI_IMAGE) {
        id image = msg(v, "image");
        size = image == NULL ? CGSizeMake(0, 0) : msg_size(image, "size");
        if (size.width > room.width) {
            size = CGSizeMake(room.width, size.height * room.width / size.width);
        }
    } else if (kind == FARO_UI_CHECKBOX) {
        size = CALL(CGSize, CGSize)(part(v, 0), sel_registerName("sizeThatFits:"), room);
        CGSize knob = msg_size(part(v, 1), "intrinsicContentSize");
        size = CGSizeMake(size.width + 8 + knob.width, fmax(size.height, knob.height));
    } else if (kind == FARO_UI_PROGRESS) {
        size = CGSizeMake(100, 20);
    } else {
        size = CALL(CGSize, CGSize)(v, sel_registerName("sizeThatFits:"), room);
        if (kind == FARO_UI_SLIDER || kind == FARO_UI_FIELD) {
            /* These have no width of their own. */
            size.width = 100;
        }
        if (kind != FARO_UI_TEXT) {
            /* A finger needs this much. */
            size.height = fmax(size.height, 44);
        }
    }
    objc_autoreleasePoolPop(pool);
    return pack(size);
}

void faro_ui_place(int64_t id_, int64_t x, int64_t y, int64_t w, int64_t h) {
    void *pool = objc_autoreleasePoolPush();
    msg_rect(control_of(id_), "setFrame:", CGRectMake((double)x, (double)y, (double)w, (double)h));
    objc_autoreleasePoolPop(pool);
}

void faro_ui_remove(int64_t id_) {
    void *pool = objc_autoreleasePoolPush();
    id v = control_of(id_);
    FaroUiSlot *slot = faro_ui_slot(&table, id_);
    if (slot->kind == FARO_UI_FIELD || slot->kind == FARO_UI_AREA || slot->kind == FARO_UI_SCROLL) {
        msg_id(v, "setDelegate:", NULL);
    }
    faro_ui_table_remove(&table, slot);
    msg(v, "removeFromSuperview");
    objc_autoreleasePoolPop(pool);
}

void faro_ui_spawn(FaroUiHandler handler, void *env) {
    faro_ui_tasks_spawn(&tasks, handler, env);
}

/* ---- For tests. They have no UIApplication, which UIKit needs to send actions, so this calls what the
 * action would. */

void faro_ui_poke(int64_t id_, int64_t event, FaroStr text, int64_t num) {
    if (event == FARO_UI_E_WAIT) {
        wait_for_tasks(num);
        return;
    }
    void *pool = objc_autoreleasePoolPush();
    if (event == FARO_UI_E_RESIZED) {
        msg_rect(content, "setFrame:", CGRectMake(0, 0, (double)(num >> 32), (double)(num & 0xFFFFFFFF)));
        msg(content, "layoutIfNeeded");
    } else if (event == FARO_UI_E_ANSWER) {
        FaroUiAsk *a = waiting;
        waiting = NULL;
        if (a != NULL) {
            faro_ui_answer(a, num != 0, faro_str_dup(text));
            tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
        }
    } else if (event == FARO_UI_E_CHOSEN) {
        if (num >= 0 && (size_t)num < n_items && items_on[num] == '1') {
            tell(0, FARO_UI_E_CHOSEN, faro_str_static("", 0), num);
        }
    } else {
        id v = control_of(id_);
        int64_t kind = faro_ui_slot(&table, id_)->kind;
        if (event == FARO_UI_E_SCROLLED) {
            CALL(void, CGPoint)(v, sel_registerName("setContentOffset:"), CGPointMake(0, (double)num));
        } else if (faro_ui_num_of(id_, FARO_UI_P_ENABLED) == 0) {
            /* Nothing happens. */
        } else if (event == FARO_UI_E_TEXT) {
            msg_id(v, "setText:", to_ns(text));
            msg_id(target, kind == FARO_UI_AREA ? "textViewDidChange:" : "used:", v);
        } else if (event == FARO_UI_E_SUBMITTED) {
            CALL(BOOL, id)(target, sel_registerName("textFieldShouldReturn:"), v);
        } else if (event == FARO_UI_E_PICKED && kind == FARO_UI_SELECT) {
            faro_ui_set_num(id_, FARO_UI_P_VALUE, num);
            tell(id_, FARO_UI_E_PICKED, faro_str_static("", 0), num);
        } else if (event == FARO_UI_E_PICKED) {
            faro_ui_set_num(id_, FARO_UI_P_VALUE, num);
            used(id_, v);
        } else if (kind == FARO_UI_CHECKBOX) {
            msg_bool(part(v, 1), "setOn:", !msg_is(part(v, 1), "isOn"));
            used(id_, part(v, 1));
        } else {
            used(id_, v);
        }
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
    if (prop == FARO_UI_P_LABEL) {
        s = msg(kind == FARO_UI_CHECKBOX ? part(v, 1) : kind == FARO_UI_PROGRESS ? part(v, 0) : v, "accessibilityLabel");
    } else if (kind == FARO_UI_BUTTON || kind == FARO_UI_SELECT) {
        s = CALL(id, unsigned long)(v, sel_registerName("titleForState:"), 0);
    } else if (kind == FARO_UI_CHECKBOX) {
        s = msg(part(v, 0), "text");
    } else if (kind == FARO_UI_TEXT || kind == FARO_UI_FIELD || kind == FARO_UI_AREA) {
        s = msg(v, "text");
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
        id on = kind == FARO_UI_CHECKBOX ? part(v, 1) : v;
        out = kind == FARO_UI_AREA ? msg_is(v, "isEditable") : !msg_is_able(on, "isEnabled") || msg_is(on, "isEnabled");
    } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SELECT) {
        out = chosen_of(v);
    } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_PROGRESS) {
        out = msg_is(part(v, 0), "isHidden") ? -1 : (int64_t)lroundf(msg_get_float(part(v, 0), "progress") * 1000);
    } else if (prop == FARO_UI_P_VALUE) {
        out = (int64_t)lroundf(msg_get_float(v, "value"));
    } else if (prop == FARO_UI_P_CHECKED) {
        out = msg_is(part(v, 1), "isOn");
    } else if (prop == FARO_UI_P_CONTENT) {
        out = (int64_t)msg_size(v, "contentSize").height;
    }
    objc_autoreleasePoolPop(pool);
    return out;
}

int64_t faro_ui_count(void) {
    return (int64_t)table.live;
}

/* ---- Only computers have several windows for a program. */

int64_t faro_ui_more(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    (void)title;
    (void)width;
    (void)height;
    (void)handler;
    (void)env;
    faro_trap("ui", "a phone shows one window", __FILE__, (uint32_t)__LINE__);
}

void faro_ui_less(int64_t number) {
    (void)number;
}

int64_t faro_ui_find(FaroStr name) {
    return faro_ui_search(&panes, on_event, event_env, name);
}

void faro_ui_found(int64_t id) {
    panes.found = panes.found == 0 ? id : panes.found;
}
