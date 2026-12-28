/* std/ui on Android: the views of the system through JNI, in plain C11. runtime/android/FaroActivity.java
 * starts the program on the main thread and passes on what the views hear.
 *
 * Android ends an app without coming back from its loop, so nothing after `ui_run` runs. */
#define FARO_UI 1
#include "faro_android.h"
#include "faro_ui.h"

#include <android/log.h>
#include <android/looper.h>
#include <math.h>
#include <pthread.h>
#include <sys/timerfd.h>
#include <unistd.h>

enum { GONE = 8, WRAP = -2, FILL = -1, TOP_LEFT = 51, END = 0x800005, FINGER = 48, OPENS_FILE = 1, BY_SP = 2 };
/* Listeners that belong to no control. */
enum { ON_CONTENT = 0, ON_MENUS = -1, ON_QUESTION = -2 };

typedef struct {
    jobject view;
    /* The options of a select, with a line end after each. */
    FaroStr options;
    int64_t chosen;
    /* The size of an image. */
    int64_t w;
    int64_t h;
} Control;

static jobject activity;
static jobject listener_class;
static double density = 1;

static FaroUiTable table;
static FaroUiTasks tasks;
static FaroUiPanes panes;
static FaroUiHandler on_event;
static void *event_env;
/* All controls are in `content`. */
static jobject content;
static jobject menu_button;
static FaroStr menu_lines;
static jobject save_name;
static int64_t size_told;
static bool is_shown;
/* The system may have given `content` another size. */
static bool is_resized;
/* The program writes into a field, which is no event. */
static bool is_writing;
/* The clipboard and the question of a window that nobody sees. */
static FaroStr own_board;
static FaroUiAsk *waiting;
/* Rings when a task can go on, or at once if there is something else to do. */
static int alarm_clock = -1;

/* What waits for the loop, since tasks cannot call Java: questions, and these two. */
enum { COPY = 100, PASTE = 101 };
typedef struct {
    FaroUiAsk **items;
    size_t len;
    size_t cap;
} Queue;
static Queue asked;
static Queue later;

static void queue_add(Queue *q, FaroUiAsk *a) {
    if (q->len == q->cap) {
        q->cap = q->cap == 0u ? 8u : q->cap * 2u;
        q->items = realloc(q->items, q->cap * sizeof(*q->items));
        if (q->items == NULL) {
            faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
        }
    }
    q->items[q->len++] = a;
}

static FaroUiAsk *queue_take(Queue *q) {
    FaroUiAsk *a = q->items[0];
    q->len -= 1u;
    memmove(q->items, q->items + 1, q->len * sizeof(*q->items));
    return a;
}

static int px(int64_t dp) {
    return (int)lround((double)dp * density);
}

static int64_t dp(int pixels) {
    return (int64_t)ceil((double)pixels / density);
}

static FaroStr nothing(void) {
    return faro_str_static("", 0);
}

/* ---- Events and tasks. */

static void set_alarm(void) {
    if (alarm_clock >= 0) {
        int64_t ns = later.len > 0u || is_resized ? 0 : faro_loop_next();
        /* Zero would stop the clock. */
        int64_t at = ns == 0 ? 1 : ns < 0 ? 0 : ns;
        struct itimerspec when = {.it_value = {.tv_sec = (time_t)(at / 1000000000), .tv_nsec = (long)(at % 1000000000)}};
        (void)timerfd_settime(alarm_clock, 0, &when, NULL);
    }
}

static void tell(int64_t id, int64_t event, FaroStr text, int64_t num) {
    faro_ui_tell(&panes, on_event, event_env, id, event, text, num);
    set_alarm();
}

static void tell_size(void) {
    double w = call_int(content, "getWidth", "()I") / density;
    double h = call_int(content, "getHeight", "()I") / density;
    int64_t size = (int64_t)floor(w) << 32 | (int64_t)floor(h);
    is_resized = false;
    if (size != size_told) {
        size_told = size;
        tell(0, FARO_UI_E_RESIZED, nothing(), size);
    }
}

static void run_later(FaroUiAsk *a);

/* The loop of the system calls this when the clock rings or a task can go on. */
static int run_tasks(int fd, int events, void *data) {
    (void)events;
    (void)data;
    uint64_t rings = 0;
    if (fd == alarm_clock) {
        ssize_t got = read(fd, &rings, sizeof rings);
        (void)got;
    }
    JAVA {
        if (is_resized) {
            tell_size();
        }
        while (later.len > 0u) {
            run_later(queue_take(&later));
        }
        if (faro_loop_turn(0)) {
            tell(0, FARO_UI_E_AGAIN, nothing(), 0);
        } else {
            set_alarm();
        }
    }
    return 1;
}

static Control *control_of(int64_t id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id);
    if (slot == NULL) {
        faro_trap("ui", "no control has this number", __FILE__, (uint32_t)__LINE__);
    }
    return slot->control;
}

static int64_t kind_of(int64_t id) {
    return faro_ui_slot(&table, id)->kind;
}

/* ---- Small things of Android. */

/* A listener of this kind, whose calls come to `heard` with `id`. */
static jobject listener(const char *kind, int64_t id) {
    jmethodID init = (*env)->GetMethodID(env, listener_class, "<init>", "(J)V");
    jobject handler = (*env)->NewObject(env, listener_class, init, (jlong)id);
    jobject kinds = (*env)->NewObjectArray(env, 1, class_of("java/lang/Class"), class_of(kind));
    jobject loader = call_obj((*env)->GetObjectClass(env, activity), "getClassLoader", "()Ljava/lang/ClassLoader;");
    return call_static(
        "java/lang/reflect/Proxy", "newProxyInstance",
        "(Ljava/lang/ClassLoader;[Ljava/lang/Class;Ljava/lang/reflect/InvocationHandler;)Ljava/lang/Object;", loader, kinds, handler);
}

/* The number of a resource of the system. */
static jint resource(const char *class, const char *name) {
    jclass c = class_of(class);
    jfieldID f = (*env)->GetStaticFieldID(env, c, name, "I");
    check(name);
    return f == NULL ? 0 : (*env)->GetStaticIntField(env, c, f);
}

