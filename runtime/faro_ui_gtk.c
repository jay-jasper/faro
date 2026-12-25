/* std/ui on Linux: GTK 4. */
#define FARO_UI 1
/* GTK 4.8 is the oldest one that this works with; newer ones only advise against some of its calls. */
#define GDK_VERSION_MIN_REQUIRED GDK_VERSION_4_8
#include "faro_ui.h"

#include <gtk/gtk.h>

static FaroUiTable table;
static FaroUiHandler on_event;
static void *event_env;
static GtkWidget *window;
static GtkWidget *content;
static GMainLoop *loop;
/* The last size that the program knows. */
static int64_t size_told;
/* Whether the program itself changes a control, which is no event. */
static bool is_writing;

static void tell(int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (on_event != NULL) {
        (void)on_event(event_env, id, event, text, num);
    } else {
        faro_str_drop(text);
    }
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

static gboolean tell_size(gpointer data) {
    (void)data;
    if (window != NULL) {
        int64_t size = pack(gtk_widget_get_width(content), gtk_widget_get_height(content));
        if (size != size_told) {
            size_told = size;
            tell(0, FARO_UI_E_RESIZED, faro_str_static("", 0), size);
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
    if (box == content && pack(width, height) != size_told) {
        /* Nothing may change while GTK places things. */
        g_idle_add_full(G_PRIORITY_HIGH, tell_size, NULL, NULL);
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

static FaroStr field_text(GtkWidget *field) {
    const char *text = gtk_editable_get_text(GTK_EDITABLE(field));
    return faro_str_from_bytes(text, strlen(text));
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

static void changed(GtkEditable *field, gpointer id) {
    if (!is_writing) {
        composing_of(GTK_WIDGET(field))->is_behind = false;
        tell(id_of(id), FARO_UI_E_TEXT, field_text(GTK_WIDGET(field)), 0);
    }
}

static gboolean catch_up(gpointer id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id_of(id));
    if (slot != NULL && slot->kind == FARO_UI_FIELD && composing_of(slot->control)->is_behind) {
        changed(GTK_EDITABLE(slot->control), id);
    }
    return G_SOURCE_REMOVE;
}

static void composes(GtkText *inside, const char *letters, gpointer id) {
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
    (void)w;
    (void)data;
    if (loop != NULL) {
        g_main_loop_quit(loop);
    }
    return TRUE;
}

/* ---- The window. */

void faro_ui_open(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    if (window != NULL) {
        faro_trap("ui", "a program has one window", __FILE__, (uint32_t)__LINE__);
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
    window = gtk_window_new();
    char *name = to_c(title);
    gtk_window_set_title(GTK_WINDOW(window), name);
    g_free(name);
    gtk_window_set_default_size(GTK_WINDOW(window), (int)width, (int)height);
    content = new_box();
    gtk_window_set_child(GTK_WINDOW(window), content);
    g_signal_connect(window, "close-request", G_CALLBACK(window_closes), NULL);
    size_told = pack((int)width, (int)height);
    on_event = handler;
    event_env = env;
}

void faro_ui_loop(void) {
    loop = g_main_loop_new(NULL, FALSE);
    gtk_window_present(GTK_WINDOW(window));
    g_main_loop_run(loop);
    g_main_loop_unref(loop);
    loop = NULL;
}

void faro_ui_close(void) {
    on_event = NULL;
    event_env = NULL;
    gtk_window_destroy(GTK_WINDOW(window));
    window = NULL;
    content = NULL;
    faro_ui_table_free(&table);
    while (g_main_context_iteration(NULL, FALSE)) {
    }
}

/* ---- The controls. */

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
    } else {
        GtkWidget *inside = new_box();
        v = gtk_scrolled_window_new();
        gtk_scrolled_window_set_policy(GTK_SCROLLED_WINDOW(v), GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
        gtk_scrolled_window_set_child(GTK_SCROLLED_WINDOW(v), inside);
        g_object_set_data(G_OBJECT(v), "faro-inside", inside);
    }
    GtkWidget *box = parent == 0 ? content : g_object_get_data(G_OBJECT(control_of(parent)), "faro-inside");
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
        gtk_accessible_update_property(GTK_ACCESSIBLE(v), GTK_ACCESSIBLE_PROPERTY_LABEL, s, -1);
        g_object_set_data_full(G_OBJECT(v), "faro-label", g_strdup(s), g_free);
    } else if (kind == FARO_UI_TEXT) {
        gtk_label_set_text(GTK_LABEL(v), s);
    } else if (kind == FARO_UI_BUTTON) {
        gtk_button_set_label(GTK_BUTTON(v), s);
    } else if (kind == FARO_UI_CHECKBOX) {
        gtk_check_button_set_label(GTK_CHECK_BUTTON(v), s);
    } else if (kind == FARO_UI_FIELD) {
        Composing *c = composing_of(v);
        c->is_behind = c->is_composing;
        if (!c->is_composing) {
            is_writing = true;
            gtk_editable_set_text(GTK_EDITABLE(v), s);
            gtk_editable_set_position(GTK_EDITABLE(v), -1);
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
    if (prop == FARO_UI_P_CONTENT) {
        GtkWidget *inside = g_object_get_data(G_OBJECT(v), "faro-inside");
        g_object_set_qdata(G_OBJECT(inside), height_key(), GINT_TO_POINTER((int)value));
        gtk_widget_queue_resize(inside);
    } else if (prop == FARO_UI_P_ENABLED) {
        gtk_widget_set_sensitive(v, value != 0);
    } else if (prop == FARO_UI_P_CHECKED) {
        is_writing = true;
        gtk_check_button_set_active(GTK_CHECK_BUTTON(v), value != 0);
        is_writing = false;
    } else if (prop == FARO_UI_P_STYLE) {
        set_style(v, kind, value);
    } else if (prop == FARO_UI_P_TONE) {
        set_tone(v, kind, value);
    }
}

int64_t faro_ui_measure(int64_t id, int64_t max_width) {
    GtkWidget *v = control_of(id);
    int min = 0;
    int width = 0;
    int height = 0;
    gtk_widget_measure(v, GTK_ORIENTATION_HORIZONTAL, -1, &min, &width, NULL, NULL);
    if (width > max_width && faro_ui_slot(&table, id)->kind == FARO_UI_TEXT) {
        width = MAX((int)max_width, min);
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

/* ---- For tests. */

void faro_ui_poke(int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (event == FARO_UI_E_RESIZED) {
        /* A window that nobody sees has no size of its own. */
        size_told = num;
        gtk_window_set_default_size(GTK_WINDOW(window), (int)(num >> 32), (int)(num & 0xFFFFFFFF));
        tell(0, FARO_UI_E_RESIZED, faro_str_static("", 0), num);
        return;
    }
    GtkWidget *v = control_of(id);
    if (!gtk_widget_get_sensitive(v)) {
        return;
    }
    int64_t kind = faro_ui_slot(&table, id)->kind;
    if (event == FARO_UI_E_TEXT) {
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
    }
    return s == NULL ? faro_str_static("", 0) : faro_str_from_bytes(s, strlen(s));
}

int64_t faro_ui_num_of(int64_t id, int64_t prop) {
    GtkWidget *v = control_of(id);
    if (prop == FARO_UI_P_ENABLED) {
        return gtk_widget_get_sensitive(v);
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
