/* std/ui on Linux: GTK 4. */
#define FARO_UI 1
/* GTK 4.8 is the oldest one that this works with; newer ones only advise against some of its calls. */
#define GDK_VERSION_MIN_REQUIRED GDK_VERSION_4_8
#include "faro_ui.h"

#include <glib-unix.h>
#include <gtk/gtk.h>

static FaroUiTable table;
static FaroUiHandler on_event;
static void *event_env;
static GtkWidget *window;
static GtkWidget *content;
static GtkWidget *menu_bar;
static GMainLoop *loop;
/* The action of each menu item, in order. */
static GSimpleActionGroup *actions;
static GtkEventController *keys;
static FaroUiAsk *waiting;
/* The clipboard of a window that nobody sees. */
static char *own_board;
/* The last size that the program knows. */
static int64_t size_told;
/* Whether the program itself changes a control, which is no event. */
static bool is_writing;
static FaroUiTasks tasks;
static FaroUiPanes panes;
/* Rings when a task has slept enough; only while the window shows. */
static guint alarm_clock;

static gboolean alarm_rings(gpointer data);

/* A task can have begun to sleep. */
static void set_alarm(void) {
    if (alarm_clock != 0) {
        g_source_remove(alarm_clock);
        alarm_clock = 0;
    }
    int64_t ns = loop == NULL ? -1 : faro_loop_next();
    if (ns >= 0) {
        alarm_clock = g_timeout_add((guint)MIN((ns + 999999) / 1000000, 1000000000), alarm_rings, NULL);
    }
}

static void tell(int64_t id, int64_t event, FaroStr text, int64_t num) {
    faro_ui_tell(&panes, on_event, event_env, id, event, text, num);
    set_alarm();
}

static void run_tasks(void) {
    if (faro_loop_turn(0)) {
        tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
    } else {
        set_alarm();
    }
}

static gboolean alarm_rings(gpointer data) {
    (void)data;
    alarm_clock = 0;
    run_tasks();
    return G_SOURCE_REMOVE;
}

static gboolean poller_ready(gint poller, GIOCondition what, gpointer data) {
    (void)poller;
    (void)what;
    (void)data;
    run_tasks();
    return G_SOURCE_CONTINUE;
}

static int64_t pack(int width, int height) {
    return (int64_t)width << 32 | (int64_t)height;
}

/* GTK wants a zero at the end; `g_free` it. */
static char *to_c(FaroStr s) {
    return g_strndup(s.data, s.len);
}

static int64_t id_of(gpointer data) {
    return (int64_t)(intptr_t)data;
}

/* The window that the control `id` is in, and what holds the controls there. */
static GtkWidget *window_of(int64_t id) {
    FaroUiPane *p = faro_ui_pane(&panes, id >> 32);
    return p == NULL ? window : p->window;
}

static GtkWidget *content_of(int64_t id) {
    FaroUiPane *p = faro_ui_pane(&panes, id >> 32);
    return p == NULL ? content : p->content;
}

static GtkWidget *control_of(int64_t id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id);
    if (slot == NULL) {
        faro_trap("ui", "no control has this number", __FILE__, (uint32_t)__LINE__);
    }
    return slot->control;
}

/* ---- Places. The window and the inside of a scroll are boxes whose children lie where faro_ui_place
 * says. GtkFixed would do that too, but it never lets a window get smaller. */

static GQuark frame_key(void) {
    return g_quark_from_static_string("faro-frame");
}

static GQuark height_key(void) {
    return g_quark_from_static_string("faro-height");
}

static void measure_box(GtkWidget *box, GtkOrientation way, int for_size, int *min, int *natural, int *min_line, int *natural_line) {
    (void)for_size;
    (void)min_line;
    (void)natural_line;
    int size = way == GTK_ORIENTATION_VERTICAL ? GPOINTER_TO_INT(g_object_get_qdata(G_OBJECT(box), height_key())) : 0;
    *min = size;
    *natural = size;
}

static gboolean tell_size(gpointer number) {
    int64_t at = id_of(number) << 32;
    FaroUiPane *p = faro_ui_pane(&panes, id_of(number));
    /* The window can be gone by now. */
    if (window != NULL && (at == 0 || p != NULL)) {
        int64_t *told = p == NULL ? &size_told : &p->size_told;
        int64_t size = pack(gtk_widget_get_width(content_of(at)), gtk_widget_get_height(content_of(at)));
        if (size != *told) {
            *told = size;
            tell(at, FARO_UI_E_RESIZED, faro_str_static("", 0), size);
        }
    }
    return G_SOURCE_REMOVE;
}

static void place_children(GtkWidget *box, int width, int height, int line) {
    (void)line;
    for (GtkWidget *w = gtk_widget_get_first_child(box); w != NULL; w = gtk_widget_get_next_sibling(w)) {
        GtkAllocation *frame = g_object_get_qdata(G_OBJECT(w), frame_key());
        GtkAllocation r = frame != NULL ? *frame : (GtkAllocation){0, 0, 0, 0};
        int min = 0;
        gtk_widget_measure(w, GTK_ORIENTATION_HORIZONTAL, -1, &min, NULL, NULL, NULL);
        r.width = MAX(r.width, min);
        gtk_widget_measure(w, GTK_ORIENTATION_VERTICAL, r.width, &min, NULL, NULL, NULL);
        r.height = MAX(r.height, min);
        gtk_widget_size_allocate(w, &r, -1);
    }
    FaroUiPane *p = faro_ui_pane_with(&panes, box);
    if ((box == content && pack(width, height) != size_told) || (p != NULL && pack(width, height) != p->size_told)) {
        /* Nothing may change while GTK places things. */
        g_idle_add_full(G_PRIORITY_HIGH, tell_size, (gpointer)(intptr_t)(p == NULL ? 0 : p->number), NULL);
    }
}