/* A color of the theme, for each state of a control. */
static jobject color(const char *name) {
    jint attr = resource("android/R$attr", name);
    jintArray attrs = (*env)->NewIntArray(env, 1);
    (*env)->SetIntArrayRegion(env, attrs, 0, 1, &attr);
    jobject found = call_obj(activity, "obtainStyledAttributes", "([I)Landroid/content/res/TypedArray;", attrs);
    jobject out = call_obj(found, "getColorStateList", "(I)Landroid/content/res/ColorStateList;", 0);
    call(found, "recycle", "()V");
    return out;
}

static jobject service(const char *name) {
    return call_obj(activity, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", c_java(name));
}

static void hide_keyboard(void) {
    jobject token = call_obj(content, "getWindowToken", "()Landroid/os/IBinder;");
    (void)call_bool(service("input_method"), "hideSoftInputFromWindow", "(Landroid/os/IBinder;I)Z", token, 0);
}

/* The path of a directory of the app. */
static FaroStr directory(const char *getter) {
    return from_java(call_obj(activity, getter, "()Ljava/io/File;"));
}

/* `name` in `dir`, without the directories that it may have; empty if it is none. */
static FaroStr path_in(const char *getter, FaroStr name) {
    for (size_t i = name.len; i > 0u; i -= 1u) {
        if (name.data[i - 1u] == '/') {
            name = faro_str_static(name.data + i, name.len - i);
            break;
        }
    }
    if (name.len == 0u || name.len > 255u || (name.data[0] == '.' && (name.len == 1u || (name.len == 2u && name.data[1] == '.')))) {
        return nothing();
    }
    FaroStr dir = directory(getter);
    char path[4096];
    int n = snprintf(path, sizeof path, "%.*s/%.*s", (int)dir.len, dir.data, (int)name.len, name.data);
    faro_str_drop(dir);
    return n < 0 || (size_t)n >= sizeof path ? nothing() : faro_str_from_bytes(path, (size_t)n);
}

/* ---- Questions and the clipboard. */

static void show_question(void);

/* Takes over `text`. */
static void answer(bool is_yes, FaroStr text) {
    if (asked.len == 0u) {
        faro_str_drop(text);
        return;
    }
    faro_ui_answer(queue_take(&asked), is_yes, text);
    tell(0, FARO_UI_E_AGAIN, nothing(), 0);
    show_question();
}

static void question_answered(bool is_yes) {
    FaroStr text = nothing();
    if (save_name != NULL) {
        FaroStr name = from_java(call_obj(save_name, "getText", "()Landroid/text/Editable;"));
        text = is_yes ? path_in("getFilesDir", name) : text;
        is_yes = text.len > 0u;
        faro_str_drop(name);
        let_go(&save_name);
    }
    answer(is_yes, text);
}

/* Shows the first question that waits. */
static void show_question(void) {
    if (asked.len == 0u) {
        return;
    }
    const FaroUiAsk *a = asked.items[0];
    if (a->kind == FARO_UI_OPEN) {
        jobject intent = make("android/content/Intent", "(Ljava/lang/String;)V", c_java("android.intent.action.OPEN_DOCUMENT"));
        (void)call_obj(intent, "addCategory", "(Ljava/lang/String;)Landroid/content/Intent;", c_java("android.intent.category.OPENABLE"));
        (void)call_obj(intent, "setType", "(Ljava/lang/String;)Landroid/content/Intent;", c_java("*/*"));
        call(activity, "startActivityForResult", "(Landroid/content/Intent;I)V", intent, OPENS_FILE);
        return;
    }
#define BUILDER "Landroid/app/AlertDialog$Builder;"
    jobject b = make("android/app/AlertDialog$Builder", "(Landroid/content/Context;)V", activity);
    (void)call_obj(b, "setTitle", "(Ljava/lang/CharSequence;)" BUILDER, to_java(a->title));
    jobject heard_click = listener("android/content/DialogInterface$OnClickListener", ON_QUESTION);
    jobject yes = to_java(a->yes);
    jobject no = to_java(a->no);
    if (a->kind == FARO_UI_SAVE) {
        /* Apps have no places for files but their own, so only the name is asked for. */
        jobject field = make("android/widget/EditText", "(Landroid/content/Context;)V", activity);
        call(field, "setSingleLine", "(Z)V", JNI_TRUE);
        call(field, "setText", "(Ljava/lang/CharSequence;)V", to_java(a->detail));
        (void)call_obj(b, "setView", "(Landroid/view/View;)" BUILDER, field);
        save_name = keep(field);
        yes = call_obj(activity, "getString", "(I)Ljava/lang/String;", resource("android/R$string", "ok"));
        no = call_obj(activity, "getString", "(I)Ljava/lang/String;", resource("android/R$string", "cancel"));
    } else {
        (void)call_obj(b, "setMessage", "(Ljava/lang/CharSequence;)" BUILDER, to_java(a->detail));
    }
    const char *with_button = "(Ljava/lang/CharSequence;Landroid/content/DialogInterface$OnClickListener;)" BUILDER;
    (void)call_obj(b, "setPositiveButton", with_button, yes, heard_click);
    if (a->kind != FARO_UI_ALERT) {
        (void)call_obj(b, "setNegativeButton", with_button, no, heard_click);
    }
    (void)call_obj(
        b, "setOnCancelListener", "(Landroid/content/DialogInterface$OnCancelListener;)" BUILDER,
        listener("android/content/DialogInterface$OnCancelListener", ON_QUESTION));
    (void)call_obj(b, "show", "()Landroid/app/AlertDialog;");
}

/* Copies a file that a person picked to where the program can read it; empty if that fails.
 * shortcut: a large file holds up the window; copy it on another thread when that hurts. */
static FaroStr fetch(jobject uri) {
    may_throw = true;
    jobject resolver = call_obj(activity, "getContentResolver", "()Landroid/content/ContentResolver;");
    jobject columns = (*env)->NewObjectArray(env, 1, class_of("java/lang/String"), c_java("_display_name"));
    jobject row = call_obj(
        resolver, "query",
        "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;", uri,
        columns, NULL, NULL, NULL);
    FaroStr name = nothing();
    if (row != NULL && call_bool(row, "moveToFirst", "()Z")) {
        name = from_java(call_obj(row, "getString", "(I)Ljava/lang/String;", 0));
    }
    call(row, "close", "()V");
    jobject file = call_obj(
        resolver, "openFileDescriptor", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;", uri, c_java("r"));
    int from = file == NULL ? -1 : call_int(file, "detachFd", "()I");
    (*env)->ExceptionClear(env);
    may_throw = false;
    FaroStr path = path_in("getCacheDir", name.len == 0u ? faro_str_static("file", 4) : name);
    faro_str_drop(name);
    char to_name[4096];
    (void)snprintf(to_name, sizeof to_name, "%.*s", (int)path.len, path.data);
    FILE *to = from < 0 || path.len == 0u ? NULL : fopen(to_name, "wb");
    bool is_ok = to != NULL;
    char part[65536];
    for (ssize_t n = 1; is_ok && n > 0;) {
        n = read(from, part, sizeof part);
        is_ok = n >= 0 && fwrite(part, 1, (size_t)n, to) == (size_t)n;
    }
    is_ok = to != NULL && fclose(to) == 0 && is_ok;
    if (from >= 0) {
        (void)close(from);
    }
    if (!is_ok) {
        faro_str_drop(path);
        return nothing();
    }
    return path;
}

JNIEXPORT void JNICALL Java_faro_FaroActivity_onActivityResult(JNIEnv *e, jobject self, jint request, jint result, jobject data) {
    (void)self;
    env = e;
    if (request == OPENS_FILE) {
        jobject uri = result == -1 ? call_obj(data, "getData", "()Landroid/net/Uri;") : NULL;
        FaroStr path = uri == NULL ? nothing() : fetch(uri);
        answer(path.len > 0u, path);
    }
}

void faro_ui_ask(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *handler_env) {
    FaroUiAsk *a = faro_ui_ask_new(kind, title, detail, yes, no, handler, handler_env);
    if (alarm_clock < 0) {
        faro_ui_ask_free(waiting);
        waiting = a;
        return;
    }
    queue_add(&later, a);
    set_alarm();
}

static FaroUnit no_answer(void *none, int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)none;
    (void)id;
    (void)event;
    (void)num;
    faro_str_drop(text);
    return (FaroUnit){0};
}

void faro_ui_copy(FaroStr text) {
    if (is_shown) {
        faro_ui_ask(COPY, text, nothing(), nothing(), nothing(), no_answer, NULL);
    } else {
        faro_str_drop(own_board);
        own_board = faro_str_dup(text);
    }
}

void faro_ui_paste(FaroUiHandler handler, void *handler_env) {
    if (is_shown) {
        faro_ui_ask(PASTE, nothing(), nothing(), nothing(), nothing(), handler, handler_env);
        return;
    }
    (void)handler(handler_env, 0, 0, faro_str_dup(own_board), 1);
    tell(0, FARO_UI_E_AGAIN, nothing(), 0);
}

static void run_later(FaroUiAsk *a) {
    if (a->kind == COPY) {
        jobject clip = call_static(
            "android/content/ClipData", "newPlainText", "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;",
            c_java(""), to_java(a->title));
        call(service("clipboard"), "setPrimaryClip", "(Landroid/content/ClipData;)V", clip);
        faro_ui_ask_free(a);
    } else if (a->kind == PASTE) {
        jobject clip = call_obj(service("clipboard"), "getPrimaryClip", "()Landroid/content/ClipData;");
        jobject item = clip == NULL ? NULL : call_obj(clip, "getItemAt", "(I)Landroid/content/ClipData$Item;", 0);
        FaroStr text = from_java(call_obj(item, "coerceToText", "(Landroid/content/Context;)Ljava/lang/CharSequence;", activity));
        faro_ui_answer(a, true, text);
        tell(0, FARO_UI_E_AGAIN, nothing(), 0);
    } else {
        queue_add(&asked, a);
        if (asked.len == 1u) {
            show_question();
        }
    }
}

/* ---- Menus: those of the program and the options of a select. */

#define ADD_ITEM "(IIILjava/lang/CharSequence;)Landroid/view/MenuItem;"

static jobject new_popup(jobject at, int64_t id) {
    jobject popup = make("android/widget/PopupMenu", "(Landroid/content/Context;Landroid/view/View;)V", activity, at);
    call(
        popup, "setOnMenuItemClickListener", "(Landroid/widget/PopupMenu$OnMenuItemClickListener;)V",
        listener("android/widget/PopupMenu$OnMenuItemClickListener", id));
    return popup;
}

static void show_options(int64_t id, const Control *c) {
    jobject popup = new_popup(c->view, id);
    jobject menu = call_obj(popup, "getMenu", "()Landroid/view/Menu;");
    FaroStr rest = faro_str_static(c->options.data, c->options.len);
    for (int64_t i = 0; rest.len > 0u; i += 1) {
        JAVA {
            jobject item = call_obj(menu, "add", ADD_ITEM, 0, (jint)i, (jint)i, to_java(faro_ui_cut(&rest, '\n')));
            (void)call_obj(item, "setCheckable", "(Z)Landroid/view/MenuItem;", JNI_TRUE);
            (void)call_obj(item, "setChecked", "(Z)Landroid/view/MenuItem;", i == c->chosen ? JNI_TRUE : JNI_FALSE);
        }
    }
    call(menu, "setGroupCheckable", "(IZZ)V", 0, JNI_TRUE, JNI_TRUE);
    call(popup, "show", "()V");
}

static void show_menus(void) {
    jobject popup = new_popup(menu_button, ON_MENUS);
    jobject menu = call_obj(popup, "getMenu", "()Landroid/view/Menu;");
    jobject items = NULL;
    jint number = 0;
    jint group = 0;
    FaroStr rest = faro_str_static(menu_lines.data, menu_lines.len);
    while (rest.len > 0u) {
        FaroStr line = faro_ui_cut(&rest, '\n');
        if (line.len == 0u) {
            continue;
        }
        if (line.data[0] != '\t') {
            items = call_obj(menu, "addSubMenu", "(Ljava/lang/CharSequence;)Landroid/view/SubMenu;", to_java(line));
            call(items, "setGroupDividerEnabled", "(Z)V", JNI_TRUE);
            continue;
        }
        (void)faro_ui_cut(&line, '\t');
        FaroStr words = faro_ui_cut(&line, '\t');
        (void)faro_ui_cut(&line, '\t');
        if (words.len == 0u) {
            group += 1;
        } else {
            jobject item = call_obj(items, "add", ADD_ITEM, group, number, 0, to_java(words));
            (void)call_obj(item, "setEnabled", "(Z)Landroid/view/MenuItem;", line.len > 0u && line.data[0] == '1' ? JNI_TRUE : JNI_FALSE);
        }
        number += 1;
    }
    call(popup, "show", "()V");
}

void faro_ui_menus(FaroStr lines) {
    faro_str_drop(menu_lines);
    menu_lines = faro_str_dup(lines);
    if (menu_button != NULL) {
        JAVA {
            call(menu_button, "setVisibility", "(I)V", lines.len > 0u ? 0 : GONE);
        }
    }
}

/* Whether the item with this number is there and on. */
static bool is_item_on(int64_t number) {
    FaroStr rest = faro_str_static(menu_lines.data, menu_lines.len);
    while (rest.len > 0u) {
        FaroStr line = faro_ui_cut(&rest, '\n');
        if (line.len > 0u && line.data[0] == '\t') {
            if (number == 0) {
                return line.data[line.len - 1u] == '1';
            }
            number -= 1;
        }
    }
    return false;
}

/* ---- What the listeners hear. */

static bool is_on(jobject view, const char *question) {
    return call_bool(view, question, "()Z");
}

static void clicked(int64_t id) {
    if (id == ON_CONTENT) {
        /* A tap beside the controls puts the keyboard away. */
        jobject focus = call_obj(activity, "getCurrentFocus", "()Landroid/view/View;");
        call(focus, "clearFocus", "()V");
        hide_keyboard();
    } else if (id == ON_MENUS) {
        show_menus();
    } else if (faro_ui_slot(&table, id) == NULL) {
        return;
    } else if (kind_of(id) == FARO_UI_SELECT) {
        show_options(id, control_of(id));
    } else if (kind_of(id) == FARO_UI_CHECKBOX) {
        tell(id, FARO_UI_E_TOGGLED, nothing(), is_on(control_of(id)->view, "isChecked"));
    } else {
        tell(id, FARO_UI_E_PRESSED, nothing(), 0);
    }
}

static jobject to_boolean(bool b) {
    return call_static("java/lang/Boolean", "valueOf", "(Z)Ljava/lang/Boolean;", b ? JNI_TRUE : JNI_FALSE);
}

JNIEXPORT jobject JNICALL Java_faro_FaroActivity_heard(JNIEnv *e, jclass class, jlong id, jstring name, jobjectArray args) {
    (void)class;
    env = e;
    FaroStr s = from_java(name);
    char what[32];
    (void)snprintf(what, sizeof what, "%.*s", (int)s.len, s.data);
    faro_str_drop(s);
#define ARG(n) (*env)->GetObjectArrayElement(env, args, n)
#define INT_ARG(n) call_int(ARG(n), "intValue", "()I")
    if (strcmp(what, "onClick") == 0 && id == ON_QUESTION) {
        question_answered(INT_ARG(1) == -1);
    } else if (strcmp(what, "onCancel") == 0) {
        question_answered(false);
    } else if (strcmp(what, "onClick") == 0) {
        clicked(id);
    } else if (strcmp(what, "onLayoutChange") == 0) {
        /* The controls cannot get new places before the system is done with the old ones. */
        is_resized = true;
        set_alarm();
    } else if (strcmp(what, "onMenuItemClick") == 0) {
        jint item = call_int(ARG(0), "getItemId", "()I");
        /* The title of a menu inside of the menu is an item without a number of ours. */
        bool is_title = call_bool(ARG(0), "hasSubMenu", "()Z");
        if (id == ON_MENUS && !is_title) {
            tell(0, FARO_UI_E_CHOSEN, nothing(), item);
        } else if (!is_title && faro_ui_slot(&table, id) != NULL) {
            faro_ui_set_num(id, FARO_UI_P_VALUE, item);
            tell(id, FARO_UI_E_PICKED, nothing(), item);
        }
        return to_boolean(!is_title);
    } else if (faro_ui_slot(&table, id) == NULL) {
        /* The control is gone. */
    } else if (strcmp(what, "afterTextChanged") == 0) {
        if (!is_writing) {
            tell(id, FARO_UI_E_TEXT, from_java(ARG(0)), 0);
        }
    } else if (strcmp(what, "onEditorAction") == 0) {
        /* A key tells when it goes down and when it comes up. */
        jobject key = ARG(2);
        if (key == NULL || call_int(key, "getAction", "()I") == 0) {
            tell(id, FARO_UI_E_SUBMITTED, nothing(), 0);
        }
        return to_boolean(true);
    } else if (strcmp(what, "onProgressChanged") == 0) {
        if (call_bool(ARG(2), "booleanValue", "()Z")) {
            tell(id, FARO_UI_E_PICKED, nothing(), INT_ARG(1));
        }
    } else if (strcmp(what, "onScrollChange") == 0) {
        tell(id, FARO_UI_E_SCROLLED, nothing(), (int64_t)lround((double)INT_ARG(2) / density));
    }
    return NULL;
}

/* ---- The window. */

/* Has the size that the program asks for until the system gives it one. */
void faro_ui_open(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *handler_env) {
    (void)title; /* the name of an app is in its manifest */
    if (activity == NULL) {
        faro_trap("ui", "a window on Android needs an app with runtime/android/FaroActivity.java", __FILE__, (uint32_t)__LINE__);
    }
    if (content != NULL) {
        faro_trap("ui", "a program has one window", __FILE__, (uint32_t)__LINE__);
    }
    size_told = width << 32 | height;
    JAVA {
        content = keep(make("android/widget/FrameLayout", "(Landroid/content/Context;)V", activity));
    }
    on_event = handler;
    event_env = handler_env;
    faro_ui_tasks_begin(&tasks);
}

void faro_ui_loop(void) {
    JAVA {
        jobject root = make("android/widget/LinearLayout", "(Landroid/content/Context;)V", activity);
        call(root, "setOrientation", "(I)V", 1);
        /* Leaves out the bars of the system and the keyboard. */
        call(root, "setFitsSystemWindows", "(Z)V", JNI_TRUE);
        /* Gets the keyboard when no field has it, or the first field would. */
        call(root, "setFocusableInTouchMode", "(Z)V", JNI_TRUE);
        menu_button = keep(make(
            "android/widget/Button", "(Landroid/content/Context;Landroid/util/AttributeSet;I)V", activity, NULL,
            resource("android/R$attr", "borderlessButtonStyle")));
        call(menu_button, "setText", "(Ljava/lang/CharSequence;)V", c_java("\xE2\x8B\xAE"));
        call(menu_button, "setPadding", "(IIII)V", 0, 0, 0, 0);
        call(menu_button, "setContentDescription", "(Ljava/lang/CharSequence;)V", c_java("Menu"));
        call(menu_button, "setVisibility", "(I)V", menu_lines.len > 0u ? 0 : GONE);
        call(menu_button, "setOnClickListener", "(Landroid/view/View$OnClickListener;)V", listener("android/view/View$OnClickListener", ON_MENUS));
        jobject at = make("android/widget/LinearLayout$LayoutParams", "(II)V", px(FINGER), px(FINGER));
        jfieldID gravity = (*env)->GetFieldID(env, (*env)->GetObjectClass(env, at), "gravity", "I");
        (*env)->SetIntField(env, at, gravity, END);
        call(root, "addView", "(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V", menu_button, at);
        jobject rest = make("android/widget/LinearLayout$LayoutParams", "(IIF)V", FILL, 0, 1.0);
        call(root, "addView", "(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V", content, rest);
        call(content, "setOnClickListener", "(Landroid/view/View$OnClickListener;)V", listener("android/view/View$OnClickListener", ON_CONTENT));
        call(content, "setImportantForAccessibility", "(I)V", 2); /* itself, not the controls */
        call(
            content, "addOnLayoutChangeListener", "(Landroid/view/View$OnLayoutChangeListener;)V",
            listener("android/view/View$OnLayoutChangeListener", ON_CONTENT));
        /* ADJUST_RESIZE */
        call(call_obj(activity, "getWindow", "()Landroid/view/Window;"), "setSoftInputMode", "(I)V", 16);
        call(activity, "setContentView", "(Landroid/view/View;)V", root);
        jobject settings = call_obj(
            call_obj(activity, "getResources", "()Landroid/content/res/Resources;"), "getConfiguration", "()Landroid/content/res/Configuration;");
        jclass c = (*env)->GetObjectClass(env, settings);
        /* Dark signs in the bar of the system, unless it is night. */
        if (((*env)->GetIntField(env, settings, (*env)->GetFieldID(env, c, "uiMode", "I")) & 0x30) != 0x20) {
            call(root, "setSystemUiVisibility", "(I)V", 0x2000);
        }
    }
    alarm_clock = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC);
    ALooper *looper = ALooper_forThread();
    (void)ALooper_addFd(looper, alarm_clock, ALOOPER_POLL_CALLBACK, ALOOPER_EVENT_INPUT, run_tasks, NULL);
    if (tasks.poller >= 0) {
        (void)ALooper_addFd(looper, tasks.poller, ALOOPER_POLL_CALLBACK, ALOOPER_EVENT_INPUT, run_tasks, NULL);
    }
    is_shown = true;
    if (waiting != NULL) {
        queue_add(&later, waiting);
        waiting = NULL;
    }
    set_alarm();
    jclass loop = class_of("android/os/Looper");
    (*env)->CallStaticVoidMethod(env, loop, (*env)->GetStaticMethodID(env, loop, "loop", "()V"));
    check("Looper.loop");
}

