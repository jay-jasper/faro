/* What std/ui needs from an operating system. Each system has a file faro_ui_<name>.c; `faroc build`
 * adds it when a program calls `ui_run` or `ui_test`, and defines FARO_UI. All calls come from the
 * main thread. */
#ifndef FARO_UI_H
#define FARO_UI_H

#include "faro_rt.h"

/* The order is that of the enums in std/ui/src/screen.faro and native.faro. */
enum {
    FARO_UI_TEXT,
    FARO_UI_BUTTON,
    FARO_UI_FIELD,
    FARO_UI_CHECKBOX,
    FARO_UI_SCROLL,
    FARO_UI_AREA,
    FARO_UI_SELECT,
    FARO_UI_SLIDER,
    FARO_UI_PROGRESS,
    FARO_UI_IMAGE,
    FARO_UI_N_CONTROLS
};
enum {
    FARO_UI_P_TEXT,
    FARO_UI_P_LABEL,
    FARO_UI_P_ENABLED,
    FARO_UI_P_CHECKED,
    FARO_UI_P_STYLE,
    FARO_UI_P_TONE,
    FARO_UI_P_CONTENT,
    FARO_UI_P_ITEMS,
    FARO_UI_P_VALUE,
    FARO_UI_P_LOW,
    FARO_UI_P_HIGH,
    /* Only 0: takes the keyboard away from the control, if it has it. */
    FARO_UI_P_FOCUS
};
enum {
    FARO_UI_E_PRESSED,
    FARO_UI_E_TEXT,
    FARO_UI_E_TOGGLED,
    FARO_UI_E_SUBMITTED,
    FARO_UI_E_RESIZED,
    FARO_UI_E_PICKED,
    FARO_UI_E_CHOSEN,
    /* The state can be another one, so show it again. */
    FARO_UI_E_AGAIN,
    /* Only for faro_ui_poke. */
    FARO_UI_E_ANSWER,
    /* `num` is how much of the inside is above what shows. */
    FARO_UI_E_SCROLLED,
    /* Only for faro_ui_poke: lets the tasks run for `num` milliseconds. */
    FARO_UI_E_WAIT,
    /* A person closed this window, which is not the first one. */
    FARO_UI_E_CLOSED,
    /* Calls faro_ui_found if a control of this window has the text, label or key `text`. */
    FARO_UI_E_FIND
};
enum { FARO_UI_ALERT, FARO_UI_CONFIRM, FARO_UI_OPEN, FARO_UI_SAVE };

/* Hears of everything that happens; takes over `text`. A size is `width << 32 | height`. The upper half
 * of a number `id` is that of the window, and what is left is 0 for the window itself. The first window
 * has the number 0. */
typedef FaroUnit (*FaroUiHandler)(void *env, int64_t id, int64_t event, FaroStr text, int64_t num);

#ifdef FARO_UI
#include <stdlib.h>
#include <string.h>

/* Makes the window, but shows nothing yet. `env` lives until faro_ui_close. */
void faro_ui_open(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env);
/* Shows the window and comes back when it is closed. */
void faro_ui_loop(void);
void faro_ui_close(void);
/* Another window with a handler of its own; gives its number, or 0 if the first one closes just now. It
 * shows at once if the first one does. */
int64_t faro_ui_more(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env);
/* Its own handler closes such a window, after its controls are gone. */
void faro_ui_less(int64_t window);
void faro_ui_create(int64_t id, int64_t control, int64_t parent);
void faro_ui_set_text(int64_t id, int64_t prop, FaroStr text);
void faro_ui_set_num(int64_t id, int64_t prop, int64_t value);
/* The size as `width << 32 | height`. The width of a scroll is that of its bar, or 0 if that takes no room. */
int64_t faro_ui_measure(int64_t id, int64_t max_width);
void faro_ui_place(int64_t id, int64_t x, int64_t y, int64_t w, int64_t h);
void faro_ui_remove(int64_t id);
/* See `menus` in std/ui/src/screen.faro. */
void faro_ui_menus(FaroStr lines);
/* Asks a person, and hands `handler` the file and whether they said yes, later. For a file to save,
 * `detail` is its first name. While the window does not show, the question waits for faro_ui_poke. */