static GtkWidget *new_box(void) {
    GtkWidget *box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    gtk_widget_set_layout_manager(box, gtk_custom_layout_new(NULL, measure_box, place_children));
    gtk_widget_set_overflow(box, GTK_OVERFLOW_HIDDEN);
    return box;
}

/* ---- What GTK calls. */

static void pressed(GtkWidget *button, gpointer id) {
    (void)button;
    tell(id_of(id), FARO_UI_E_PRESSED, faro_str_static("", 0), 0);
}

static void toggled(GtkCheckButton *box, gpointer id) {
    if (!is_writing) {
        tell(id_of(id), FARO_UI_E_TOGGLED, faro_str_static("", 0), gtk_check_button_get_active(box));
    }
}

static void picked(GtkWidget *v, gpointer id) {
    (void)v;
    if (!is_writing) {
        tell(id_of(id), FARO_UI_E_PICKED, faro_str_static("", 0), faro_ui_num_of(id_of(id), FARO_UI_P_VALUE));
    }
}

/* Since GTK 4.22 a list always has a chosen option, so nothing chosen is an empty one before the others. */
static int blanks(GtkWidget *list) {
    return GPOINTER_TO_INT(g_object_get_data(G_OBJECT(list), "faro-blanks"));
}

static void set_blanks(GtkWidget *list, int want) {
    static const char *const blank[] = {"", NULL};
    GListModel *all = gtk_drop_down_get_model(GTK_DROP_DOWN(list));
    if (all != NULL && blanks(list) != want) {
        gtk_string_list_splice(GTK_STRING_LIST(all), 0, (guint)blanks(list), want == 0 ? NULL : blank);
        g_object_set_data(G_OBJECT(list), "faro-blanks", GINT_TO_POINTER(want));
    }
}

static gboolean drop_blank(gpointer id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id_of(id));
    if (slot != NULL && gtk_drop_down_get_selected(GTK_DROP_DOWN(slot->control)) > 0) {
        is_writing = true;
        set_blanks(slot->control, 0);
        is_writing = false;
    }
    return G_SOURCE_REMOVE;
}

static void picked_option(GtkWidget *v, GParamSpec *what, gpointer id) {
    (void)what;
    if (is_writing) {
        return;
    }
    if (blanks(v) > 0) {
        /* The list is still at work with the choice. */
        g_idle_add_full(G_PRIORITY_HIGH, drop_blank, id, NULL);
    }
    if (faro_ui_num_of(id_of(id), FARO_UI_P_VALUE) >= 0) {
        picked(v, id);
    }
}

static gboolean tell_moved(gpointer id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id_of(id));
    if (slot != NULL) {
        GtkAdjustment *at = gtk_scrolled_window_get_vadjustment(GTK_SCROLLED_WINDOW(slot->control));
        tell(id_of(id), FARO_UI_E_SCROLLED, faro_str_static("", 0), (int64_t)gtk_adjustment_get_value(at));
    }
    return G_SOURCE_REMOVE;
}

static void moved(GtkAdjustment *at, gpointer id) {
    (void)at;
    if (loop == NULL) {
        (void)tell_moved(id);
    } else {
        /* It can be GTK that places things now, and nothing may change meanwhile. */
        g_idle_add_full(G_PRIORITY_HIGH, tell_moved, id, NULL);
    }
}

/* What an input method does with a field: nobody may disturb it while it puts letters together. */
typedef struct {
    bool is_composing;
    /* The program wrote something meanwhile, and the field does not show it. */
    bool is_behind;
} Composing;

static Composing *composing_of(GtkWidget *field) {
    return g_object_get_data(G_OBJECT(field), "faro-composing");
}

/* `it` is the field, or what is in an area. */
static void changed(gpointer it, gpointer id) {
    (void)it;
    FaroUiSlot *slot = faro_ui_slot(&table, id_of(id));
    if (!is_writing && slot != NULL) {
        composing_of(slot->control)->is_behind = false;
        tell(id_of(id), FARO_UI_E_TEXT, faro_ui_text_of(id_of(id), FARO_UI_P_TEXT), 0);
    }
}

static gboolean catch_up(gpointer id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id_of(id));
    if (slot != NULL && composing_of(slot->control)->is_behind) {
        changed(NULL, id);
    }
    return G_SOURCE_REMOVE;
}

static void composes(GtkWidget *inside, const char *letters, gpointer id) {
    (void)inside;
    FaroUiSlot *slot = faro_ui_slot(&table, id_of(id));
    if (slot == NULL) {
        return;
    }
    Composing *c = composing_of(slot->control);
    c->is_composing = letters[0] != 0;
    if (!c->is_composing && c->is_behind) {
        /* A finished word changes the field next; without one, say what it shows. */
        g_idle_add(catch_up, id);
    }
}

static void submitted(GtkEntry *field, gpointer id) {
    (void)field;
    tell(id_of(id), FARO_UI_E_SUBMITTED, faro_str_static("", 0), 0);
}

static gboolean window_closes(GtkWindow *w, gpointer data) {
    (void)data;
    FaroUiPane *p = faro_ui_pane_with(&panes, w);
    if (p != NULL) {
        tell(p->number << 32, FARO_UI_E_CLOSED, faro_str_static("", 0), 0);
    } else if (loop != NULL) {
        g_main_loop_quit(loop);
    }
    return TRUE;
}

/* ---- The windows. */

static GtkWidget *new_window(FaroStr title, int64_t width, int64_t height, GtkWidget *inside) {
    GtkWidget *w = gtk_window_new();
    char *name = to_c(title);
    gtk_window_set_title(GTK_WINDOW(w), name);
    g_free(name);
    gtk_window_set_default_size(GTK_WINDOW(w), (int)width, (int)height);
    gtk_window_set_child(GTK_WINDOW(w), inside);
    g_signal_connect(w, "close-request", G_CALLBACK(window_closes), NULL);
    return w;
}