static void control_free(Control *c) {
    let_go(&c->view);
    faro_str_drop(c->options);
    free(c);
}

/* Only tests come here; see the top. */
void faro_ui_close(void) {
    on_event = NULL;
    event_env = NULL;
    faro_ui_tasks_end(&tasks);
    for (size_t i = 0; i < table.len; i++) {
        if (table.slots[i].control != NULL) {
            control_free(table.slots[i].control);
        }
    }
    faro_ui_table_free(&table);
    faro_ui_ask_free(waiting);
    waiting = NULL;
    faro_str_drop(own_board);
    faro_str_drop(menu_lines);
    own_board = menu_lines = nothing();
    let_go(&content);
}

/* ---- The controls. */

/* What the children of a control are in. */
static jobject inside_of(int64_t id) {
    return id == 0 ? content : call_obj(control_of(id)->view, "getChildAt", "(I)Landroid/view/View;", 0);
}

static void listen(jobject v, const char *setter, const char *kind, int64_t id) {
    char sig[96];
    (void)snprintf(sig, sizeof sig, "(L%s;)V", kind);
    call(v, setter, sig, listener(kind, id));
}

static const char *const classes[FARO_UI_N_CONTROLS] = {
    [FARO_UI_TEXT] = "android/widget/TextView",     [FARO_UI_BUTTON] = "android/widget/Button",
    [FARO_UI_FIELD] = "android/widget/EditText",    [FARO_UI_CHECKBOX] = "android/widget/CheckBox",
    [FARO_UI_SCROLL] = "android/widget/ScrollView", [FARO_UI_AREA] = "android/widget/EditText",
    [FARO_UI_SELECT] = "android/widget/Button",     [FARO_UI_SLIDER] = "android/widget/SeekBar",
    [FARO_UI_IMAGE] = "android/widget/ImageView",
};

