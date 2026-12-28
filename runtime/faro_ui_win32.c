/* std/ui on Windows: the controls of user32 and comctl32 version 6. */
#define FARO_UI 1
#define UNICODE 1
#define COBJMACROS 1
#define WIN32_LEAN_AND_MEAN 1
/* Windows 10, where each screen has its own scale. */
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#include "faro_ui.h"

#include <windows.h>

#include <commctrl.h>
#include <commdlg.h>
#include <objbase.h>
#include <oleacc.h>
#include <stdio.h>
#include <wincodec.h>

/* What windres would add to a program: its manifest, as the one resource (kind 24, number 1). It asks
 * for the controls of today and says that the program scales itself. */
__asm__(
    ".section .rsrc,\"dr\"\n    .balign 8\n"
    "    .long 0, 0, 0\n    .short 0, 1\n    .long 24, 0x80000018\n"
    "    .long 0, 0, 0\n    .short 0, 1\n    .long 1, 0x80000030\n"
    "    .long 0, 0, 0\n    .short 0, 1\n    .long 1033, 72\n"
    "    .rva faro_manifest\n    .long faro_manifest_end - faro_manifest, 0, 0\n"
    "faro_manifest:\n    .ascii \""
    "<assembly xmlns='urn:schemas-microsoft-com:asm.v1' manifestVersion='1.0'>"
    "<dependency><dependentAssembly><assemblyIdentity type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0'"
    " processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'/></dependentAssembly></dependency>"
    "<compatibility xmlns='urn:schemas-microsoft-com:compatibility.v1'><application>"
    "<supportedOS Id='{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}'/></application></compatibility>"
    "<application xmlns='urn:schemas-microsoft-com:asm.v3'><windowsSettings>"
    "<dpiAwareness xmlns='http://schemas.microsoft.com/SMI/2016/WindowsSettings'>PerMonitorV2</dpiAwareness>"
    "</windowsSettings></application></assembly>\"\n"
    "faro_manifest_end:\n    .balign 8\n    .text\n");

enum {
    /* A task can go on. */
    M_TASKS = WM_APP,
    /* A question; `lp` is it. */
    M_ASK,
    /* The scroll with the number `lp` shows another part since its size changed. */
    M_MOVED,
    /* The control `lp` can go now. */
    M_DROP
};
/* The number of the first menu item. */
enum { FIRST_ITEM = 100 };

/* Where a control lies, not scaled. */
typedef struct {
    int64_t x;
    int64_t y;
    int64_t w;
    int64_t h;
} Frame;

/* A window, with the scale of the screen that it is on. */
typedef struct {
    HWND hwnd;
    /* The upper half of the numbers of what is in it. */
    int64_t base;
    int dpi;
    /* By style. */
    HFONT fonts[4];
    /* The control that had the keyboard before the person went to another window. */
    HWND left;
    /* The last size that the program knows. */
    int64_t size_told;
} Space;

typedef struct {
    int64_t id;
    int64_t kind;
    Space *in;
    HWND hwnd;
    Frame frame;
    int64_t style;
    int64_t tone;
    /* Of a slider and a progress bar. */
    int64_t value;
    /* Of a scroll: the height of its inside, and how many pixels of it are above what shows. */
    int64_t content;
    int top;
    /* An input method puts letters together; meanwhile nobody may disturb the field. */
    bool is_composing;
    /* The program wrote something meanwhile, and the field does not show it. */
    bool is_behind;
    char *label;
    size_t label_len;
    IWICBitmap *picture;
    /* The picture in the size that it has on the screen. */
    HBITMAP shown;
    int shown_w;
    int shown_h;
} Thing;

static FaroUiTable table;
static FaroUiHandler on_event;
static void *event_env;
static HWND window;
static Space main_space;
static HACCEL keys;
static IWICImagingFactory *images;
static IAccPropServices *names;
static FaroUiAsk *waiting;
/* The clipboard of a window that nobody sees. */
static char *own_board;
static size_t own_board_len;
/* Whether the program itself changes a control, which is no event. */
static bool is_writing;
/* Whether the window shows. */
static bool is_looping;
/* The control that tells something now, which has to live until it is done. */
static HWND speaking;
static FaroUiTasks tasks;
static FaroUiPanes panes;

/* A task can have begun to wait. */
static void set_alarm(void) {
    if (!is_looping) {
        return;
    }
    int64_t ns = faro_loop_next();
    if (ns >= 0) {
        int64_t ms = (ns + 999999) / 1000000;
        (void)SetTimer(window, 1, ms > 1000000000 ? 1000000000u : (UINT)ms, NULL);
    } else {
        (void)KillTimer(window, 1);
    }
    faro_loop_watch(window, M_TASKS);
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

static int64_t pack(int64_t width, int64_t height) {
    return width << 32 | height;
}

/* The window that the control `id` is in. */
static Space *space_of(int64_t id) {
    FaroUiPane *p = faro_ui_pane(&panes, id >> 32);
    return p == NULL ? &main_space : p->content;
}

/* NULL for what is no window of the program. */
static Space *space_at(HWND hwnd) {
    FaroUiPane *p = hwnd == NULL ? NULL : faro_ui_pane_with(&panes, hwnd);
    return p != NULL ? p->content : hwnd != NULL && hwnd == window ? &main_space : NULL;
}

/* ---- The scale of the screen. */

static int px(const Space *in, int64_t n) {
    int64_t all = n * in->dpi + (n < 0 ? -48 : 48);
    return (int)(all / 96);
}

/* Never less than it needs. */
static int64_t from_px(const Space *in, int64_t n) {
    return (n * 96 + in->dpi - 1) / in->dpi;
}

/* ---- Texts. */

static void *get_memory(size_t n) {
    void *p = calloc(n, 1);
    if (p == NULL) {
        faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    return p;
}

typedef enum {
    PLAIN,
    /* Lines end as Windows wants it. */
    LINES,
    /* `&` is a letter here, and does not mark the next one. */
    KEYS
} Way;

/* free() it. */
static wchar_t *wide(FaroStr s, Way way) {
    int len = s.len > INT32_MAX / 2 ? INT32_MAX / 2 : (int)s.len;
    int n = len == 0 ? 0 : MultiByteToWideChar(CP_UTF8, 0, s.data, len, NULL, 0);
    wchar_t *raw = get_memory(((size_t)n + 1) * sizeof(wchar_t));
    if (n > 0) {
        (void)MultiByteToWideChar(CP_UTF8, 0, s.data, len, raw, n);
    }
    if (way == PLAIN) {
        return raw;
    }
    wchar_t *out = get_memory(((size_t)n * 2 + 1) * sizeof(wchar_t));
    size_t to = 0;
    for (int i = 0; i < n; i++) {
        if (way == LINES && raw[i] == L'\n') {
            out[to++] = L'\r';
        } else if (way == KEYS && raw[i] == L'&') {
            out[to++] = L'&';
        }
        out[to++] = raw[i];
    }
    free(raw);
    return out;
}

/* Changes `s` on the way. */
static FaroStr narrow(wchar_t *s, Way way) {
    int n = 0;
    for (int i = 0; s[i] != 0; i++) {
        if (way == LINES && s[i] == L'\r') {
            continue;
        }
        /* Two stand for one. */
        i += way == KEYS && s[i] == L'&' && s[i + 1] == L'&';
        s[n++] = s[i];
    }
    int len = n == 0 ? 0 : WideCharToMultiByte(CP_UTF8, 0, s, n, NULL, 0, NULL, NULL);
    if (len == 0) {
        return faro_str_static("", 0);
    }
    char *bytes = get_memory((size_t)len);
    (void)WideCharToMultiByte(CP_UTF8, 0, s, n, bytes, len, NULL, NULL);
    FaroStr out = faro_str_from_bytes(bytes, (size_t)len);
    free(bytes);
    return out;
}

/* free() it. */
static wchar_t *words_of(HWND hwnd) {
    int n = GetWindowTextLengthW(hwnd);
    wchar_t *s = get_memory(((size_t)n + 1) * sizeof(wchar_t));
    (void)GetWindowTextW(hwnd, s, n + 1);
    return s;
}

static Way way_of(int64_t kind) {
    return kind == FARO_UI_AREA ? LINES : kind == FARO_UI_BUTTON || kind == FARO_UI_CHECKBOX ? KEYS : PLAIN;
}

/* ---- The controls. */

/* NULL for the window and for what is not from here. */
static Thing *thing_of(HWND hwnd) {
    return hwnd == NULL ? NULL : (Thing *)GetWindowLongPtrW(hwnd, GWLP_USERDATA);
}

static Thing *control_of(int64_t id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id);
    if (slot == NULL) {
        faro_trap("ui", "no control has this number", __FILE__, (uint32_t)__LINE__);
    }
    return slot->control;
}

static void make_fonts(Space *in) {
    NONCLIENTMETRICSW m = {.cbSize = sizeof(m)};
    (void)SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, sizeof(m), &m, 0, (UINT)in->dpi);
    for (int i = 0; i < 4; i++) {
        LOGFONTW f = m.lfMessageFont;
        f.lfHeight = (LONG)(f.lfHeight * (i == 1 ? 1.7 : i == 3 ? 0.85 : 1.0));
        f.lfWeight = i == 1 || i == 2 ? FW_SEMIBOLD : FW_NORMAL;
        in->fonts[i] = CreateFontIndirectW(&f);
    }
}