/* The keys of the menus do the same in every window. */
static void share_keys(GtkWidget *w) {
    GtkEventController *old = g_object_get_data(G_OBJECT(w), "faro-keys");
    if (old != NULL) {
        gtk_widget_remove_controller(w, old);
        g_object_set_data(G_OBJECT(w), "faro-keys", NULL);
    }
    if (keys == NULL) {
        return;
    }
    GtkEventController *own = GTK_EVENT_CONTROLLER(gtk_shortcut_controller_new());
    gtk_shortcut_controller_set_scope(GTK_SHORTCUT_CONTROLLER(own), GTK_SHORTCUT_SCOPE_GLOBAL);
    for (guint i = 0; i < g_list_model_get_n_items(G_LIST_MODEL(keys)); i++) {
        GtkShortcut *one = g_list_model_get_item(G_LIST_MODEL(keys), i);
        gtk_shortcut_controller_add_shortcut(
            GTK_SHORTCUT_CONTROLLER(own), gtk_shortcut_new(g_object_ref(gtk_shortcut_get_trigger(one)), g_object_ref(gtk_shortcut_get_action(one))));
        g_object_unref(one);
    }
    gtk_widget_insert_action_group(w, "faro", G_ACTION_GROUP(actions));
    gtk_widget_add_controller(w, own);
    g_object_set_data(G_OBJECT(w), "faro-keys", own);
}

static void drop_pane(FaroUiPane *p) {
    gtk_window_destroy(GTK_WINDOW(p->window));
}

int64_t faro_ui_more(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    if (window == NULL) {
        faro_trap("ui", "ui_window needs an open window", __FILE__, (uint32_t)__LINE__);
    }
    if (on_event == NULL) {
        return 0;
    }
    FaroUiPane *p = faro_ui_pane_add(&panes, handler, env);
    p->content = new_box();
    p->window = new_window(title, width, height, p->content);
    p->size_told = pack((int)width, (int)height);
    share_keys(p->window);
    if (loop != NULL) {
        gtk_window_present(GTK_WINDOW(p->window));
    }
    return p->number;
}

void faro_ui_less(int64_t number) {
    FaroUiPane *p = faro_ui_pane(&panes, number);
    if (p != NULL) {
        p->is_over = true;
    }
}

int64_t faro_ui_find(FaroStr name) {
    return faro_ui_search(&panes, on_event, event_env, name);
}

void faro_ui_found(int64_t id) {
    panes.found = panes.found == 0 ? id : panes.found;
}