void faro_ui_create(int64_t id, int64_t kind, int64_t parent) {
    Control *c = calloc(1, sizeof(Control));
    if (c == NULL) {
        faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    c->options = nothing();
    c->chosen = -1;
    JAVA {
        jobject v;
        if (kind == FARO_UI_PROGRESS) {
            v = make(
                "android/widget/ProgressBar", "(Landroid/content/Context;Landroid/util/AttributeSet;I)V", activity, NULL,
                resource("android/R$attr", "progressBarStyleHorizontal"));
            call(v, "setMax", "(I)V", 1000);
        } else {
            v = make(classes[kind], "(Landroid/content/Context;)V", activity);
        }
        if (kind == FARO_UI_FIELD || kind == FARO_UI_AREA) {
            if (kind == FARO_UI_FIELD) {
                call(v, "setSingleLine", "(Z)V", JNI_TRUE);
                call(v, "setImeOptions", "(I)V", 6); /* IME_ACTION_DONE */
                listen(v, "setOnEditorActionListener", "android/widget/TextView$OnEditorActionListener", id);
            } else {
                call(v, "setInputType", "(I)V", 0x24001); /* text with several lines and sentences */
                call(v, "setGravity", "(I)V", 0x800033);  /* at the top and the start */
            }
            listen(v, "addTextChangedListener", "android/text/TextWatcher", id);
        } else if (kind == FARO_UI_SCROLL) {
            call(v, "addView", "(Landroid/view/View;)V", make("android/widget/FrameLayout", "(Landroid/content/Context;)V", activity));
            listen(v, "setOnScrollChangeListener", "android/view/View$OnScrollChangeListener", id);
        } else if (kind == FARO_UI_SLIDER) {
            listen(v, "setOnSeekBarChangeListener", "android/widget/SeekBar$OnSeekBarChangeListener", id);
        } else if (kind == FARO_UI_BUTTON || kind == FARO_UI_SELECT || kind == FARO_UI_CHECKBOX) {
            call(v, "setAllCaps", "(Z)V", JNI_FALSE);
            listen(v, "setOnClickListener", "android/view/View$OnClickListener", id);
        } else if (kind == FARO_UI_IMAGE) {
            call(v, "setImportantForAccessibility", "(I)V", 2);
        }
        if (kind == FARO_UI_SELECT) {
            call(v, "setCompoundDrawablesRelativeWithIntrinsicBounds", "(IIII)V", 0, 0, resource("android/R$drawable", "arrow_down_float"), 0);
            call(v, "setCompoundDrawableTintList", "(Landroid/content/res/ColorStateList;)V", color("textColorPrimary"));
        } else if (kind == FARO_UI_TEXT) {
            /* The usual color of a TextView is the weaker one. */
            call(v, "setTextColor", "(Landroid/content/res/ColorStateList;)V", color("textColorPrimary"));
        }
        call(inside_of(parent), "addView", "(Landroid/view/View;)V", v);
        c->view = keep(v);
    }
    faro_ui_table_add(&table, id, kind, c);
}

/* The picture at `path`, or the one in the assets of the app of that name. */
static jobject picture(FaroStr path) {
    if (path.len == 0u) {
        return NULL;
    }
    jobject name = to_java(path);
    jobject bitmap = call_static("android/graphics/BitmapFactory", "decodeFile", "(Ljava/lang/String;)Landroid/graphics/Bitmap;", name);
    if (bitmap == NULL && path.data[0] != '/') {
        may_throw = true;
        jobject assets = call_obj(activity, "getAssets", "()Landroid/content/res/AssetManager;");
        jobject file = call_obj(assets, "open", "(Ljava/lang/String;)Ljava/io/InputStream;", name);
        (*env)->ExceptionClear(env);
        may_throw = false;
        if (file != NULL) {
            bitmap = call_static("android/graphics/BitmapFactory", "decodeStream", "(Ljava/io/InputStream;)Landroid/graphics/Bitmap;", file);
        }
    }
    return bitmap;
}

static void set_words(jobject v, FaroStr text) {
    call(v, "setText", "(Ljava/lang/CharSequence;)V", to_java(text));
}

static FaroStr words_of(jobject v) {
    return from_java(call_obj(v, "getText", "()Ljava/lang/CharSequence;"));
}

/* Leaves the cursor and the word that a keyboard still works on alone if the text is the same. */
static void set_field(jobject v, FaroStr text) {
    FaroStr old = words_of(v);
    if (old.len != text.len || (text.len > 0u && memcmp(old.data, text.data, text.len) != 0)) {
        int at = call_int(v, "getSelectionEnd", "()I");
        is_writing = true;
        set_words(v, text);
        is_writing = false;
        int len = call_int(v, "length", "()I");
        call(v, "setSelection", "(I)V", at < 0 || at > len ? len : at);
    }
    faro_str_drop(old);
}

/* The option that is chosen; empty if none is. */
static FaroStr chosen_words(const Control *c) {
    FaroStr rest = faro_str_static(c->options.data, c->options.len);
    for (int64_t i = 0; rest.len > 0u; i += 1) {
        FaroStr one = faro_ui_cut(&rest, '\n');
        if (i == c->chosen) {
            return one;
        }
    }
    return nothing();
}

void faro_ui_set_text(int64_t id, int64_t prop, FaroStr text) {
    Control *c = control_of(id);
    int64_t kind = kind_of(id);
    JAVA {
        if (prop == FARO_UI_P_LABEL) {
            /* A field says its hint, and a description would hide what is in it. */
            bool is_field = kind == FARO_UI_FIELD || kind == FARO_UI_AREA;
            call(c->view, is_field ? "setHint" : "setContentDescription", "(Ljava/lang/CharSequence;)V", to_java(text));
            if (kind == FARO_UI_IMAGE) {
                call(c->view, "setImportantForAccessibility", "(I)V", text.len > 0u ? 1 : 2);
            }
        } else if (prop == FARO_UI_P_ITEMS) {
            faro_str_drop(c->options);
            c->options = faro_str_dup(text);
            set_words(c->view, chosen_words(c));
        } else if (kind == FARO_UI_IMAGE) {
            jobject bitmap = picture(text);
            c->w = bitmap == NULL ? 0 : call_int(bitmap, "getWidth", "()I");
            c->h = bitmap == NULL ? 0 : call_int(bitmap, "getHeight", "()I");
            call(c->view, "setImageBitmap", "(Landroid/graphics/Bitmap;)V", bitmap);
        } else if (kind == FARO_UI_FIELD || kind == FARO_UI_AREA) {
            set_field(c->view, text);
        } else if (kind == FARO_UI_TEXT || kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX) {
            set_words(c->view, text);
        }
    }
}

static void set_color(jobject v, const char *name) {
    call(v, "setTextColor", "(Landroid/content/res/ColorStateList;)V", color(name));
}

static void set_style(jobject v, int64_t style) {
    call(v, "setTextSize", "(IF)V", BY_SP, style == 1 ? 28.0 : style == 2 ? 20.0 : style == 3 ? 12.0 : 16.0);
    call(v, "setTypeface", "(Landroid/graphics/Typeface;I)V", NULL, style == 2 ? 1 : 0);
    call(v, "setAccessibilityHeading", "(Z)V", style == 1 || style == 2 ? JNI_TRUE : JNI_FALSE);
}

void faro_ui_set_num(int64_t id, int64_t prop, int64_t value) {
    Control *c = control_of(id);
    jobject v = c->view;
    int64_t kind = kind_of(id);
    jint n = (jint)value;
    JAVA {
        if (prop == FARO_UI_P_FOCUS) {
            if (is_on(v, "isFocused")) {
                call(v, "clearFocus", "()V");
                hide_keyboard();
            }
        } else if (prop == FARO_UI_P_CONTENT) {
            call(inside_of(id), "setMinimumHeight", "(I)V", px(value));
        } else if (prop == FARO_UI_P_ENABLED) {
            call(v, "setEnabled", "(Z)V", value != 0 ? JNI_TRUE : JNI_FALSE);
        } else if (prop == FARO_UI_P_CHECKED) {
            call(v, "setChecked", "(Z)V", value != 0 ? JNI_TRUE : JNI_FALSE);
        } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SELECT) {
            c->chosen = value;
            set_words(v, chosen_words(c));
        } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_PROGRESS) {
            call(v, "setIndeterminate", "(Z)V", value < 0 ? JNI_TRUE : JNI_FALSE);
            call(v, "setProgress", "(I)V", value < 0 ? 0 : n);
        } else if (kind == FARO_UI_SLIDER && prop == FARO_UI_P_VALUE) {
            call(v, "setProgress", "(I)V", n);
        } else if (kind == FARO_UI_SLIDER && prop == FARO_UI_P_LOW) {
            /* The low end cannot pass the high one, which comes next. */
            if (n > call_int(v, "getMax", "()I")) {
                call(v, "setMax", "(I)V", n);
            }
            call(v, "setMin", "(I)V", n);
        } else if (kind == FARO_UI_SLIDER && prop == FARO_UI_P_HIGH) {
            call(v, "setMax", "(I)V", n);
        } else if (prop == FARO_UI_P_STYLE && (kind == FARO_UI_TEXT || kind == FARO_UI_FIELD || kind == FARO_UI_CHECKBOX)) {
            set_style(v, value);
        } else if (prop == FARO_UI_P_TONE && kind == FARO_UI_BUTTON) {
            call(v, "setBackgroundTintList", "(Landroid/content/res/ColorStateList;)V", value == 2 ? color("colorAccent") : NULL);
            set_color(v, value == 2 ? "textColorPrimaryInverse" : value == 3 ? "colorError" : "textColorPrimary");
        } else if (prop == FARO_UI_P_TONE && (kind == FARO_UI_TEXT || kind == FARO_UI_FIELD)) {
            set_color(v, value == 1 ? "textColorSecondary" : value == 2 ? "colorAccent" : value == 3 ? "colorError" : "textColorPrimary");
        }
    }
}