static void drop_fonts(Space *in) {
    for (int i = 0; i < 4; i++) {
        (void)DeleteObject(in->fonts[i]);
        in->fonts[i] = NULL;
    }
}

static void place(Thing *t) {
    Thing *in = thing_of(GetParent(t->hwnd));
    int up = in == NULL ? 0 : in->top;
    /* The height of a select is the one with its list open. */
    int h = px(t->in, t->frame.h) + (t->kind == FARO_UI_SELECT ? px(t->in, 300) : 0);
    (void)SetWindowPos(t->hwnd, NULL, px(t->in, t->frame.x), px(t->in, t->frame.y) - up, px(t->in, t->frame.w), h, SWP_NOZORDER | SWP_NOACTIVATE);
}

static int height_of(HWND hwnd) {
    RECT r = {0, 0, 0, 0};
    (void)GetClientRect(hwnd, &r);
    return r.bottom;
}

/* `is_later`: from the middle of placing things, when nothing else may change. */
static void scroll_to(Thing *t, int64_t top, bool is_later) {
    int all = px(t->in, t->content);
    int room = height_of(t->hwnd);
    top = top > all - room ? all - room : top;
    top = top < 0 ? 0 : top;
    bool is_moved = top != t->top;
    t->top = (int)top;
    if (is_moved) {
        for (HWND w = GetWindow(t->hwnd, GW_CHILD); w != NULL; w = GetWindow(w, GW_HWNDNEXT)) {
            Thing *kid = thing_of(w);
            if (kid != NULL) {
                place(kid);
            }
        }
    }
    SCROLLINFO info = {.cbSize = sizeof(info), .fMask = SIF_RANGE | SIF_PAGE | SIF_POS, .nMax = all > 0 ? all - 1 : 0, .nPage = (UINT)room, .nPos = t->top};
    (void)SetScrollInfo(t->hwnd, SB_VERT, &info, TRUE);
    if (is_moved && is_later && is_looping) {
        (void)PostMessageW(window, M_MOVED, 0, (LPARAM)t->id);
    } else if (is_moved) {
        tell(t->id, FARO_UI_E_SCROLLED, faro_str_static("", 0), (int64_t)t->top * 96 / t->in->dpi);
    }
}

static void turn_bar(Thing *t, WPARAM what) {
    SCROLLINFO info = {.cbSize = sizeof(info), .fMask = SIF_TRACKPOS};
    (void)GetScrollInfo(t->hwnd, SB_VERT, &info);
    int page = height_of(t->hwnd);
    int64_t top = t->top;
    switch (LOWORD(what)) {
        case SB_LINEUP: top -= px(t->in, 40); break;
        case SB_LINEDOWN: top += px(t->in, 40); break;
        case SB_PAGEUP: top -= page; break;
        case SB_PAGEDOWN: top += page; break;
        case SB_TOP: top = 0; break;
        case SB_BOTTOM: top = INT32_MAX; break;
        case SB_THUMBTRACK:
        case SB_THUMBPOSITION: top = info.nTrackPos; break;
        default: return;
    }
    scroll_to(t, top, false);
}

static void turn_wheel(Thing *t, WPARAM what) {
    static int rest;
    UINT lines = 3;
    (void)SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, &lines, 0);
    int step = lines == WHEEL_PAGESCROLL ? height_of(t->hwnd) : (int)lines * px(t->in, 20);
    /* A good wheel sends small parts of a notch. */
    rest += (short)HIWORD(what) * step;
    int by = rest / WHEEL_DELTA;
    rest -= by * WHEEL_DELTA;
    if (by != 0) {
        scroll_to(t, (int64_t)t->top - by, false);
    }
}

static FaroStr text_in(Thing *t) {
    wchar_t *s = words_of(t->hwnd);
    FaroStr out = narrow(s, way_of(t->kind));
    free(s);
    return out;
}

static void changed(Thing *t) {
    if (!is_writing) {
        t->is_behind = false;
        tell(t->id, FARO_UI_E_TEXT, text_in(t), 0);
    }
}