void faro_ui_open(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    if (window != NULL) {
        faro_trap("ui", "ui_run runs already; ui_window opens another window", __FILE__, (uint32_t)__LINE__);
    }
    if (!gtk_init_check()) {
        faro_trap("ui", "GTK finds no screen; is DISPLAY or WAYLAND_DISPLAY set?", __FILE__, (uint32_t)__LINE__);
    }
    static bool has_colors;
    if (!has_colors) {
        has_colors = true;
        GtkCssProvider *css = gtk_css_provider_new();
        gtk_css_provider_load_from_data(css, "label.faro-accent { color: @theme_selected_bg_color; } label.faro-danger { color: @error_color; }", -1);
        gtk_style_context_add_provider_for_display(gdk_display_get_default(), GTK_STYLE_PROVIDER(css), GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
        g_object_unref(css);
    }
    content = new_box();
    gtk_widget_set_vexpand(content, TRUE);
    GtkWidget *all = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    menu_bar = gtk_popover_menu_bar_new_from_model(NULL);
    gtk_widget_set_visible(menu_bar, FALSE);
    gtk_box_append(GTK_BOX(all), menu_bar);
    gtk_box_append(GTK_BOX(all), content);
    window = new_window(title, width, height, all);
    panes = (FaroUiPanes){.drop = drop_pane};
    size_told = pack((int)width, (int)height);
    on_event = handler;
    event_env = env;
    faro_ui_tasks_begin(&tasks);
}

void faro_ui_loop(void) {
    loop = g_main_loop_new(NULL, FALSE);
    guint poller = tasks.poller < 0 ? 0 : g_unix_fd_add(tasks.poller, G_IO_IN, poller_ready, NULL);
    set_alarm();
    gtk_window_present(GTK_WINDOW(window));
    for (FaroUiPane *p = panes.first; p != NULL; p = p->next) {
        gtk_window_present(GTK_WINDOW(p->window));
    }
    g_main_loop_run(loop);
    g_main_loop_unref(loop);
    loop = NULL;
    set_alarm();
    if (poller != 0) {
        g_source_remove(poller);
    }
}

void faro_ui_close(void) {
    on_event = NULL;
    event_env = NULL;
    faro_ui_panes_tell(&panes, 0, FARO_UI_E_CLOSED, faro_str_static("", 0));
    gtk_window_destroy(GTK_WINDOW(window));
    window = NULL;
    content = NULL;
    menu_bar = NULL;
    keys = NULL;
    faro_ui_tasks_end(&tasks);
    g_clear_object(&actions);
    g_clear_pointer(&own_board, g_free);
    faro_ui_ask_free(waiting);
    waiting = NULL;
    faro_ui_table_free(&table);
    while (g_main_context_iteration(NULL, FALSE)) {
    }
}

static void chosen(GSimpleAction *action, GVariant *none, gpointer number) {
    (void)action;
    (void)none;
    tell(0, FARO_UI_E_CHOSEN, faro_str_static("", 0), GPOINTER_TO_INT(number));
}

void faro_ui_menus(FaroStr lines) {
    GMenu *bar = g_menu_new();
    GMenu *menu = NULL;
    GMenu *section = NULL;
    g_clear_object(&actions);
    actions = g_simple_action_group_new();
    if (keys != NULL) {
        gtk_widget_remove_controller(window, keys);
    }
    keys = GTK_EVENT_CONTROLLER(gtk_shortcut_controller_new());
    gtk_shortcut_controller_set_scope(GTK_SHORTCUT_CONTROLLER(keys), GTK_SHORTCUT_SCOPE_GLOBAL);
    int n = 0;
    FaroStr rest = faro_str_static(lines.data, lines.len);
    while (rest.len > 0) {
        FaroStr line = faro_ui_cut(&rest, '\n');
        bool is_menu = line.len == 0 || line.data[0] != '\t';
        char *title = NULL;
        if (is_menu) {
            title = to_c(line);
            menu = g_menu_new();
            g_menu_append_submenu(bar, title, G_MENU_MODEL(menu));
            g_object_unref(menu);
        } else {
            (void)faro_ui_cut(&line, '\t');
            title = to_c(faro_ui_cut(&line, '\t'));
        }
        if (is_menu || title[0] == 0) {
            section = g_menu_new();
            g_menu_append_section(menu, NULL, G_MENU_MODEL(section));
            g_object_unref(section);
        }
        if (!is_menu) {
            char *letter = to_c(faro_ui_cut(&line, '\t'));
            char *name = g_strdup_printf("item%d", n);
            char *whole = g_strdup_printf("faro.%s", name);
            GSimpleAction *action = g_simple_action_new(name, NULL);
            g_simple_action_set_enabled(action, line.len > 0 && line.data[0] == '1');
            g_signal_connect(action, "activate", G_CALLBACK(chosen), GINT_TO_POINTER(n));
            g_action_map_add_action(G_ACTION_MAP(actions), G_ACTION(action));
            g_object_unref(action);
            if (title[0] != 0) {
                GMenuItem *item = g_menu_item_new(title, whole);
                gunichar key = g_utf8_get_char(letter);
                if (key != 0) {
                    GdkModifierType with = GDK_CONTROL_MASK | (g_unichar_isupper(key) ? GDK_SHIFT_MASK : 0);
                    guint value = gdk_unicode_to_keyval(g_unichar_tolower(key));
                    char *shown = gtk_accelerator_name(value, with);
                    g_menu_item_set_attribute(item, "accel", "s", shown);
                    g_free(shown);
                    gtk_shortcut_controller_add_shortcut(GTK_SHORTCUT_CONTROLLER(keys), gtk_shortcut_new(gtk_keyval_trigger_new(value, with), gtk_named_action_new(whole)));
                }
                g_menu_append_item(section, item);
                g_object_unref(item);
            }
            g_free(whole);
            g_free(name);
            g_free(letter);
            n++;
        }
        g_free(title);
    }
    gtk_widget_insert_action_group(window, "faro", G_ACTION_GROUP(actions));
    gtk_widget_add_controller(window, keys);
    for (FaroUiPane *p = panes.first; p != NULL; p = p->next) {
        share_keys(p->window);
    }
    gtk_popover_menu_bar_set_menu_model(GTK_POPOVER_MENU_BAR(menu_bar), G_MENU_MODEL(bar));
    gtk_widget_set_visible(menu_bar, menu != NULL);
    g_object_unref(bar);
}

/* ---- Questions and the clipboard. */

static void answer(FaroUiAsk *a, bool is_yes, FaroStr path) {
    faro_ui_answer(a, is_yes, path);
    tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
}

/* The window that a person uses. */
static GtkWindow *asker(void) {
    for (FaroUiPane *p = panes.first; p != NULL; p = p->next) {
        if (gtk_window_is_active(GTK_WINDOW(p->window))) {
            return p->window;
        }
    }
    return GTK_WINDOW(window);
}

static void answered(GObject *dialog, int response, gpointer data) {
    FaroStr path = faro_str_static("", 0);
    if (GTK_IS_FILE_CHOOSER(dialog) && response == GTK_RESPONSE_ACCEPT) {
        GFile *file = gtk_file_chooser_get_file(GTK_FILE_CHOOSER(dialog));
        char *s = file == NULL ? NULL : g_file_get_path(file);
        if (s == NULL) {
            /* Something that is not on this computer. */
            response = GTK_RESPONSE_CANCEL;
        } else {
            path = faro_str_from_bytes(s, strlen(s));
        }
        g_free(s);
        g_clear_object(&file);
    }
    if (GTK_IS_WINDOW(dialog)) {
        gtk_window_destroy(GTK_WINDOW(dialog));
    } else {
        g_object_unref(dialog);
    }
    answer(data, response == GTK_RESPONSE_ACCEPT, path);
}

void faro_ui_ask(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *env) {
    FaroUiAsk *a = faro_ui_ask_new(kind, title, detail, yes, no, handler, env);
    if (loop == NULL) {
        faro_ui_ask_free(waiting);
        waiting = a;
        return;
    }
    char *title_c = to_c(title);
    char *detail_c = to_c(detail);
    char *yes_c = to_c(yes);
    char *no_c = to_c(no);
    /* shortcut: a question that is open when the window closes keeps its few bytes until the program ends. */
    if (kind == FARO_UI_OPEN || kind == FARO_UI_SAVE) {
        GtkFileChooserNative *files = gtk_file_chooser_native_new(
            title_c, asker(), kind == FARO_UI_OPEN ? GTK_FILE_CHOOSER_ACTION_OPEN : GTK_FILE_CHOOSER_ACTION_SAVE, NULL, NULL);
        gtk_native_dialog_set_modal(GTK_NATIVE_DIALOG(files), TRUE);
        if (kind == FARO_UI_SAVE) {
            gtk_file_chooser_set_current_name(GTK_FILE_CHOOSER(files), detail_c);
        }
        g_signal_connect(files, "response", G_CALLBACK(answered), a);
        gtk_native_dialog_show(GTK_NATIVE_DIALOG(files));
    } else {
        GtkWidget *box = gtk_message_dialog_new(asker(), GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT, GTK_MESSAGE_OTHER, GTK_BUTTONS_NONE, "%s", title_c);
        gtk_message_dialog_format_secondary_text(GTK_MESSAGE_DIALOG(box), "%s", detail_c);
        if (kind == FARO_UI_CONFIRM) {
            gtk_dialog_add_button(GTK_DIALOG(box), no_c, GTK_RESPONSE_CANCEL);
        }
        gtk_dialog_add_button(GTK_DIALOG(box), yes_c, GTK_RESPONSE_ACCEPT);
        gtk_dialog_set_default_response(GTK_DIALOG(box), GTK_RESPONSE_ACCEPT);
        g_signal_connect(box, "response", G_CALLBACK(answered), a);
        gtk_window_present(GTK_WINDOW(box));
    }
    g_free(title_c);
    g_free(detail_c);
    g_free(yes_c);
    g_free(no_c);
}

void faro_ui_copy(FaroStr text) {
    char *s = to_c(text);
    if (loop != NULL) {
        gdk_clipboard_set_text(gtk_widget_get_clipboard(window), s);
        g_free(s);
    } else {
        g_free(own_board);
        own_board = s;
    }
}

static void pasted(GObject *board, GAsyncResult *result, gpointer data) {
    char *s = gdk_clipboard_read_text_finish(GDK_CLIPBOARD(board), result, NULL);
    answer(data, true, s == NULL ? faro_str_static("", 0) : faro_str_from_bytes(s, strlen(s)));
    g_free(s);
}

void faro_ui_paste(FaroUiHandler handler, void *env) {
    FaroStr none = faro_str_static("", 0);
    FaroUiAsk *a = faro_ui_ask_new(FARO_UI_ALERT, none, none, none, none, handler, env);
    if (loop != NULL) {
        gdk_clipboard_read_text_async(gtk_widget_get_clipboard(window), NULL, pasted, a);
    } else {
        answer(a, true, own_board == NULL ? none : faro_str_from_bytes(own_board, strlen(own_board)));
    }
}

/* ---- The controls. */

/* A progress bar that knows no number moves to and fro. */
static gboolean pulse(GtkWidget *bar, GdkFrameClock *clock, gpointer data) {
    (void)clock;
    (void)data;
    gtk_progress_bar_pulse(GTK_PROGRESS_BAR(bar));
    return G_SOURCE_CONTINUE;
}

static void set_progress(GtkWidget *bar, int64_t part) {
    guint ticks = GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(bar), "faro-ticks"));
    if (ticks != 0) {
        gtk_widget_remove_tick_callback(bar, ticks);
    }
    ticks = part < 0 ? gtk_widget_add_tick_callback(bar, pulse, NULL, NULL) : 0;
    g_object_set_data(G_OBJECT(bar), "faro-ticks", GUINT_TO_POINTER(ticks));
    if (part >= 0) {
        gtk_progress_bar_set_fraction(GTK_PROGRESS_BAR(bar), (double)part / 1000);
    }
}