static jint exactly(int pixels) {
    return 0x40000000 | pixels;
}

int64_t faro_ui_measure(int64_t id, int64_t max_width) {
    Control *c = control_of(id);
    int64_t kind = kind_of(id);
    int64_t room = max_width > 0 ? max_width : 1;
    int64_t w = 0;
    int64_t h = 0;
    if (kind == FARO_UI_AREA) {
        /* An area has no size of its own; this one shows about four lines. */
        w = 200;
        h = 104;
    } else if (kind == FARO_UI_IMAGE) {
        w = c->w < room ? c->w : room;
        h = c->w > room ? (c->h * room + c->w - 1) / c->w : c->h;
    } else if (kind == FARO_UI_PROGRESS) {
        w = 100;
        h = 20;
    } else if (kind != FARO_UI_SCROLL) {
        JAVA {
            /* AT_MOST is the highest bit. */
            call(c->view, "measure", "(II)V", (jint)(-0x7FFFFFFF - 1 + (int)floor((double)(room < 100000 ? room : 100000) * density)), 0);
            w = dp(call_int(c->view, "getMeasuredWidth", "()I"));
            h = dp(call_int(c->view, "getMeasuredHeight", "()I"));
        }
        w = kind == FARO_UI_SLIDER || kind == FARO_UI_FIELD ? 100 : w < room ? w : room;
        h = kind != FARO_UI_TEXT && h < FINGER ? FINGER : h;
    }
    return w << 32 | h;
}