/* What a control tells the window that it is in. `t` can be gone afterwards. */
static void hear(Thing *t, int what) {
    HWND before = speaking;
    speaking = t->hwnd;
    if (t->kind == FARO_UI_BUTTON && what == BN_CLICKED) {
        tell(t->id, FARO_UI_E_PRESSED, faro_str_static("", 0), 0);
    } else if (t->kind == FARO_UI_CHECKBOX && what == BN_CLICKED) {
        tell(t->id, FARO_UI_E_TOGGLED, faro_str_static("", 0), SendMessageW(t->hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED);
    } else if ((t->kind == FARO_UI_FIELD || t->kind == FARO_UI_AREA) && what == EN_CHANGE) {
        changed(t);
    } else if (t->kind == FARO_UI_SELECT && what == CBN_SELCHANGE) {
        tell(t->id, FARO_UI_E_PICKED, faro_str_static("", 0), faro_ui_num_of(t->id, FARO_UI_P_VALUE));
    }
    speaking = before;
}

static void hear_slider(Thing *t) {
    int64_t value = (int32_t)SendMessageW(t->hwnd, TBM_GETPOS, 0, 0);
    if (value != t->value) {
        t->value = value;
        HWND before = speaking;
        speaking = t->hwnd;
        tell(t->id, FARO_UI_E_PICKED, faro_str_static("", 0), value);
        speaking = before;
    }
}

/* The colors of words, which lie on the color of the window. */
static LRESULT color(HDC dc, Thing *t) {
    static const int by_tone[] = {COLOR_WINDOWTEXT, COLOR_GRAYTEXT, COLOR_HOTLIGHT};
    (void)SetTextColor(dc, t->tone == 3 ? RGB(196, 43, 28) : GetSysColor(by_tone[t->tone > 0 && t->tone < 3 ? t->tone : 0]));
    (void)SetBkColor(dc, GetSysColor(COLOR_WINDOW));
    return (LRESULT)GetSysColorBrush(COLOR_WINDOW);
}

/* What the window and a scroll hear from the controls in them. */
static bool from_control(UINT m, WPARAM wp, LPARAM lp, LRESULT *out) {
    Thing *t = lp == 0 ? NULL : m == WM_COMMAND || m == WM_HSCROLL || m == WM_CTLCOLORSTATIC ? thing_of((HWND)lp) : NULL;
    if (t == NULL) {
        return false;
    }
    if (m == WM_CTLCOLORSTATIC) {
        /* A field that is off asks this too, and keeps its own color. */
        if (t->kind == FARO_UI_FIELD || t->kind == FARO_UI_AREA) {
            return false;
        }
        *out = color((HDC)wp, t);
        return true;
    }
    if (m == WM_COMMAND) {
        hear(t, HIWORD(wp));
    } else {
        hear_slider(t);
    }
    *out = 0;
    return true;
}

static LRESULT CALLBACK scroll_proc(HWND hwnd, UINT m, WPARAM wp, LPARAM lp) {
    LRESULT out = 0;
    Thing *t = thing_of(hwnd);
    if (t == NULL) {
        return DefWindowProcW(hwnd, m, wp, lp);
    }
    if (from_control(m, wp, lp, &out)) {
        return out;
    }
    if (m == WM_VSCROLL && lp == 0) {
        turn_bar(t, wp);
        return 0;
    }
    if (m == WM_MOUSEWHEEL && px(t->in, t->content) > height_of(hwnd)) {
        turn_wheel(t, wp);
        return 0;
    }
    if (m == WM_SIZE) {
        scroll_to(t, t->top, true);
        return 0;
    }
    return DefWindowProcW(hwnd, m, wp, lp);
}

/* ---- Pictures. */

static void drop_shown(Thing *t) {
    if (t->shown != NULL) {
        (void)DeleteObject(t->shown);
        t->shown = NULL;
    }
}

static void load_picture(Thing *t, const wchar_t *path) {
    drop_shown(t);
    if (t->picture != NULL) {
        (void)IWICBitmap_Release(t->picture);
        t->picture = NULL;
    }
    if (images == NULL && FAILED(CoCreateInstance(&CLSID_WICImagingFactory, NULL, CLSCTX_INPROC_SERVER, &IID_IWICImagingFactory, (void **)&images))) {
        images = NULL;
        return;
    }
    IWICBitmapDecoder *file = NULL;
    IWICBitmapFrameDecode *first = NULL;
    IWICFormatConverter *pixels = NULL;
    bool is_ok = SUCCEEDED(IWICImagingFactory_CreateDecoderFromFilename(images, path, NULL, GENERIC_READ, WICDecodeMetadataCacheOnDemand, &file)) &&
        SUCCEEDED(IWICBitmapDecoder_GetFrame(file, 0, &first)) &&
        SUCCEEDED(IWICImagingFactory_CreateFormatConverter(images, &pixels)) &&
        SUCCEEDED(IWICFormatConverter_Initialize(pixels, (IWICBitmapSource *)first, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, NULL, 0, WICBitmapPaletteTypeCustom)) &&
        SUCCEEDED(IWICImagingFactory_CreateBitmapFromSource(images, (IWICBitmapSource *)pixels, WICBitmapCacheOnLoad, &t->picture));
    if (!is_ok) {
        t->picture = NULL;
    }
    if (pixels != NULL) {
        (void)IWICFormatConverter_Release(pixels);
    }
    if (first != NULL) {
        (void)IWICBitmapFrameDecode_Release(first);
    }
    if (file != NULL) {
        (void)IWICBitmapDecoder_Release(file);
    }
    (void)InvalidateRect(t->hwnd, NULL, TRUE);
}

static void picture_size(Thing *t, int64_t *w, int64_t *h) {
    UINT wide_ = 0;
    UINT high = 0;
    if (t->picture != NULL) {
        (void)IWICBitmap_GetSize(t->picture, &wide_, &high);
    }
    *w = wide_;
    *h = high;
}

/* Makes `t->shown` that large. */
static void scale_picture(Thing *t, int w, int h) {
    if (t->shown != NULL && t->shown_w == w && t->shown_h == h) {
        return;
    }
    drop_shown(t);
    BITMAPINFO info = {.bmiHeader = {.biSize = sizeof(BITMAPINFOHEADER), .biWidth = w, .biHeight = -h, .biPlanes = 1, .biBitCount = 32}};
    void *bits = NULL;
    IWICBitmapScaler *scaler = NULL;
    t->shown = CreateDIBSection(NULL, &info, DIB_RGB_COLORS, &bits, NULL, 0);
    bool is_ok = t->shown != NULL && SUCCEEDED(IWICImagingFactory_CreateBitmapScaler(images, &scaler)) &&
        SUCCEEDED(IWICBitmapScaler_Initialize(scaler, (IWICBitmapSource *)t->picture, (UINT)w, (UINT)h, WICBitmapInterpolationModeFant)) &&
        SUCCEEDED(IWICBitmapScaler_CopyPixels(scaler, NULL, (UINT)w * 4, (UINT)w * 4 * (UINT)h, bits));
    if (scaler != NULL) {
        (void)IWICBitmapScaler_Release(scaler);
    }
    if (!is_ok) {
        drop_shown(t);
    }
    t->shown_w = w;
    t->shown_h = h;
}

static void paint_picture(Thing *t, HDC dc) {
    RECT r = {0, 0, 0, 0};
    int64_t w = 0;
    int64_t h = 0;
    (void)GetClientRect(t->hwnd, &r);
    picture_size(t, &w, &h);
    if (w == 0 || h == 0 || r.right == 0 || r.bottom == 0) {
        return;
    }
    /* As large as it can be without another shape. */
    bool is_wide = w * r.bottom > h * r.right;
    int to_w = is_wide ? r.right : (int)(w * r.bottom / h);
    int to_h = is_wide ? (int)(h * r.right / w) : r.bottom;
    scale_picture(t, to_w > 0 ? to_w : 1, to_h > 0 ? to_h : 1);
    if (t->shown == NULL) {
        return;
    }
    HDC from = CreateCompatibleDC(dc);
    HGDIOBJ before = SelectObject(from, t->shown);
    BLENDFUNCTION blend = {AC_SRC_OVER, 0, 255, AC_SRC_ALPHA};
    (void)GdiAlphaBlend(dc, (r.right - t->shown_w) / 2, (r.bottom - t->shown_h) / 2, t->shown_w, t->shown_h, from, 0, 0, t->shown_w, t->shown_h, blend);
    (void)SelectObject(from, before);
    (void)DeleteDC(from);
}

static LRESULT CALLBACK picture_proc(HWND hwnd, UINT m, WPARAM wp, LPARAM lp) {
    Thing *t = thing_of(hwnd);
    if (m == WM_PAINT && t != NULL) {
        PAINTSTRUCT ps;
        HDC dc = BeginPaint(hwnd, &ps);
        paint_picture(t, dc);
        (void)EndPaint(hwnd, &ps);
        return 0;
    }
    return DefWindowProcW(hwnd, m, wp, lp);
}

/* ---- Questions and the clipboard. */

static void answer(FaroUiAsk *a, bool is_yes, FaroStr path) {
    faro_ui_answer(a, is_yes, path);
    tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
}

/* The window that a person uses. */
static HWND asker(void) {
    Space *in = space_at(GetActiveWindow());
    return in == NULL ? window : in->hwnd;
}

static void ask_file(FaroUiAsk *a) {
    enum { LONGEST = 32768 };
    wchar_t *title = wide(a->title, PLAIN);
    wchar_t *first = wide(a->detail, PLAIN);
    wchar_t *path = get_memory(LONGEST * sizeof(wchar_t));
    if (a->kind == FARO_UI_SAVE) {
        for (int i = 0; first[i] != 0 && i < 255; i++) {
            path[i] = first[i] < 32 || wcschr(L"<>:\"/\\|?*", first[i]) != NULL ? L'_' : first[i];
        }
    }
    OPENFILENAMEW o = {.lStructSize = sizeof(o), .hwndOwner = asker(), .lpstrFile = path, .nMaxFile = LONGEST, .lpstrTitle = title};
    o.Flags = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | (a->kind == FARO_UI_OPEN ? OFN_FILEMUSTEXIST : OFN_OVERWRITEPROMPT);
    bool is_yes = a->kind == FARO_UI_OPEN ? GetOpenFileNameW(&o) : GetSaveFileNameW(&o);
    /* Paths have `/` in Faro, on every system. */
    for (wchar_t *at = path; *at != 0; at++) {
        *at = *at == L'\\' ? L'/' : *at;
    }
    FaroStr chosen = is_yes ? narrow(path, PLAIN) : faro_str_static("", 0);
    free(path);
    free(first);
    free(title);
    answer(a, is_yes, chosen);
}

static void ask_words(FaroUiAsk *a) {
    HWND owner = asker();
    wchar_t *name = words_of(owner);
    wchar_t *title = wide(a->title, PLAIN);
    wchar_t *detail = wide(a->detail, PLAIN);
    wchar_t *yes = wide(a->yes, KEYS);
    wchar_t *no = wide(a->no, KEYS);
    TASKDIALOG_BUTTON buttons[2] = {{IDOK, yes}, {IDCANCEL, no}};
    TASKDIALOGCONFIG c = {.cbSize = sizeof(c), .hwndParent = owner, .pszWindowTitle = name, .pszMainInstruction = title};
    c.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW;
    c.pszContent = detail[0] == 0 ? NULL : detail;
    c.cButtons = a->kind == FARO_UI_CONFIRM ? 2 : 1;
    c.pButtons = buttons;
    c.nDefaultButton = IDOK;
    int pressed = 0;
    (void)TaskDialogIndirect(&c, &pressed, NULL, NULL);
    free(no);
    free(yes);
    free(detail);
    free(title);
    free(name);
    answer(a, pressed == IDOK, faro_str_static("", 0));
}

void faro_ui_ask(int64_t kind, FaroStr title, FaroStr detail, FaroStr yes, FaroStr no, FaroUiHandler handler, void *env) {
    FaroUiAsk *a = faro_ui_ask_new(kind, title, detail, yes, no, handler, env);
    if (!is_looping) {
        faro_ui_ask_free(waiting);
        waiting = a;
    } else if (!PostMessageW(window, M_ASK, 0, (LPARAM)a)) {
        /* A question on Windows waits for its answer, which a task must not do for the others. */
        faro_ui_ask_free(a);
    }
}

void faro_ui_copy(FaroStr text) {
    if (!is_looping) {
        free(own_board);
        own_board = get_memory(text.len + 1);
        own_board_len = text.len;
        if (text.len > 0) {
            memcpy(own_board, text.data, text.len);
        }
        return;
    }
    wchar_t *s = wide(text, LINES);
    size_t size = (wcslen(s) + 1) * sizeof(wchar_t);
    HGLOBAL board = GlobalAlloc(GMEM_MOVEABLE, size);
    void *to = board == NULL ? NULL : GlobalLock(board);
    if (to != NULL) {
        memcpy(to, s, size);
        (void)GlobalUnlock(board);
        if (OpenClipboard(window)) {
            (void)EmptyClipboard();
            if (SetClipboardData(CF_UNICODETEXT, board) != NULL) {
                board = NULL;
            }
            (void)CloseClipboard();
        }
    }
    if (board != NULL) {
        (void)GlobalFree(board);
    }
    free(s);
}

void faro_ui_paste(FaroUiHandler handler, void *env) {
    FaroStr none = faro_str_static("", 0);
    FaroStr text = none;
    FaroUiAsk *a = faro_ui_ask_new(FARO_UI_ALERT, none, none, none, none, handler, env);
    if (!is_looping) {
        text = own_board == NULL ? none : faro_str_from_bytes(own_board, own_board_len);
    } else if (OpenClipboard(window)) {
        HANDLE board = GetClipboardData(CF_UNICODETEXT);
        const wchar_t *from = board == NULL ? NULL : GlobalLock(board);
        if (from != NULL) {
            size_t n = wcsnlen(from, GlobalSize(board) / sizeof(wchar_t));
            wchar_t *s = get_memory((n + 1) * sizeof(wchar_t));
            memcpy(s, from, n * sizeof(wchar_t));
            (void)GlobalUnlock(board);
            text = narrow(s, LINES);
            free(s);
        }
        (void)CloseClipboard();
    }
    answer(a, true, text);
}

/* ---- The keyboard. */

static bool is_before(const Thing *a, const Thing *b) {
    int64_t y = 2 * a->frame.y + a->frame.h - 2 * b->frame.y - b->frame.h;
    return y < 0 || (y == 0 && a->frame.x < b->frame.x);
}

static int by_place(const void *a, const void *b) {
    const Thing *x = *(Thing *const *)a;
    const Thing *y = *(Thing *const *)b;
    return is_before(x, y) ? -1 : is_before(y, x) ? 1 : 0;
}

/* Tab goes from window to window in the order in which Windows has them, which is that of their
 * making. This puts them in the order in which a person reads them. */
static void order_children(HWND parent) {
    size_t n = 0;
    for (HWND w = GetWindow(parent, GW_CHILD); w != NULL; w = GetWindow(w, GW_HWNDNEXT)) {
        n += thing_of(w) != NULL;
    }
    Thing **all = get_memory((n + 1) * sizeof(Thing *));
    n = 0;
    for (HWND w = GetWindow(parent, GW_CHILD); w != NULL; w = GetWindow(w, GW_HWNDNEXT)) {
        if (thing_of(w) != NULL) {
            all[n++] = thing_of(w);
        }
    }
    qsort(all, n, sizeof(Thing *), by_place);
    HWND after = HWND_TOP;
    for (size_t i = 0; i < n; i++) {
        (void)SetWindowPos(all[i]->hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        after = all[i]->hwnd;
        if (all[i]->kind == FARO_UI_SCROLL) {
            order_children(after);
        }
    }
    free(all);
}

/* Scrolls so that a person sees the control. */
static void reveal(Thing *t) {
    for (Thing *in = t == NULL ? NULL : thing_of(GetParent(t->hwnd)); in != NULL; in = thing_of(GetParent(t->hwnd))) {
        int above = px(t->in, t->frame.y);
        int below = above + px(t->in, t->frame.h) - height_of(in->hwnd);
        if (above < in->top) {
            scroll_to(in, above, false);
        } else if (below > in->top) {
            scroll_to(in, below, false);
        }
        t = in;
    }
}

static void next_control(HWND in, bool is_back) {
    order_children(in);
    HWND to = GetNextDlgTabItem(in, GetFocus(), is_back);
    /* Shows where the keyboard is, which Windows hides until a person uses it. */
    (void)SendMessageW(in, WM_CHANGEUISTATE, MAKEWPARAM(UIS_CLEAR, UISF_HIDEFOCUS), 0);
    if (to != NULL) {
        (void)SetFocus(to);
        Thing *t = thing_of(to);
        if (t != NULL && t->kind == FARO_UI_FIELD) {
            (void)SendMessageW(to, EM_SETSEL, 0, -1);
        }
        reveal(t);
    }
}

/* The keys that Windows leaves to the program. */
static bool take_key(const MSG *m) {
    if (m->message != WM_KEYDOWN) {
        return false;
    }
    Thing *t = thing_of(m->hwnd);
    Space *in = space_at(GetAncestor(m->hwnd, GA_ROOT));
    if (in != NULL && m->wParam == VK_TAB && GetKeyState(VK_CONTROL) >= 0) {
        next_control(in->hwnd, GetKeyState(VK_SHIFT) < 0);
        return true;
    }
    if (t == NULL) {
        return false;
    }
    if (m->wParam == VK_RETURN && t->kind == FARO_UI_FIELD) {
        tell(t->id, FARO_UI_E_SUBMITTED, faro_str_static("", 0), 0);
        return true;
    }
    if (m->wParam == VK_RETURN && t->kind == FARO_UI_BUTTON) {
        hear(t, BN_CLICKED);
        return true;
    }
    /* It would only beep. */
    return m->wParam == VK_ESCAPE && t->kind == FARO_UI_FIELD;
}

static LRESULT CALLBACK edit_proc(HWND hwnd, UINT m, WPARAM wp, LPARAM lp, UINT_PTR number, DWORD_PTR data) {
    (void)data;
    if (m == WM_NCDESTROY) {
        (void)RemoveWindowSubclass(hwnd, edit_proc, number);
        return DefSubclassProc(hwnd, m, wp, lp);
    }
    Thing *t = thing_of(hwnd);
    if (t != NULL && m == WM_IME_STARTCOMPOSITION) {
        t->is_composing = true;
    }
    LRESULT out = DefSubclassProc(hwnd, m, wp, lp);
    /* The word that comes out of it can have removed the field. */
    t = thing_of(hwnd);
    if (t != NULL && m == WM_IME_ENDCOMPOSITION) {
        t->is_composing = false;
        if (t->is_behind) {
            hear(t, EN_CHANGE);
        }
    }
    return out;
}

/* ---- The window. */

static void tell_size(Space *in) {
    RECT r = {0, 0, 0, 0};
    (void)GetClientRect(in->hwnd, &r);
    int64_t size = pack((int64_t)r.right * 96 / in->dpi, (int64_t)r.bottom * 96 / in->dpi);
    if (size != in->size_told) {
        in->size_told = size;
        tell(in->base, FARO_UI_E_RESIZED, faro_str_static("", 0), size);
    }
}

static void set_font(const Thing *t) {
    if (t->kind != FARO_UI_SCROLL && t->kind != FARO_UI_IMAGE) {
        (void)SendMessageW(t->hwnd, WM_SETFONT, (WPARAM)t->in->fonts[t->style], TRUE);
    }
}

/* The window came to a screen with another scale. */
static void rescale(Space *in, int to, const RECT *frame) {
    in->dpi = to;
    drop_fonts(in);
    make_fonts(in);
    for (size_t i = 0; i < table.len; i++) {
        Thing *t = table.slots[i].control;
        if (t != NULL && t->in == in) {
            set_font(t);
            place(t);
        }
    }
    (void)SetWindowPos(in->hwnd, NULL, frame->left, frame->top, frame->right - frame->left, frame->bottom - frame->top, SWP_NOZORDER | SWP_NOACTIVATE);
}

static LRESULT CALLBACK window_proc(HWND hwnd, UINT m, WPARAM wp, LPARAM lp) {
    LRESULT out = 0;
    Space *in = space_at(hwnd);
    if (in == NULL) {
        return DefWindowProcW(hwnd, m, wp, lp);
    }
    if (from_control(m, wp, lp, &out)) {
        return out;
    }
    switch (m) {
        case M_TASKS:
        case WM_TIMER:
            if (is_looping) {
                run_tasks();
            }
            return 0;
        case M_ASK: {
            FaroUiAsk *a = (FaroUiAsk *)lp;
            if (a->kind == FARO_UI_OPEN || a->kind == FARO_UI_SAVE) {
                ask_file(a);
            } else {
                ask_words(a);
            }
            return 0;
        }
        case M_MOVED: {
            FaroUiSlot *slot = faro_ui_slot(&table, (int64_t)lp);
            if (slot != NULL) {
                tell(slot->id, FARO_UI_E_SCROLLED, faro_str_static("", 0), (int64_t)((Thing *)slot->control)->top * 96 / ((Thing *)slot->control)->in->dpi);
            }
            return 0;
        }
        case M_DROP:
            (void)DestroyWindow((HWND)lp);
            return 0;
        case WM_COMMAND:
            if (lp == 0 && LOWORD(wp) >= FIRST_ITEM) {
                tell(0, FARO_UI_E_CHOSEN, faro_str_static("", 0), LOWORD(wp) - FIRST_ITEM);
            }
            return 0;
        case WM_SIZE:
            if (is_looping && wp != SIZE_MINIMIZED) {
                tell_size(in);
            }
            return 0;
        case WM_DPICHANGED:
            rescale(in, LOWORD(wp), (const RECT *)lp);
            return 0;
        case WM_ACTIVATE:
            if (LOWORD(wp) == WA_INACTIVE) {
                in->left = GetFocus();
            }
            break;
        case WM_SETFOCUS:
            if (in->left != NULL && IsChild(hwnd, in->left)) {
                (void)SetFocus(in->left);
            }
            return 0;
        case WM_CLOSE:
            if (in != &main_space) {
                tell(in->base, FARO_UI_E_CLOSED, faro_str_static("", 0), 0);
                return 0;
            }
            is_looping = false;
            /* It can come while the loop waits for a message, and is none itself then. */
            (void)PostMessageW(window, WM_NULL, 0, 0);
            return 0;
        default:
            break;
    }
    return DefWindowProcW(hwnd, m, wp, lp);
}

static void add_class(const wchar_t *name, WNDPROC proc) {
    WNDCLASSEXW c = {.cbSize = sizeof(c), .lpfnWndProc = proc, .hInstance = GetModuleHandleW(NULL), .lpszClassName = name};
    c.style = proc == picture_proc ? CS_HREDRAW | CS_VREDRAW : 0;
    c.hCursor = LoadCursorW(NULL, IDC_ARROW);
    c.hIcon = LoadIconW(NULL, IDI_APPLICATION);
    c.hbrBackground = (HBRUSH)(COLOR_WINDOW + 1);
    if (RegisterClassExW(&c) == 0) {
        faro_trap("ui", "Windows does not let this program make windows", __FILE__, (uint32_t)__LINE__);
    }
}

static void begin_space(Space *in, FaroStr title, int64_t width, int64_t height) {
    wchar_t *name = wide(title, PLAIN);
    in->hwnd = CreateWindowExW(
        WS_EX_CONTROLPARENT, L"FaroWindow", name, WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, (int)width, (int)height, NULL, NULL, GetModuleHandleW(NULL), NULL);
    free(name);
    if (in->hwnd == NULL) {
        faro_trap("ui", "Windows cannot make a window here", __FILE__, (uint32_t)__LINE__);
    }
    in->dpi = (int)GetDpiForWindow(in->hwnd);
    in->left = NULL;
    in->size_told = pack(width, height);
    make_fonts(in);
}

static void show_space(Space *in) {
    RECT r = {0, 0, px(in, in->size_told >> 32), px(in, in->size_told & 0xFFFFFFFF)};
    (void)AdjustWindowRectExForDpi(&r, WS_OVERLAPPEDWINDOW, GetMenu(in->hwnd) != NULL, WS_EX_CONTROLPARENT, (UINT)in->dpi);
    (void)SetWindowPos(in->hwnd, NULL, 0, 0, r.right - r.left, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    (void)ShowWindow(in->hwnd, SW_SHOWNORMAL);
}

static void drop_pane(FaroUiPane *p) {
    Space *in = p->content;
    if (speaking != NULL) {
        /* It can be a control in this window. */
        (void)ShowWindow(in->hwnd, SW_HIDE);
        (void)PostMessageW(window, M_DROP, 0, (LPARAM)in->hwnd);
    } else {
        (void)DestroyWindow(in->hwnd);
    }
    drop_fonts(in);
    free(in);
}

int64_t faro_ui_more(FaroStr title, int64_t width, int64_t height, FaroUiHandler handler, void *env) {
    if (window == NULL) {
        faro_trap("ui", "ui_window needs an open window", __FILE__, (uint32_t)__LINE__);
    }
    if (on_event == NULL) {
        return 0;
    }
    Space *in = get_memory(sizeof(Space));
    begin_space(in, title, width, height);
    FaroUiPane *p = faro_ui_pane_add(&panes, handler, env);
    in->base = p->number << 32;
    p->content = in;
    p->window = in->hwnd;
    if (is_looping) {
        show_space(in);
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
    static bool has_classes;
    if (!has_classes) {
        has_classes = true;
        INITCOMMONCONTROLSEX all = {sizeof(all), ICC_STANDARD_CLASSES | ICC_BAR_CLASSES | ICC_PROGRESS_CLASS};
        (void)InitCommonControlsEx(&all);
        add_class(L"FaroWindow", window_proc);
        add_class(L"FaroScroll", scroll_proc);
        add_class(L"FaroPicture", picture_proc);
        /* For pictures, names and the dialogs of files; the program keeps it until it ends. */
        (void)CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
    begin_space(&main_space, title, width, height);
    window = main_space.hwnd;
    panes = (FaroUiPanes){.drop = drop_pane};
    on_event = handler;
    event_env = env;
    faro_ui_tasks_begin(&tasks);
}

/* shortcut: a program that starts from the Explorer shows its console for a moment; -mwindows when it may not. */
static void leave_console(void) {
    DWORD users[2];
    if (GetConsoleProcessList(users, 2) == 1) {
        /* Nobody else uses it, so it came with the program. What goes to a file still does. */
        if (GetFileType(GetStdHandle(STD_OUTPUT_HANDLE)) == FILE_TYPE_CHAR) {
            (void)freopen("NUL", "w", stdout);
        }
        if (GetFileType(GetStdHandle(STD_ERROR_HANDLE)) == FILE_TYPE_CHAR) {
            (void)freopen("NUL", "w", stderr);
        }
        (void)FreeConsole();
    }
}

void faro_ui_loop(void) {
    leave_console();
    is_looping = true;
    show_space(&main_space);
    for (FaroUiPane *p = panes.first; p != NULL; p = p->next) {
        show_space(p->content);
    }
    tell_size(&main_space);
    set_alarm();
    MSG m;
    while (is_looping && GetMessageW(&m, NULL, 0, 0) > 0) {
        if ((keys == NULL || TranslateAcceleratorW(window, keys, &m) == 0) && !take_key(&m)) {
            (void)TranslateMessage(&m);
            (void)DispatchMessageW(&m);
        }
    }
    is_looping = false;
    (void)KillTimer(window, 1);
}

static void free_thing(Thing *t) {
    drop_shown(t);
    if (t->picture != NULL) {
        (void)IWICBitmap_Release(t->picture);
    }
    if (names != NULL && t->label != NULL) {
        MSAAPROPID all[2] = {PROPID_ACC_NAME, PROPID_ACC_ROLE};
        (void)IAccPropServices_ClearHwndProps(names, t->hwnd, (DWORD)OBJID_CLIENT, CHILDID_SELF, all, 2);
    }
    free(t->label);
    (void)SetWindowLongPtrW(t->hwnd, GWLP_USERDATA, 0);
    free(t);
}

void faro_ui_close(void) {
    on_event = NULL;
    event_env = NULL;
    faro_ui_panes_tell(&panes, 0, FARO_UI_E_CLOSED, faro_str_static("", 0));
    MSG m;
    while (PeekMessageW(&m, window, M_ASK, M_ASK, PM_REMOVE)) {
        faro_ui_ask_free((FaroUiAsk *)m.lParam);
    }
    while (PeekMessageW(&m, window, M_DROP, M_DROP, PM_REMOVE)) {
        (void)DestroyWindow((HWND)m.lParam);
    }
    for (size_t i = 0; i < table.len; i++) {
        if (table.slots[i].control != NULL) {
            free_thing(table.slots[i].control);
        }
    }
    faro_ui_table_free(&table);
    HWND old = window;
    window = NULL;
    (void)DestroyWindow(old);
    if (keys != NULL) {
        (void)DestroyAcceleratorTable(keys);
        keys = NULL;
    }
    drop_fonts(&main_space);
    main_space.hwnd = NULL;
    faro_ui_tasks_end(&tasks);
    free(own_board);
    own_board = NULL;
    faro_ui_ask_free(waiting);
    waiting = NULL;
}

void faro_ui_menus(FaroStr lines) {
    HMENU bar = CreateMenu();
    HMENU menu = NULL;
    size_t most = 1;
    for (size_t i = 0; i < lines.len; i++) {
        most += lines.data[i] == '\n';
    }
    ACCEL *fast = get_memory(most * sizeof(ACCEL));
    int n_fast = 0;
    int n = 0;
    FaroStr rest = faro_str_static(lines.data, lines.len);
    while (rest.len > 0) {
        FaroStr line = faro_ui_cut(&rest, '\n');
        if (line.len == 0 || line.data[0] != '\t') {
            wchar_t *title = wide(line, KEYS);
            menu = CreatePopupMenu();
            (void)AppendMenuW(bar, MF_POPUP, (UINT_PTR)menu, title);
            free(title);
            continue;
        }
        (void)faro_ui_cut(&line, '\t');
        FaroStr words = faro_ui_cut(&line, '\t');
        FaroStr letter = faro_ui_cut(&line, '\t');
        UINT_PTR item = (UINT_PTR)(FIRST_ITEM + n);
        n++;
        if (words.len == 0) {
            (void)AppendMenuW(menu, MF_SEPARATOR, item, NULL);
            continue;
        }
        wchar_t *title = wide(words, KEYS);
        wchar_t *key = wide(letter, PLAIN);
        wchar_t *shown = get_memory((wcslen(title) + 32) * sizeof(wchar_t));
        wcscpy(shown, title);
        if (key[0] != 0) {
            bool is_upper = IsCharUpperW(key[0]);
            wchar_t big[2] = {key[0], 0};
            (void)CharUpperW(big);
            wcscat(shown, is_upper ? L"\tCtrl+Shift+" : L"\tCtrl+");
            wcscat(shown, big);
            SHORT code = VkKeyScanW(key[0]);
            if (code != -1) {
                fast[n_fast++] = (ACCEL){(BYTE)(FVIRTKEY | FCONTROL | (is_upper ? FSHIFT : 0)), (WORD)(code & 0xFF), (WORD)item};
            }
        }
        (void)AppendMenuW(menu, MF_STRING | (line.len > 0 && line.data[0] == '1' ? MF_ENABLED : MF_GRAYED), item, shown);
        free(shown);
        free(key);
        free(title);
    }
    HMENU old = GetMenu(window);
    if (menu == NULL) {
        (void)DestroyMenu(bar);
        bar = NULL;
    }
    (void)SetMenu(window, bar);
    if (old != NULL) {
        (void)DestroyMenu(old);
    }
    if (keys != NULL) {
        (void)DestroyAcceleratorTable(keys);
    }
    keys = n_fast == 0 ? NULL : CreateAcceleratorTableW(fast, n_fast);
    free(fast);
}

/* ---- What std/ui asks for. */

void faro_ui_create(int64_t id, int64_t kind, int64_t parent) {
    static const struct {
        const wchar_t *name;
        DWORD style;
        DWORD more;
    } by_kind[] = {
        [FARO_UI_TEXT] = {WC_STATICW, SS_LEFT | SS_NOPREFIX | SS_EDITCONTROL, 0},
        [FARO_UI_BUTTON] = {WC_BUTTONW, BS_PUSHBUTTON | WS_TABSTOP, 0},
        [FARO_UI_FIELD] = {WC_EDITW, ES_AUTOHSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE},
        [FARO_UI_CHECKBOX] = {WC_BUTTONW, BS_AUTOCHECKBOX | WS_TABSTOP, 0},
        [FARO_UI_SCROLL] = {L"FaroScroll", WS_CLIPCHILDREN | WS_VSCROLL, WS_EX_CONTROLPARENT},
        [FARO_UI_AREA] = {WC_EDITW, ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_VSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE},
        [FARO_UI_SELECT] = {WC_COMBOBOXW, CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, 0},
        [FARO_UI_SLIDER] = {TRACKBAR_CLASSW, TBS_HORZ | TBS_NOTICKS | WS_TABSTOP, 0},
        [FARO_UI_PROGRESS] = {PROGRESS_CLASSW, 0, 0},
        [FARO_UI_IMAGE] = {L"FaroPicture", 0, 0},
    };
    Space *space = space_of(id);
    HWND in = parent == 0 ? space->hwnd : control_of(parent)->hwnd;
    Thing *t = get_memory(sizeof(Thing));
    t->id = id;
    t->kind = kind;
    t->in = space;
    t->hwnd = CreateWindowExW(
        by_kind[kind].more, by_kind[kind].name, L"", WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | by_kind[kind].style, 0, 0, 0, 0, in, NULL, GetModuleHandleW(NULL), NULL);
    if (t->hwnd == NULL) {
        faro_trap("ui", "Windows cannot make another control", __FILE__, (uint32_t)__LINE__);
    }
    (void)SetWindowLongPtrW(t->hwnd, GWLP_USERDATA, (LONG_PTR)t);
    set_font(t);
    if (kind == FARO_UI_FIELD || kind == FARO_UI_AREA) {
        (void)SendMessageW(t->hwnd, EM_SETLIMITTEXT, 0x7FFFFFFE, 0);
        (void)SetWindowSubclass(t->hwnd, edit_proc, 1, 0);
    } else if (kind == FARO_UI_PROGRESS) {
        (void)SendMessageW(t->hwnd, PBM_SETRANGE32, 0, 1000);
    }
    faro_ui_table_add(&table, id, kind, t);
}

/* The name of a control for those who hear the screen. */
static void set_label(Thing *t, FaroStr text) {
    free(t->label);
    t->label = get_memory(text.len + 1);
    t->label_len = text.len;
    if (text.len > 0) {
        memcpy(t->label, text.data, text.len);
    }
    if (names == NULL && FAILED(CoCreateInstance(&CLSID_AccPropServices, NULL, CLSCTX_INPROC_SERVER, &IID_IAccPropServices, (void **)&names))) {
        names = NULL;
        return;
    }
    wchar_t *s = wide(text, PLAIN);
    (void)IAccPropServices_SetHwndPropStr(names, t->hwnd, (DWORD)OBJID_CLIENT, CHILDID_SELF, PROPID_ACC_NAME, s);
    if (t->kind == FARO_UI_IMAGE) {
        VARIANT role = {.vt = VT_I4, .lVal = ROLE_SYSTEM_GRAPHIC};
        (void)IAccPropServices_SetHwndProp(names, t->hwnd, (DWORD)OBJID_CLIENT, CHILDID_SELF, PROPID_ACC_ROLE, role);
    }
    NotifyWinEvent(EVENT_OBJECT_NAMECHANGE, t->hwnd, OBJID_CLIENT, CHILDID_SELF);
    free(s);
}

void faro_ui_set_text(int64_t id, int64_t prop, FaroStr text) {
    Thing *t = control_of(id);
    if (prop == FARO_UI_P_LABEL) {
        set_label(t, text);
        return;
    }
    if (prop == FARO_UI_P_ITEMS) {
        FaroStr rest = faro_str_static(text.data, text.len);
        (void)SendMessageW(t->hwnd, CB_RESETCONTENT, 0, 0);
        while (rest.len > 0) {
            wchar_t *one = wide(faro_ui_cut(&rest, '\n'), PLAIN);
            (void)SendMessageW(t->hwnd, CB_ADDSTRING, 0, (LPARAM)one);
            free(one);
        }
        return;
    }
    wchar_t *s = wide(text, way_of(t->kind));
    if (t->kind == FARO_UI_IMAGE) {
        load_picture(t, s);
    } else if (t->kind == FARO_UI_FIELD || t->kind == FARO_UI_AREA) {
        t->is_behind = t->is_composing;
        if (!t->is_composing) {
            is_writing = true;
            (void)SetWindowTextW(t->hwnd, s);
            is_writing = false;
            WPARAM end = wcslen(s);
            (void)SendMessageW(t->hwnd, EM_SETSEL, end, (LPARAM)end);
        }
    } else {
        (void)SetWindowTextW(t->hwnd, s);
    }
    free(s);
}

static void set_progress(Thing *t, int64_t part) {
    LONG_PTR style = GetWindowLongPtrW(t->hwnd, GWL_STYLE);
    bool is_moving = (style & PBS_MARQUEE) != 0;
    if (is_moving != (part < 0)) {
        /* A bar that knows no number moves by itself. */
        (void)SetWindowLongPtrW(t->hwnd, GWL_STYLE, style ^ PBS_MARQUEE);
        (void)SendMessageW(t->hwnd, PBM_SETMARQUEE, part < 0, 0);
    }
    if (part >= 0) {
        (void)SendMessageW(t->hwnd, PBM_SETPOS, (WPARAM)part, 0);
    }
}

void faro_ui_set_num(int64_t id, int64_t prop, int64_t value) {
    Thing *t = control_of(id);
    /* shortcut: a slider here has numbers of 32 bits. */
    LPARAM small = value > INT32_MAX ? INT32_MAX : value < INT32_MIN ? INT32_MIN : (LPARAM)value;
    if (prop == FARO_UI_P_FOCUS) {
        if (GetFocus() == t->hwnd) {
            t->in->left = NULL;
            (void)SetFocus(t->in->hwnd);
        }
    } else if (prop == FARO_UI_P_CONTENT) {
        t->content = value;
        scroll_to(t, t->top, true);
    } else if (prop == FARO_UI_P_ENABLED) {
        if (value == 0 && GetFocus() == t->hwnd) {
            /* A control that is off would keep all keys to itself. */
            t->in->left = NULL;
            (void)SetFocus(t->in->hwnd);
        }
        (void)EnableWindow(t->hwnd, value != 0);
    } else if (prop == FARO_UI_P_CHECKED) {
        (void)SendMessageW(t->hwnd, BM_SETCHECK, value != 0 ? BST_CHECKED : BST_UNCHECKED, 0);
    } else if (prop == FARO_UI_P_VALUE && t->kind == FARO_UI_SELECT) {
        (void)SendMessageW(t->hwnd, CB_SETCURSEL, value < 0 ? (WPARAM)-1 : (WPARAM)value, 0);
    } else if (prop == FARO_UI_P_VALUE && t->kind == FARO_UI_PROGRESS) {
        t->value = value;
        set_progress(t, value);
    } else if (prop == FARO_UI_P_VALUE || prop == FARO_UI_P_LOW || prop == FARO_UI_P_HIGH) {
        UINT what = prop == FARO_UI_P_VALUE ? TBM_SETPOS : prop == FARO_UI_P_LOW ? TBM_SETRANGEMIN : TBM_SETRANGEMAX;
        (void)SendMessageW(t->hwnd, what, TRUE, small);
        t->value = (int32_t)SendMessageW(t->hwnd, TBM_GETPOS, 0, 0);
    } else if (prop == FARO_UI_P_STYLE) {
        t->style = value > 0 && value < 4 ? value : 0;
        set_font(t);
    } else if (prop == FARO_UI_P_TONE) {
        t->tone = value;
        if (t->kind == FARO_UI_BUTTON) {
            /* shortcut: Windows has no look for a dangerous button; draw it here when one is needed. */
            (void)SendMessageW(t->hwnd, BM_SETSTYLE, value == 2 ? BS_DEFPUSHBUTTON : BS_PUSHBUTTON, TRUE);
        }
        (void)InvalidateRect(t->hwnd, NULL, TRUE);
    }
}

/* In pixels, as is_wrapped says in lines of at most `most`. */
static SIZE text_size(const Thing *t, const wchar_t *s, int most, bool is_wrapped) {
    HDC dc = GetDC(window);
    HGDIOBJ before = SelectObject(dc, t->in->fonts[t->style]);
    RECT r = {0, 0, most, 0};
    UINT how = DT_CALCRECT | DT_NOPREFIX | (is_wrapped ? DT_WORDBREAK | DT_EDITCONTROL : 0);
    (void)DrawTextW(dc, s[0] == 0 ? L" " : s, -1, &r, how);
    (void)SelectObject(dc, before);
    (void)ReleaseDC(window, dc);
    return (SIZE){s[0] == 0 ? 0 : r.right, r.bottom};
}

/* The size of the longest option and the arrow. */
static int64_t measure_select(Thing *t) {
    int widest = 0;
    int n = (int)SendMessageW(t->hwnd, CB_GETCOUNT, 0, 0);
    for (int i = 0; i < n; i++) {
        LRESULT len = SendMessageW(t->hwnd, CB_GETLBTEXTLEN, (WPARAM)i, 0);
        wchar_t *s = get_memory(((size_t)(len < 0 ? 0 : len) + 1) * sizeof(wchar_t));
        if (len > 0) {
            (void)SendMessageW(t->hwnd, CB_GETLBTEXT, (WPARAM)i, (LPARAM)s);
        }
        int w = text_size(t, s, 0, false).cx;
        widest = w > widest ? w : widest;
        free(s);
    }
    int arrow = GetSystemMetricsForDpi(SM_CXVSCROLL, (UINT)t->in->dpi);
    int high = (int)SendMessageW(t->hwnd, CB_GETITEMHEIGHT, (WPARAM)-1, 0);
    return pack(from_px(t->in, widest + arrow + px(t->in, 12)), from_px(t->in, high + px(t->in, 6)));
}

int64_t faro_ui_measure(int64_t id, int64_t max_width) {
    Thing *t = control_of(id);
    if (t->kind == FARO_UI_SCROLL) {
        return pack(from_px(t->in, GetSystemMetricsForDpi(SM_CXVSCROLL, (UINT)t->in->dpi)), 0);
    }
    if (t->kind == FARO_UI_AREA) {
        return pack(200, 88);
    }
    if (t->kind == FARO_UI_SLIDER) {
        return pack(120, 28);
    }
    if (t->kind == FARO_UI_PROGRESS) {
        return pack(120, 16);
    }
    if (t->kind == FARO_UI_SELECT) {
        return measure_select(t);
    }
    if (t->kind == FARO_UI_IMAGE) {
        int64_t w = 0;
        int64_t h = 0;
        picture_size(t, &w, &h);
        return w > max_width ? pack(max_width, h * max_width / w) : pack(w, h);
    }
    if (t->kind == FARO_UI_FIELD) {
        return pack(160, from_px(t->in, text_size(t, L"", 0, false).cy) + 8);
    }
    wchar_t *s = words_of(t->hwnd);
    if (t->kind != FARO_UI_TEXT) {
        /* One `&` shows for two. */
        FaroStr shown = narrow(s, KEYS);
        free(s);
        s = wide(shown, PLAIN);
        faro_str_drop(shown);
    }
    SIZE size = text_size(t, s, 0, false);
    int64_t w = from_px(t->in, size.cx);
    int64_t h = from_px(t->in, size.cy);
    if (t->kind == FARO_UI_BUTTON) {
        w += 24;
        h += 10;
    } else if (t->kind == FARO_UI_CHECKBOX) {
        w += from_px(t->in, GetSystemMetricsForDpi(SM_CXMENUCHECK, (UINT)t->in->dpi)) + 6;
        h += 4;
    } else if (w > max_width) {
        w = max_width < 1 ? 1 : max_width;
        h = from_px(t->in, text_size(t, s, px(t->in, w), true).cy);
    }
    free(s);
    return pack(w, h);
}

void faro_ui_place(int64_t id, int64_t x, int64_t y, int64_t w, int64_t h) {
    Thing *t = control_of(id);
    t->frame = (Frame){x, y, w, h};
    place(t);
}

void faro_ui_remove(int64_t id) {
    FaroUiSlot *slot = faro_ui_slot(&table, id);
    Thing *t = control_of(id);
    HWND hwnd = t->hwnd;
    t->in->left = t->in->left == hwnd ? NULL : t->in->left;
    faro_ui_table_remove(&table, slot);
    free_thing(t);
    if (hwnd == speaking) {
        (void)ShowWindow(hwnd, SW_HIDE);
        (void)PostMessageW(window, M_DROP, 0, (LPARAM)hwnd);
    } else {
        (void)DestroyWindow(hwnd);
    }
}

void faro_ui_spawn(FaroUiHandler handler, void *env) {
    faro_ui_tasks_spawn(&tasks, handler, env);
}

/* ---- For tests. */

void faro_ui_poke(int64_t id, int64_t event, FaroStr text, int64_t num) {
    if (event == FARO_UI_E_RESIZED) {
        /* A window that nobody sees has no size of its own. */
        main_space.size_told = num;
        tell(0, FARO_UI_E_RESIZED, faro_str_static("", 0), num);
        return;
    }
    if (event == FARO_UI_E_CLOSED) {
        (void)SendMessageW(space_of(id)->hwnd, WM_CLOSE, 0, 0);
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
        HMENU bar = GetMenu(window);
        UINT state = bar == NULL ? (UINT)-1 : GetMenuState(bar, (UINT)(FIRST_ITEM + num), MF_BYCOMMAND);
        if (state != (UINT)-1 && (state & (MF_GRAYED | MF_SEPARATOR)) == 0) {
            (void)SendMessageW(window, WM_COMMAND, (WPARAM)(FIRST_ITEM + num), 0);
        }
        return;
    }
    if (event == FARO_UI_E_WAIT) {
        int64_t end = faro_clock_monotonic_ns() + num * 1000000;
        for (int64_t rest = num * 1000000; rest > 0; rest = end - faro_clock_monotonic_ns()) {
            if (faro_loop_turn(rest)) {
                tell(0, FARO_UI_E_AGAIN, faro_str_static("", 0), 0);
            }
        }
        return;
    }
    Thing *t = control_of(id);
    if (event == FARO_UI_E_SCROLLED) {
        scroll_to(t, px(t->in, num), false);
        return;
    }
    if (!IsWindowEnabled(t->hwnd)) {
        return;
    }
    if (event == FARO_UI_E_PICKED && t->kind == FARO_UI_SELECT) {
        (void)SendMessageW(t->hwnd, CB_SETCURSEL, (WPARAM)num, 0);
        hear(t, CBN_SELCHANGE);
    } else if (event == FARO_UI_E_PICKED) {
        (void)SendMessageW(t->hwnd, TBM_SETPOS, TRUE, (LPARAM)num);
        hear_slider(t);
    } else if (event == FARO_UI_E_TEXT) {
        wchar_t *s = wide(text, way_of(t->kind));
        (void)SendMessageW(t->hwnd, EM_SETSEL, 0, -1);
        (void)SendMessageW(t->hwnd, EM_REPLACESEL, TRUE, (LPARAM)s);
        free(s);
    } else if (event == FARO_UI_E_SUBMITTED) {
        tell(id, FARO_UI_E_SUBMITTED, faro_str_static("", 0), 0);
    } else if (t->kind == FARO_UI_CHECKBOX) {
        bool is_on = SendMessageW(t->hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED;
        (void)SendMessageW(t->hwnd, BM_SETCHECK, is_on ? BST_UNCHECKED : BST_CHECKED, 0);
        hear(t, BN_CLICKED);
    } else if (t->kind == FARO_UI_BUTTON) {
        hear(t, BN_CLICKED);
    }
}

FaroStr faro_ui_text_of(int64_t id, int64_t prop) {
    if (id == 0) {
        return waiting == NULL ? faro_str_static("", 0) : faro_str_dup(waiting->title);
    }
    Thing *t = control_of(id);
    if (prop == FARO_UI_P_LABEL) {
        return t->label == NULL ? faro_str_static("", 0) : faro_str_from_bytes(t->label, t->label_len);
    }
    if (t->kind == FARO_UI_SCROLL || t->kind == FARO_UI_SLIDER || t->kind == FARO_UI_PROGRESS || t->kind == FARO_UI_IMAGE) {
        return faro_str_static("", 0);
    }
    /* The words of a select are those of its chosen option. */
    return text_in(t);
}

int64_t faro_ui_num_of(int64_t id, int64_t prop) {
    if (id == 0) {
        return tasks.scope != NULL && !faro_task_scope_is_cancelled(tasks.scope);
    }
    Thing *t = control_of(id);
    if (prop == FARO_UI_P_ENABLED) {
        return IsWindowEnabled(t->hwnd) != 0;
    }
    if (prop == FARO_UI_P_VALUE) {
        return t->kind == FARO_UI_SELECT ? (int32_t)SendMessageW(t->hwnd, CB_GETCURSEL, 0, 0) : t->value;
    }
    if (prop == FARO_UI_P_CHECKED) {
        return SendMessageW(t->hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED;
    }
    return prop == FARO_UI_P_CONTENT ? t->content : 0;
}

int64_t faro_ui_count(void) {
    return (int64_t)table.live;
}