void faro_ui_ask(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *env);
/* While the window does not show, the clipboard is one of this program only. */
void faro_ui_copy(FaroStr text);
void faro_ui_paste(FaroUiHandler handler, void *env);
/* Runs `handler` as a task of the window, which ends with it. */
void faro_ui_spawn(FaroUiHandler handler, void *env);
/* For tests: does what a person would do, and says what the control shows. */
void faro_ui_poke(int64_t id, int64_t event, FaroStr text, int64_t num);
FaroStr faro_ui_text_of(int64_t id, int64_t prop);
/* The number 0 is the window: 1 while it is open. */
int64_t faro_ui_num_of(int64_t id, int64_t prop);
/* How many controls there are. */
int64_t faro_ui_count(void);
/* The first control with this text, label or key in any window, or 0. */
int64_t faro_ui_find(FaroStr name);
void faro_ui_found(int64_t id);

/* ---- What the backends share: the controls by number. The table is sorted, and new numbers are nearly
 * always the largest; a removed control leaves an empty place until half of them are empty. */
typedef struct {
    int64_t id;
    int64_t kind;
    void *control;
} FaroUiSlot;

typedef struct {
    FaroUiSlot *slots;
    size_t len;
    size_t cap;
    size_t live;
} FaroUiTable;

static inline FaroUiSlot *faro_ui_slot(FaroUiTable *t, int64_t id) {
    size_t lo = 0;
    size_t hi = t->len;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (t->slots[mid].id < id) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    return lo < t->len && t->slots[lo].id == id && t->slots[lo].control != NULL ? &t->slots[lo] : NULL;
}

static inline void faro_ui_table_add(FaroUiTable *t, int64_t id, int64_t kind, void *control) {
    if (t->len == t->cap) {
        size_t cap = t->cap == 0 ? 64 : t->cap * 2;
        FaroUiSlot *slots = realloc(t->slots, cap * sizeof(FaroUiSlot));
        if (slots == NULL) {
            faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
        }
        t->slots = slots;
        t->cap = cap;
    }
    size_t at = t->len;
    for (; at > 0 && t->slots[at - 1].id > id; at--) {
        t->slots[at] = t->slots[at - 1];
    }
    t->slots[at] = (FaroUiSlot){id, kind, control};
    t->len++;
    t->live++;
}

static inline void faro_ui_table_remove(FaroUiTable *t, FaroUiSlot *slot) {
    slot->control = NULL;
    t->live--;
    if (t->live * 2 < t->len) {
        size_t n = 0;
        for (size_t i = 0; i < t->len; i++) {
            if (t->slots[i].control != NULL) {
                t->slots[n++] = t->slots[i];
            }
        }
        t->len = n;
    }
}

static inline void faro_ui_table_free(FaroUiTable *t) {
    free(t->slots);
    t->slots = NULL;
    t->len = 0;
    t->cap = 0;
    t->live = 0;
}

/* ---- The windows after the first one. */
typedef struct FaroUiPane {
    int64_t number;
    FaroUiHandler handler;
    void *env;
    /* The window of the system, what its controls are in, and which one had the keyboard. */
    void *window;
    void *content;
    void *focus;
    int64_t size_told;
    /* How many calls of the handler run now. */
    int busy;
    bool is_over;
    struct FaroUiPane *next;
} FaroUiPane;

typedef struct {
    /* The one with the lowest number. */
    FaroUiPane *first;
    /* Frees the window of the system. */
    void (*drop)(FaroUiPane *pane);
    int64_t last_number;
    int64_t found;
    bool is_sharing;
} FaroUiPanes;

static inline FaroUiPane *faro_ui_pane(const FaroUiPanes *all, int64_t number) {
    FaroUiPane *p = all->first;
    while (p != NULL && p->number != number) {
        p = p->next;
    }
    return p;
}

/* The one with this window or content. */
static inline FaroUiPane *faro_ui_pane_with(const FaroUiPanes *all, const void *what) {
    FaroUiPane *p = all->first;
    while (p != NULL && p->window != what && p->content != what) {
        p = p->next;
    }
    return p;
}