void faro_ui_place(int64_t id, int64_t x, int64_t y, int64_t w, int64_t h) {
    JAVA {
        jobject at = make("android/widget/FrameLayout$LayoutParams", "(III)V", px(w), px(h), TOP_LEFT);
        call(at, "setMargins", "(IIII)V", px(x), px(y), 0, 0);
        call(control_of(id)->view, "setLayoutParams", "(Landroid/view/ViewGroup$LayoutParams;)V", at);
    }
}

void faro_ui_remove(int64_t id) {
    Control *c = control_of(id);
    JAVA {
        call(call_obj(c->view, "getParent", "()Landroid/view/ViewParent;"), "removeView", "(Landroid/view/View;)V", c->view);
    }
    faro_ui_table_remove(&table, faro_ui_slot(&table, id));
    control_free(c);
}

void faro_ui_spawn(FaroUiHandler handler, void *handler_env) {
    faro_ui_tasks_spawn(&tasks, handler, handler_env);
}

/* ---- For tests. */

/* Lets the tasks run for `ms` milliseconds without the loop of the system. */
static void wait_for_tasks(int64_t ms) {
    int64_t end = faro_clock_monotonic_ns() + ms * 1000000;
    for (int64_t left = ms * 1000000; left > 0; left = end - faro_clock_monotonic_ns()) {
        if (faro_loop_turn(left)) {
            tell(0, FARO_UI_E_AGAIN, nothing(), 0);
        }
    }
}