static GtkTextBuffer *buffer_of(GtkWidget *area) {
    return gtk_text_view_get_buffer(GTK_TEXT_VIEW(g_object_get_data(G_OBJECT(area), "faro-inside")));
}

void faro_ui_create(int64_t id, int64_t kind, int64_t parent) {
    gpointer data = (gpointer)(intptr_t)id;
    GtkWidget *v;
    if (kind == FARO_UI_TEXT) {
        v = gtk_label_new("");
        gtk_label_set_wrap(GTK_LABEL(v), TRUE);
        gtk_label_set_wrap_mode(GTK_LABEL(v), PANGO_WRAP_WORD_CHAR);
        gtk_label_set_xalign(GTK_LABEL(v), 0);
    } else if (kind == FARO_UI_BUTTON) {
        v = gtk_button_new_with_label("");
        g_signal_connect(v, "clicked", G_CALLBACK(pressed), data);
    } else if (kind == FARO_UI_CHECKBOX) {
        v = gtk_check_button_new_with_label("");
        g_signal_connect(v, "toggled", G_CALLBACK(toggled), data);
    } else if (kind == FARO_UI_FIELD) {
        v = gtk_entry_new();
        g_object_set_data_full(G_OBJECT(v), "faro-composing", g_new0(Composing, 1), g_free);
        g_signal_connect(v, "changed", G_CALLBACK(changed), data);
        g_signal_connect(v, "activate", G_CALLBACK(submitted), data);
        g_signal_connect(gtk_editable_get_delegate(GTK_EDITABLE(v)), "preedit-changed", G_CALLBACK(composes), data);
    } else if (kind == FARO_UI_AREA) {
        GtkWidget *inside = gtk_text_view_new();
        gtk_text_view_set_wrap_mode(GTK_TEXT_VIEW(inside), GTK_WRAP_WORD_CHAR);
        v = gtk_scrolled_window_new();
        gtk_scrolled_window_set_has_frame(GTK_SCROLLED_WINDOW(v), TRUE);
        gtk_scrolled_window_set_child(GTK_SCROLLED_WINDOW(v), inside);
        g_object_set_data(G_OBJECT(v), "faro-inside", inside);
        g_object_set_data_full(G_OBJECT(v), "faro-composing", g_new0(Composing, 1), g_free);
        g_signal_connect(gtk_text_view_get_buffer(GTK_TEXT_VIEW(inside)), "changed", G_CALLBACK(changed), data);
        g_signal_connect(inside, "preedit-changed", G_CALLBACK(composes), data);
    } else if (kind == FARO_UI_SELECT) {
        v = gtk_drop_down_new(NULL, NULL);
        g_signal_connect(v, "notify::selected", G_CALLBACK(picked_option), data);
    } else if (kind == FARO_UI_SLIDER) {
        v = gtk_scale_new(GTK_ORIENTATION_HORIZONTAL, gtk_adjustment_new(0, 0, 0, 1, 10, 0));
        gtk_scale_set_digits(GTK_SCALE(v), 0);
        g_signal_connect(v, "value-changed", G_CALLBACK(picked), data);
    } else if (kind == FARO_UI_PROGRESS) {
        v = gtk_progress_bar_new();
    } else if (kind == FARO_UI_IMAGE) {
        v = gtk_picture_new();
        gtk_picture_set_can_shrink(GTK_PICTURE(v), TRUE);
    } else {
        GtkWidget *inside = new_box();
        v = gtk_scrolled_window_new();
        gtk_scrolled_window_set_policy(GTK_SCROLLED_WINDOW(v), GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
        gtk_scrolled_window_set_child(GTK_SCROLLED_WINDOW(v), inside);
        g_object_set_data(G_OBJECT(v), "faro-inside", inside);
        g_signal_connect(gtk_scrolled_window_get_vadjustment(GTK_SCROLLED_WINDOW(v)), "value-changed", G_CALLBACK(moved), data);
    }
    GtkWidget *box = parent == 0 ? content_of(id) : g_object_get_data(G_OBJECT(control_of(parent)), "faro-inside");
    gtk_box_append(GTK_BOX(box), v);
    faro_ui_table_add(&table, id, kind, v);
}

/* The label in a control with words, or NULL. */
static GtkWidget *label_in(GtkWidget *v, int64_t kind) {
    GtkWidget *label = kind == FARO_UI_TEXT ? v : kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX ? gtk_widget_get_last_child(v) : NULL;
    return label != NULL && GTK_IS_LABEL(label) ? label : NULL;
}

void faro_ui_set_text(int64_t id, int64_t prop, FaroStr text) {
    GtkWidget *v = control_of(id);
    int64_t kind = faro_ui_slot(&table, id)->kind;
    char *s = to_c(text);
    if (prop == FARO_UI_P_LABEL) {
        GtkWidget *named = kind == FARO_UI_AREA ? g_object_get_data(G_OBJECT(v), "faro-inside") : v;
        gtk_accessible_update_property(GTK_ACCESSIBLE(named), GTK_ACCESSIBLE_PROPERTY_LABEL, s, -1);
        if (kind == FARO_UI_IMAGE) {
            gtk_picture_set_alternative_text(GTK_PICTURE(v), s);
        }
        g_object_set_data_full(G_OBJECT(v), "faro-label", g_strdup(s), g_free);
    } else if (prop == FARO_UI_P_ITEMS) {
        GtkStringList *all = gtk_string_list_new(NULL);
        FaroStr rest = faro_str_static(text.data, text.len);
        while (rest.len > 0) {
            gtk_string_list_take(all, to_c(faro_ui_cut(&rest, '\n')));
        }
        is_writing = true;
        gtk_drop_down_set_model(GTK_DROP_DOWN(v), G_LIST_MODEL(all));
        g_object_set_data(G_OBJECT(v), "faro-blanks", NULL);
        is_writing = false;
        g_object_unref(all);
    } else if (kind == FARO_UI_IMAGE) {
        gtk_picture_set_filename(GTK_PICTURE(v), s);
    } else if (kind == FARO_UI_TEXT) {
        gtk_label_set_text(GTK_LABEL(v), s);
    } else if (kind == FARO_UI_BUTTON) {
        gtk_button_set_label(GTK_BUTTON(v), s);
    } else if (kind == FARO_UI_CHECKBOX) {
        gtk_check_button_set_label(GTK_CHECK_BUTTON(v), s);
    } else if (kind == FARO_UI_FIELD || kind == FARO_UI_AREA) {
        Composing *c = composing_of(v);
        c->is_behind = c->is_composing;
        if (!c->is_composing) {
            is_writing = true;
            if (kind == FARO_UI_AREA) {
                gtk_text_buffer_set_text(buffer_of(v), s, -1);
            } else {
                gtk_editable_set_text(GTK_EDITABLE(v), s);
                gtk_editable_set_position(GTK_EDITABLE(v), -1);
            }
            is_writing = false;
        }
    }
    g_free(s);
}

static void set_style(GtkWidget *v, int64_t kind, int64_t style) {
    PangoAttrList *attrs = pango_attr_list_new();
    if (style != 0) {
        pango_attr_list_insert(attrs, pango_attr_scale_new(style == 1 ? 1.7 : style == 2 ? 1.0 : 0.85));
        pango_attr_list_insert(attrs, pango_attr_weight_new(style == 3 ? PANGO_WEIGHT_NORMAL : PANGO_WEIGHT_BOLD));
    }
    GtkWidget *label = label_in(v, kind);
    if (label != NULL) {
        gtk_label_set_attributes(GTK_LABEL(label), attrs);
    } else if (kind == FARO_UI_FIELD) {
        gtk_entry_set_attributes(GTK_ENTRY(v), attrs);
    }
    pango_attr_list_unref(attrs);
}

static void set_tone(GtkWidget *v, int64_t kind, int64_t tone) {
    static const char *const labels[] = {NULL, "dim-label", "faro-accent", "faro-danger"};
    static const char *const buttons[] = {NULL, NULL, "suggested-action", "destructive-action"};
    const char *const *names = kind == FARO_UI_BUTTON ? buttons : labels;
    for (int i = 1; i < 4; i++) {
        if (names[i] != NULL) {
            gtk_widget_remove_css_class(v, names[i]);
        }
    }
    if ((kind == FARO_UI_BUTTON || kind == FARO_UI_TEXT) && tone > 0 && tone < 4 && names[tone] != NULL) {
        gtk_widget_add_css_class(v, names[tone]);
    }
}

void faro_ui_set_num(int64_t id, int64_t prop, int64_t value) {
    GtkWidget *v = control_of(id);
    int64_t kind = faro_ui_slot(&table, id)->kind;
    if (prop == FARO_UI_P_FOCUS) {
        GtkWidget *has_it = gtk_window_get_focus(GTK_WINDOW(window_of(id)));
        if (has_it != NULL && (has_it == v || gtk_widget_is_ancestor(has_it, v))) {
            gtk_window_set_focus(GTK_WINDOW(window_of(id)), NULL);
        }
    } else if (prop == FARO_UI_P_CONTENT) {
        GtkWidget *inside = g_object_get_data(G_OBJECT(v), "faro-inside");
        g_object_set_qdata(G_OBJECT(inside), height_key(), GINT_TO_POINTER((int)value));
        gtk_widget_queue_resize(inside);
    } else if (prop == FARO_UI_P_ENABLED) {
        gtk_widget_set_sensitive(v, value != 0);
    } else if (prop == FARO_UI_P_CHECKED) {
        is_writing = true;
        gtk_check_button_set_active(GTK_CHECK_BUTTON(v), value != 0);
        is_writing = false;
    } else if (prop == FARO_UI_P_VALUE) {
        is_writing = true;
        if (kind == FARO_UI_SELECT) {
            set_blanks(v, value < 0);
            gtk_drop_down_set_selected(GTK_DROP_DOWN(v), value < 0 ? 0 : (guint)value);
        } else if (kind == FARO_UI_SLIDER) {
            gtk_range_set_value(GTK_RANGE(v), (double)value);
        } else {
            set_progress(v, value);
        }
        is_writing = false;
    } else if (prop == FARO_UI_P_LOW || prop == FARO_UI_P_HIGH) {
        GtkAdjustment *range = gtk_range_get_adjustment(GTK_RANGE(v));
        is_writing = true;
        if (prop == FARO_UI_P_LOW) {
            gtk_adjustment_set_lower(range, (double)value);
        } else {
            gtk_adjustment_set_upper(range, (double)value);
        }
        is_writing = false;
    } else if (prop == FARO_UI_P_STYLE) {
        set_style(v, kind, value);
    } else if (prop == FARO_UI_P_TONE) {
        set_tone(v, kind, value);
    }
}

int64_t faro_ui_measure(int64_t id, int64_t max_width) {
    GtkWidget *v = control_of(id);
    int64_t kind = faro_ui_slot(&table, id)->kind;
    if (kind == FARO_UI_SCROLL) {
        return 0;
    }
    if (kind == FARO_UI_AREA) {
        /* An area has no size of its own; this one shows about four lines. */
        return pack(200, 88);
    }
    if (kind == FARO_UI_IMAGE) {
        GdkPaintable *image = gtk_picture_get_paintable(GTK_PICTURE(v));
        int64_t w = image == NULL ? 0 : gdk_paintable_get_intrinsic_width(image);
        int64_t h = image == NULL ? 0 : gdk_paintable_get_intrinsic_height(image);
        return w > max_width ? pack((int)max_width, (int)(h * max_width / w)) : pack((int)w, (int)h);
    }
    int min = 0;
    int width = 0;
    int height = 0;
    gtk_widget_measure(v, GTK_ORIENTATION_HORIZONTAL, -1, &min, &width, NULL, NULL);
    if (width > max_width && kind == FARO_UI_TEXT) {
        width = MAX((int)max_width, min);
    }
    if (kind == FARO_UI_SLIDER) {
        width = MAX(width, 100);
    }
    gtk_widget_measure(v, GTK_ORIENTATION_VERTICAL, width, NULL, &height, NULL, NULL);
    return pack(width, height);
}

void faro_ui_place(int64_t id, int64_t x, int64_t y, int64_t w, int64_t h) {
    GtkWidget *v = control_of(id);
    GtkAllocation *frame = g_new(GtkAllocation, 1);
    *frame = (GtkAllocation){(int)x, (int)y, (int)w, (int)h};
    g_object_set_qdata_full(G_OBJECT(v), frame_key(), frame, g_free);
    gtk_widget_queue_allocate(gtk_widget_get_parent(v));
}

void faro_ui_remove(int64_t id) {
    GtkWidget *v = control_of(id);
    faro_ui_table_remove(&table, faro_ui_slot(&table, id));
    gtk_box_remove(GTK_BOX(gtk_widget_get_parent(v)), v);
}

void faro_ui_spawn(FaroUiHandler handler, void *env) {
    faro_ui_tasks_spawn(&tasks, handler, env);
}

/* ---- For tests. */

void faro_ui_poke(int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (event == FARO_UI_E_RESIZED) {
        /* A window that nobody sees has no size of its own. */
        size_told = num;
        gtk_window_set_default_size(GTK_WINDOW(window), (int)(num >> 32), (int)(num & 0xFFFFFFFF));
        tell(0, FARO_UI_E_RESIZED, faro_str_static("", 0), num);
        return;
    }
    if (event == FARO_UI_E_CLOSED) {
        /* What gtk_window_close does with a window that shows. */
        (void)window_closes(GTK_WINDOW(window_of(id)), NULL);
        return;
    }
    if (event == FARO_UI_E_ANSWER) {
        FaroUiAsk *a = waiting;
        waiting = NULL;
        if (a != NULL) {
            answer(a, num != 0, faro_str_dup(text));
        }
        return;
    }
    if (event == FARO_UI_E_CHOSEN) {
        char *name = g_strdup_printf("item%d", (int)num);
        g_action_group_activate_action(G_ACTION_GROUP(actions), name, NULL);
        g_free(name);
        return;
    }
    if (event == FARO_UI_E_WAIT) {
        int64_t end = faro_clock_monotonic_ns() + num * 1000000;
        for (int64_t left = num * 1000000; left > 0; left = end - faro_clock_monotonic_ns()) {
            if (faro_loop_turn(left)) {
                tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
            }
        }
        return;
    }
    GtkWidget *v = control_of(id);
    if (event == FARO_UI_E_SCROLLED) {
        /* A window that nobody sees does not tell the bar how much there is. */
        GtkAllocation *frame = g_object_get_qdata(G_OBJECT(v), frame_key());
        double page = frame == NULL ? 0 : frame->height;
        gtk_adjustment_configure(
            gtk_scrolled_window_get_vadjustment(GTK_SCROLLED_WINDOW(v)), (double)num, 0,
            (double)faro_ui_num_of(id, FARO_UI_P_CONTENT), 1, page, page);
        return;
    }
    if (!gtk_widget_get_sensitive(v)) {
        return;
    }
    int64_t kind = faro_ui_slot(&table, id)->kind;
    if (event == FARO_UI_E_PICKED && kind == FARO_UI_SELECT) {
        gtk_drop_down_set_selected(GTK_DROP_DOWN(v), (guint)(num + blanks(v)));
    } else if (event == FARO_UI_E_PICKED) {
        gtk_range_set_value(GTK_RANGE(v), (double)num);
    } else if (event == FARO_UI_E_TEXT && kind == FARO_UI_AREA) {
        char *s = to_c(text);
        is_writing = s[0] != 0;
        gtk_text_buffer_set_text(buffer_of(v), "", 0);
        is_writing = false;
        gtk_text_buffer_insert_at_cursor(buffer_of(v), s, -1);
        g_free(s);
    } else if (event == FARO_UI_E_TEXT) {
        char *s = to_c(text);
        int at = 0;
        /* One change, like typing over what is selected. */
        is_writing = s[0] != 0;
        gtk_editable_delete_text(GTK_EDITABLE(v), 0, -1);
        is_writing = false;
        gtk_editable_insert_text(GTK_EDITABLE(v), s, -1, &at);
        g_free(s);
    } else if (event == FARO_UI_E_SUBMITTED) {
        g_signal_emit_by_name(v, "activate");
    } else if (kind == FARO_UI_CHECKBOX) {
        GtkCheckButton *box = GTK_CHECK_BUTTON(v);
        gtk_check_button_set_active(box, !gtk_check_button_get_active(box));
    } else if (kind == FARO_UI_BUTTON) {
        g_signal_emit_by_name(v, "clicked");
    }
}

FaroStr faro_ui_text_of(int64_t id, int64_t prop) {
    if (id == 0) {
        return waiting == NULL ? faro_str_static("", 0) : faro_str_dup(waiting->title);
    }
    GtkWidget *v = control_of(id);
    int64_t kind = faro_ui_slot(&table, id)->kind;
    const char *s = NULL;
    if (prop == FARO_UI_P_LABEL) {
        s = g_object_get_data(G_OBJECT(v), "faro-label");
    } else if (kind == FARO_UI_TEXT) {
        s = gtk_label_get_text(GTK_LABEL(v));
    } else if (kind == FARO_UI_BUTTON) {
        s = gtk_button_get_label(GTK_BUTTON(v));
    } else if (kind == FARO_UI_CHECKBOX) {
        s = gtk_check_button_get_label(GTK_CHECK_BUTTON(v));
    } else if (kind == FARO_UI_FIELD) {
        s = gtk_editable_get_text(GTK_EDITABLE(v));
    } else if (kind == FARO_UI_SELECT) {
        GtkStringObject *one = gtk_drop_down_get_selected_item(GTK_DROP_DOWN(v));
        s = one == NULL ? NULL : gtk_string_object_get_string(one);
    } else if (kind == FARO_UI_AREA) {
        GtkTextIter start;
        GtkTextIter end;
        gtk_text_buffer_get_bounds(buffer_of(v), &start, &end);
        char *all = gtk_text_buffer_get_text(buffer_of(v), &start, &end, FALSE);
        FaroStr out = faro_str_from_bytes(all, strlen(all));
        g_free(all);
        return out;
    }
    return s == NULL ? faro_str_static("", 0) : faro_str_from_bytes(s, strlen(s));
}

int64_t faro_ui_num_of(int64_t id, int64_t prop) {
    if (id == 0) {
        return tasks.scope != NULL && !faro_task_scope_is_cancelled(tasks.scope);
    }
    GtkWidget *v = control_of(id);
    if (prop == FARO_UI_P_ENABLED) {
        return gtk_widget_get_sensitive(v);
    }
    int64_t kind = faro_ui_slot(&table, id)->kind;
    if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SELECT) {
        guint at = gtk_drop_down_get_selected(GTK_DROP_DOWN(v));
        return at == GTK_INVALID_LIST_POSITION ? -1 : (int64_t)at - blanks(v);
    }
    if (prop == FARO_UI_P_VALUE && kind == FARO_UI_SLIDER) {
        double value = gtk_range_get_value(GTK_RANGE(v));
        return (int64_t)(value < 0 ? value - 0.5 : value + 0.5);
    }
    if (prop == FARO_UI_P_VALUE) {
        return g_object_get_data(G_OBJECT(v), "faro-ticks") != NULL ? -1 : (int64_t)(gtk_progress_bar_get_fraction(GTK_PROGRESS_BAR(v)) * 1000 + 0.5);
    }
    if (prop == FARO_UI_P_CHECKED) {
        return gtk_check_button_get_active(GTK_CHECK_BUTTON(v));
    }
    if (prop == FARO_UI_P_CONTENT) {
        return GPOINTER_TO_INT(g_object_get_qdata(G_OBJECT(g_object_get_data(G_OBJECT(v), "faro-inside")), height_key()));
    }
    return 0;
}

int64_t faro_ui_count(void) {
    return (int64_t)table.live;
}