static inline FaroUiPane *faro_ui_pane_add(FaroUiPanes *all, FaroUiHandler handler, void *env) {
    FaroUiPane *p = calloc(1, sizeof(FaroUiPane));
    if (p == NULL) {
        faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    faro_rc_inc(env);
    all->last_number += 1;
    p->number = all->last_number;
    p->handler = handler;
    p->env = env;
    FaroUiPane **at = &all->first;
    while (*at != NULL) {
        at = &(*at)->next;
    }
    *at = p;
    return p;
}

/* The handler can say that the window is over; it goes when no call of the handler needs it. */
static inline void faro_ui_pane_tell(FaroUiPanes *all, FaroUiPane *p, int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (p->is_over) {
        faro_str_drop(text);
        return;
    }
    p->busy += 1;
    (void)p->handler(p->env, id, event, text, num);
    p->busy -= 1;
    if (p->is_over && p->busy == 0) {
        FaroUiPane **at = &all->first;
        while (*at != p) {
            at = &(*at)->next;
        }
        *at = p->next;
        all->drop(p);
        faro_rc_dec(p->env);
        free(p);
    }
}

/* What `event` tells every window from the first pane on, in the order of their numbers. */
static inline void faro_ui_panes_tell(FaroUiPanes *all, int64_t but, int64_t event, FaroStr text) {
    int64_t done = 0;
    FaroUiPane *p = all->first;
    while (p != NULL) {
        done = p->number;
        if (done != but) {
            faro_ui_pane_tell(all, p, done << 32, event, faro_str_dup(text), 0);
        }
        p = all->first;
        while (p != NULL && p->number <= done) {
            p = p->next;
        }
    }
}

/* All windows show the same state, so what happens in one of them can change the others. `handler` is
 * that of the first window, or NULL when it closes. */
static inline void faro_ui_tell(FaroUiPanes *all, FaroUiHandler handler, void *env, int64_t id, int64_t event, FaroStr text, int64_t num) {
    int64_t number = id >> 32;
    FaroUiPane *p = number == 0 ? NULL : faro_ui_pane(all, number);
    if (p != NULL) {
        faro_ui_pane_tell(all, p, id, event, text, num);
    } else if (number == 0 && handler != NULL) {
        (void)handler(env, id, event, text, num);
    } else {
        faro_str_drop(text);
    }
    if (all->is_sharing || event == FARO_UI_E_RESIZED || event == FARO_UI_E_SCROLLED) {
        return;
    }
    all->is_sharing = true;
    if (number != 0 && handler != NULL) {
        (void)handler(env, 0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
    }
    faro_ui_panes_tell(all, number, FARO_UI_E_AGAIN, faro_str_static("", 0));
    all->is_sharing = false;
}

static inline int64_t faro_ui_search(FaroUiPanes *all, FaroUiHandler handler, void *env, FaroStr name) {
    all->found = 0;
    if (handler != NULL) {
        (void)handler(env, 0, FARO_UI_E_FIND, faro_str_dup(name), 0);
    }
    faro_ui_panes_tell(all, 0, FARO_UI_E_FIND, name);
    return all->found;
}

/* ---- Questions that wait for an answer. */
typedef struct {
    int64_t kind;
    FaroStr title;
    FaroStr detail;
    FaroStr yes;
    FaroStr no;
    FaroUiHandler handler;
    void *env;
} FaroUiAsk;

static inline FaroUiAsk *faro_ui_ask_new(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *env) {
    FaroUiAsk *a = malloc(sizeof(FaroUiAsk));
    if (a == NULL) {
        faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    faro_rc_inc(env);
    *a = (FaroUiAsk){kind, faro_str_dup(title), faro_str_dup(detail), faro_str_dup(yes), faro_str_dup(no), handler, env};
    return a;
}

static inline void faro_ui_ask_free(FaroUiAsk *a) {
    if (a != NULL) {
        faro_str_drop(a->title);
        faro_str_drop(a->detail);
        faro_str_drop(a->yes);
        faro_str_drop(a->no);
        faro_rc_dec(a->env);
        free(a);
    }
}

/* ---- The tasks of the window. */
typedef struct {
    FaroTaskScope *scope;
    /* Can be read when a task can go on; -1 if there is no such thing. */
    int poller;
} FaroUiTasks;

typedef struct {
    FaroUiHandler handler;
    void *env;
} FaroUiJob;

static inline void faro_ui_job_drop(void *job) {
    faro_rc_dec(((FaroUiJob *)job)->env);
}

static inline void faro_ui_job_run(void *raw) {
    FaroUiJob *job = raw;
    (void)job->handler(job->env, 0, 0, faro_str_static("", 0), 1);
}

static inline void faro_ui_tasks_begin(FaroUiTasks *t) {
    t->scope = faro_task_scope_begin();
    t->poller = faro_loop_hold();
}

static inline void faro_ui_tasks_spawn(FaroUiTasks *t, FaroUiHandler handler, void *env) {
    if (t->scope == NULL) {
        faro_trap("ui", "ui_spawn needs an open window", __FILE__, (uint32_t)__LINE__);
    }
    FaroUiJob *job = faro_rc_alloc(sizeof(FaroUiJob), FARO_TAG_CLOSURE, faro_ui_job_drop);
    faro_rc_inc(env);
    *job = (FaroUiJob){handler, env};
    faro_task_scope_spawn(t->scope, faro_ui_job_run, job);
}

static inline void faro_ui_tasks_end(FaroUiTasks *t) {
    faro_task_scope_finish(t->scope);
    t->scope = NULL;
    faro_loop_release();
}

/* The next part of `*rest` up to `end`, which goes. */
static inline FaroStr faro_ui_cut(FaroStr *rest, char end) {
    const char *at = rest->len == 0 ? NULL : memchr(rest->data, end, rest->len);
    size_t n = at == NULL ? rest->len : (size_t)(at - rest->data);
    FaroStr part = faro_str_static(rest->data, n);
    size_t used = at == NULL ? n : n + 1;
    rest->data += used;
    rest->len -= used;
    return part;
}

/* Takes over `text`. */
static inline void faro_ui_answer(FaroUiAsk *a, bool is_yes, FaroStr text) {
    (void)a->handler(a->env, 0, 0, text, is_yes);
    faro_ui_ask_free(a);
}

#else /* A program that uses std/ui, but opens no window. */

static inline _Noreturn void faro_ui_none(void) {
    faro_trap("ui", "this program has no window", __FILE__, (uint32_t)__LINE__);
}
static inline void faro_ui_open(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    (void)title;
    (void)width;
    (void)height;
    (void)handler;
    (void)env;
    faro_ui_none();
}
static inline void faro_ui_loop(void) {
    faro_ui_none();
}
static inline void faro_ui_close(void) {
    faro_ui_none();
}
static inline int64_t faro_ui_more(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    (void)title;
    (void)width;
    (void)height;
    (void)handler;
    (void)env;
    faro_ui_none();
}
static inline void faro_ui_less(int64_t window) {
    (void)window;
    faro_ui_none();
}
static inline int64_t faro_ui_find(FaroStr name) {
    (void)name;
    faro_ui_none();
}
static inline void faro_ui_found(int64_t id) {
    (void)id;
    faro_ui_none();
}
static inline void faro_ui_create(int64_t id, int64_t control, int64_t parent) {
    (void)id;
    (void)control;
    (void)parent;
    faro_ui_none();
}
static inline void faro_ui_set_text(int64_t id, int64_t prop, FaroStr text) {
    (void)id;
    (void)prop;
    (void)text;
    faro_ui_none();
}
static inline void faro_ui_set_num(int64_t id, int64_t prop, int64_t value) {
    (void)id;
    (void)prop;
    (void)value;
    faro_ui_none();
}
static inline int64_t faro_ui_measure(int64_t id, int64_t max_width) {
    (void)id;
    (void)max_width;
    faro_ui_none();
}
static inline void faro_ui_place(int64_t id, int64_t x, int64_t y, int64_t w, int64_t h) {
    (void)id;
    (void)x;
    (void)y;
    (void)w;
    (void)h;
    faro_ui_none();
}
static inline void faro_ui_remove(int64_t id) {
    (void)id;
    faro_ui_none();
}
static inline void faro_ui_menus(FaroStr lines) {
    (void)lines;
    faro_ui_none();
}
static inline void faro_ui_ask(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *env) {
    (void)kind;
    (void)title;
    (void)detail;
    (void)yes;
    (void)no;
    (void)handler;
    (void)env;
    faro_ui_none();
}
static inline void faro_ui_copy(FaroStr text) {
    (void)text;
    faro_ui_none();
}
static inline void faro_ui_paste(FaroUiHandler handler, void *env) {
    (void)handler;
    (void)env;
    faro_ui_none();
}
static inline void faro_ui_spawn(FaroUiHandler handler, void *env) {
    (void)handler;
    (void)env;
    faro_ui_none();
}
static inline void faro_ui_poke(int64_t id, int64_t event, FaroStr text, int64_t num) {
    (void)id;
    (void)event;
    (void)text;
    (void)num;
    faro_ui_none();
}
static inline FaroStr faro_ui_text_of(int64_t id, int64_t prop) {
    (void)id;
    (void)prop;
    faro_ui_none();
}
static inline int64_t faro_ui_num_of(int64_t id, int64_t prop) {
    (void)id;
    (void)prop;
    faro_ui_none();
}
static inline int64_t faro_ui_count(void) {
    faro_ui_none();
}

#endif
#endif