static void poke_control(int64_t id, int64_t event, FaroStr text, int64_t num) {
    jobject v = control_of(id)->view;
    if (event == FARO_UI_E_SCROLLED) {
        int w = px(size_told >> 32);
        int h = px(size_told & 0xFFFFFFFF);
        call(content, "measure", "(II)V", exactly(w), exactly(h));
        call(content, "layout", "(IIII)V", 0, 0, w, h);
        call(v, "scrollTo", "(II)V", 0, px(num));
    } else if (!is_on(v, "isEnabled")) {
        /* Nothing happens. */
    } else if (event == FARO_UI_E_TEXT) {
        set_words(v, text);
    } else if (event == FARO_UI_E_SUBMITTED) {
        call(v, "onEditorAction", "(I)V", 6);
    } else if (event == FARO_UI_E_PICKED) {
        faro_ui_set_num(id, FARO_UI_P_VALUE, num);
        tell(id, FARO_UI_E_PICKED, nothing(), num);
    } else {
        (void)call_bool(v, "performClick", "()Z");
    }
}

void faro_ui_poke(int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (event == FARO_UI_E_WAIT) {
        wait_for_tasks(num);
    } else if (event == FARO_UI_E_RESIZED) {
        size_told = num;
        tell(0, FARO_UI_E_RESIZED, nothing(), num);
    } else if (event == FARO_UI_E_ANSWER) {
        FaroUiAsk *a = waiting;
        waiting = NULL;
        if (a != NULL) {
            faro_ui_answer(a, num != 0, faro_str_dup(text));
            tell(0, FARO_UI_E_AGAIN, nothing(), 0);
        }
    } else if (event == FARO_UI_E_CHOSEN) {
        if (num >= 0 && is_item_on(num)) {
            tell(0, FARO_UI_E_CHOSEN, nothing(), num);
        }
    } else {
        JAVA {
            poke_control(id, event, text, num);
        }
    }
}

FaroStr faro_ui_text_of(int64_t id, int64_t prop) {
    if (id == 0) {
        return waiting == NULL ? nothing() : faro_str_dup(waiting->title);
    }
    jobject v = control_of(id)->view;
    int64_t kind = kind_of(id);
    bool is_field = kind == FARO_UI_FIELD || kind == FARO_UI_AREA;
    FaroStr out = nothing();
    JAVA {
        if (prop == FARO_UI_P_LABEL) {
            out = from_java(call_obj(v, is_field ? "getHint" : "getContentDescription", "()Ljava/lang/CharSequence;"));
        } else if (is_field || kind == FARO_UI_TEXT || kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX || kind == FARO_UI_SELECT) {
            out = words_of(v);
        }
    }
    return out;
}

int64_t faro_ui_num_of(int64_t id, int64_t prop) {
    if (id == 0) {
        return tasks.scope != NULL && !faro_task_scope_is_cancelled(tasks.scope);
    }
    const Control *c = control_of(id);
    int64_t kind = kind_of(id);
    int64_t out = 0;
    JAVA {
        if (prop == FARO_UI_P_ENABLED) {
            out = is_on(c->view, "isEnabled");
        } else if (prop == FARO_UI_P_CHECKED) {
            out = is_on(c->view, "isChecked");
        } else if (prop == FARO_UI_P_CONTENT) {
            out = dp(call_int(inside_of(id), "getMinimumHeight", "()I"));
        } else if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SELECT) {
            out = c->chosen;
        } else if (prop == FARO_UI_P_VALUE) {
            bool is_busy = kind == FARO_UI_PROGRESS && is_on(c->view, "isIndeterminate");
            out = is_busy ? -1 : call_int(c->view, "getProgress", "()I");
        }
    }
    return out;
}

int64_t faro_ui_count(void) {
    return (int64_t)table.live;
}

/* ---- The app. */

/* An app has no terminal: what it writes goes to the log, which `adb logcat -s faro` shows. */
static void *write_log(void *from) {
    FILE *lines = from;
    char line[1000];
    while (fgets(line, sizeof line, lines) != NULL) {
        line[strcspn(line, "\n")] = '\0';
        (void)__android_log_write(ANDROID_LOG_INFO, "faro", line);
    }
    (void)fclose(lines);
    return NULL;
}

int main(int argc, char **argv);

JNIEXPORT void JNICALL Java_faro_FaroActivity_begin(JNIEnv *e, jobject self) {
    env = e;
    activity = keep(self);
    int ends[2];
    pthread_t log;
    if (pipe(ends) != 0 || pthread_create(&log, NULL, write_log, fdopen(ends[0], "r")) != 0) {
        faro_trap("app", "no log", __FILE__, (uint32_t)__LINE__);
    }
    (void)dup2(ends[1], 1);
    (void)dup2(ends[1], 2);
    (void)close(ends[1]);
    (void)setvbuf(stdout, NULL, _IOLBF, 0);
    JAVA {
        listener_class = keep(class_of("faro/FaroActivity$Listener"));
        jobject metrics = call_obj(
            call_obj(activity, "getResources", "()Landroid/content/res/Resources;"), "getDisplayMetrics", "()Landroid/util/DisplayMetrics;");
        jclass c = (*env)->GetObjectClass(env, metrics);
        density = (double)(*env)->GetFloatField(env, metrics, (*env)->GetFieldID(env, c, "density", "F"));
        FaroStr files = directory("getFilesDir");
        FaroStr cache = directory("getCacheDir");
        char path[4096];
        (void)snprintf(path, sizeof path, "%.*s", (int)files.len, files.data);
        (void)setenv("HOME", path, 1);
        (void)chdir(path);
        (void)snprintf(path, sizeof path, "%.*s", (int)cache.len, cache.data);
        (void)setenv("TMPDIR", path, 1);
        faro_str_drop(files);
        faro_str_drop(cache);
        /* Light or dark, as the person likes; Android 9 has only the one of the manifest. */
        may_throw = true;
        jint theme = resource("android/R$style", "Theme_DeviceDefault_DayNight");
        (*env)->ExceptionClear(env);
        may_throw = false;
        if (theme != 0) {
            call(activity, "setTheme", "(I)V", theme);
            (void)call_bool(activity, "requestWindowFeature", "(I)Z", 1); /* no title */
        }
    }
    static char name[] = "faro";
    static char *args[] = {name, NULL};
    int code = main(1, args);
    (void)fflush(stdout);
    (void)fflush(stderr);
    /* The end of the pipe ends the log. */
    (void)close(1);
    (void)close(2);
    (void)pthread_join(log, NULL);
    _exit(code);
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
