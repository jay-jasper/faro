/* What faro_rt.c needs from Windows. MinGW-w64 has threads, clocks and a C library; what is missing or
 * does not know UTF-8 is here under the names of POSIX, so that faro_rt.c goes one way on all systems.
 * Only faro_rt.c includes this. */
#ifndef FARO_RT_WINDOWS_H
#define FARO_RT_WINDOWS_H

#if defined(__GNUC__) && !defined(__clang__)
/* Some versions of GCC take the block of the thread, which GetCurrentFiber reads, for an empty array. */
#pragma GCC diagnostic ignored "-Warray-bounds"
#endif

/* Windows 10; what a compiler takes by itself can be older. */
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <mswsock.h>
#include <windows.h>

#include <bcrypt.h>
#include <direct.h>
#include <dirent.h>
#include <fcntl.h>
#include <io.h>
#include <process.h>
#include <pthread.h>
#include <sched.h>
#include <shellapi.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

/* ---- Texts. Windows has UTF-16; memory from here is freed with free(). */

static wchar_t *faro_win_wide(const char *s) {
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, NULL, 0);
    wchar_t *w = n > 0 ? (wchar_t *)malloc((size_t)n * sizeof(wchar_t)) : NULL;
    if (w == NULL) {
        errno = n > 0 ? ENOMEM : EINVAL;
        return NULL;
    }
    (void)MultiByteToWideChar(CP_UTF8, 0, s, -1, w, n);
    return w;
}

/* Paths of Faro have `/`, which Windows takes as well. */
static char *faro_win_utf8(const wchar_t *w, bool is_path) {
    int n = WideCharToMultiByte(CP_UTF8, 0, w, -1, NULL, 0, NULL, NULL);
    char *s = n > 0 ? (char *)malloc((size_t)n) : NULL;
    if (s == NULL) {
        errno = ENOMEM;
        return NULL;
    }
    (void)WideCharToMultiByte(CP_UTF8, 0, w, -1, s, n, NULL, NULL);
    for (char *c = s; is_path && *c != '\0'; c += 1) {
        *c = *c == '\\' ? '/' : *c;
    }
    return s;
}

static int faro_win_errno(DWORD err) {
    switch (err) {
        case ERROR_FILE_NOT_FOUND:
        case ERROR_PATH_NOT_FOUND:
        case ERROR_INVALID_DRIVE:
        case ERROR_BAD_NETPATH:
            return ENOENT;
        case ERROR_ACCESS_DENIED:
        case ERROR_SHARING_VIOLATION:
        case ERROR_LOCK_VIOLATION:
        case ERROR_PRIVILEGE_NOT_HELD:
            return EACCES;
        case ERROR_ALREADY_EXISTS:
        case ERROR_FILE_EXISTS:
            return EEXIST;
        case ERROR_INVALID_NAME:
        case ERROR_INVALID_PARAMETER:
            return EINVAL;
        default:
            return EIO;
    }
}

/* ---- Files. */

static FILE *faro_win_fopen(const char *path, const char *mode) {
    if (path[0] == '\0') {
        errno = ENOENT; /* as on other systems */
        return NULL;
    }
    wchar_t *w = faro_win_wide(path);
    FILE *f = w == NULL ? NULL : _wfopen(w, mode[0] == 'r' ? L"rb" : L"wb");
    int err = errno;
    free(w);
    errno = err;
    return f;
}

static int faro_win_open(const char *path, int flags, int mode) {
    (void)mode;
    wchar_t *w = faro_win_wide(path);
    int fd = w == NULL ? -1 : _wopen(w, flags | _O_BINARY | _O_NOINHERIT, _S_IREAD | _S_IWRITE);
    int err = errno;
    free(w);
    errno = err;
    return fd;
}

static ssize_t faro_win_write(int fd, const void *data, size_t len) {
    return _write(fd, data, len > 0x40000000u ? 0x40000000u : (unsigned)len);
}

static int faro_win_rename(const char *from, const char *to) {
    wchar_t *a = faro_win_wide(from);
    wchar_t *b = a == NULL ? NULL : faro_win_wide(to);
    bool is_ok = false;
    if (b != NULL) {
        is_ok = MoveFileExW(a, b, MOVEFILE_REPLACE_EXISTING) != 0;
        errno = is_ok ? 0 : faro_win_errno(GetLastError());
    }
    int err = errno;
    free(a);
    free(b);
    errno = err;
    return is_ok ? 0 : -1;
}

struct faro_win_stat {
    int64_t st_size;
    int st_mode;
    struct timespec st_mtim;
};

/* Windows counts steps of 100 ns since 1601. */
#define FARO_WIN_1970 116444736000000000LL

static int64_t faro_win_steps(FILETIME t) {
    return (int64_t)(((uint64_t)t.dwHighDateTime << 32) | t.dwLowDateTime);
}

static int faro_win_stat(const char *path, struct faro_win_stat *st) {
    wchar_t *w = faro_win_wide(path);
    if (w == NULL) {
        return -1;
    }
    WIN32_FILE_ATTRIBUTE_DATA info;
    bool is_ok = GetFileAttributesExW(w, GetFileExInfoStandard, &info) != 0;
    int err = is_ok ? 0 : faro_win_errno(GetLastError());
    free(w);
    if (!is_ok) {
        errno = err;
        return -1;
    }
    st->st_size = (int64_t)(((uint64_t)info.nFileSizeHigh << 32) | info.nFileSizeLow);
    /* Everybody may read, and write if the file is not marked. */
    st->st_mode = (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0u ? _S_IFDIR | 0777 : _S_IFREG | 0666;
    if ((info.dwFileAttributes & FILE_ATTRIBUTE_READONLY) != 0u) {
        st->st_mode &= ~0222;
    }
    int64_t steps = faro_win_steps(info.ftLastWriteTime) - FARO_WIN_1970;
    st->st_mtim.tv_sec = steps / 10000000;
    st->st_mtim.tv_nsec = (long)(steps % 10000000) * 100;
    return 0;
}

static int faro_win_chmod(const char *path, int mode) {
    wchar_t *w = faro_win_wide(path);
    int rc = w == NULL ? -1 : _wchmod(w, (mode & 0222) != 0 ? _S_IREAD | _S_IWRITE : _S_IREAD);
    int err = errno;
    free(w);
    errno = err;
    return rc;
}

/* Moves the place in the file too, which nobody here goes on from. */
static ssize_t faro_win_pread(int fd, void *data, size_t len, int64_t from) {
    if (_lseeki64(fd, from, SEEK_SET) < 0) {
        return -1;
    }
    return _read(fd, data, len > 0x40000000u ? 0x40000000u : (unsigned)len);
}

static int64_t faro_win_utc_offset_s(int64_t unix_ms) {
    FILETIME utc;
    FILETIME here;
    SYSTEMTIME a;
    SYSTEMTIME b;
    int64_t steps = unix_ms * 10000 + FARO_WIN_1970;
    utc.dwLowDateTime = (DWORD)((uint64_t)steps & 0xFFFFFFFFu);
    utc.dwHighDateTime = (DWORD)((uint64_t)steps >> 32);
    if (!FileTimeToSystemTime(&utc, &a) || !SystemTimeToTzSpecificLocalTimeEx(NULL, &a, &b) || !SystemTimeToFileTime(&b, &here)) {
        return 0;
    }
    /* A SYSTEMTIME has no more than milliseconds. */
    return (faro_win_steps(here) / 10000 - steps / 10000) / 1000;
}

static int faro_win_mkdir(const char *path) {
    /* A drive is there or cannot be made. */
    if (path[0] != '\0' && path[1] == ':' && path[2] == '\0') {
        errno = EEXIST;
        return -1;
    }
    wchar_t *w = faro_win_wide(path);
    int rc = w == NULL ? -1 : _wmkdir(w);
    int err = errno;
    free(w);
    errno = err;
    return rc;
}

static int faro_win_unlink(const char *path) {
    wchar_t *w = faro_win_wide(path);
    int rc = w == NULL ? -1 : _wunlink(w);
    if (rc != 0 && w != NULL && errno == EACCES) {
        /* Elsewhere a file that nobody may write can go; git makes many of them. */
        DWORD attributes = GetFileAttributesW(w);
        if (attributes != INVALID_FILE_ATTRIBUTES && (attributes & FILE_ATTRIBUTE_READONLY) != 0u && SetFileAttributesW(w, FILE_ATTRIBUTE_NORMAL)) {
            rc = _wunlink(w);
        } else {
            errno = EACCES;
        }
    }
    int err = errno;
    free(w);
    errno = err;
    return rc;
}

static int faro_win_rmdir(const char *path) {
    wchar_t *w = faro_win_wide(path);
    int rc = w == NULL ? -1 : _wrmdir(w);
    int err = errno;
    free(w);
    errno = err;
    return rc;
}

static char *faro_win_getcwd(char *buf, size_t cap) {
    wchar_t *w = _wgetcwd(NULL, 0);
    char *s = w == NULL ? NULL : faro_win_utf8(w, true);
    free(w);
    if (s == NULL) {
        return NULL;
    }
    bool has_room = strlen(s) < cap;
    if (has_room) {
        memcpy(buf, s, strlen(s) + 1u);
    }
    free(s);
    errno = has_room ? 0 : ERANGE;
    return has_room ? buf : NULL;
}

/* A name has up to 255 units of UTF-16. */
struct faro_win_entry {
    char d_name[1024];
};

typedef struct FaroWinDir {
    _WDIR *dir;
    struct faro_win_entry entry;
} FaroWinDir;

static FaroWinDir *faro_win_opendir(const char *path) {
    wchar_t *w = faro_win_wide(path);
    _WDIR *dir = w == NULL ? NULL : _wopendir(w);
    int err = errno;
    free(w);
    FaroWinDir *d = dir == NULL ? NULL : (FaroWinDir *)malloc(sizeof(FaroWinDir));
    if (d == NULL) {
        if (dir != NULL) {
            (void)_wclosedir(dir);
            err = ENOMEM;
        }
        errno = err;
        return NULL;
    }
    d->dir = dir;
    return d;
}

static struct faro_win_entry *faro_win_readdir(FaroWinDir *d) {
    struct _wdirent *e = _wreaddir(d->dir);
    if (e == NULL || WideCharToMultiByte(CP_UTF8, 0, e->d_name, -1, d->entry.d_name, (int)sizeof(d->entry.d_name), NULL, NULL) == 0) {
        return NULL;
    }
    return &d->entry;
}

static void faro_win_closedir(FaroWinDir *d) {
    (void)_wclosedir(d->dir);
    free(d);
}

#undef fopen
#undef open
#undef stat
#undef opendir
#undef readdir
#undef closedir
#define fopen faro_win_fopen
#define open faro_win_open
#define write faro_win_write
#define rename faro_win_rename
#define stat faro_win_stat
#define mkdir(PATH, MODE) faro_win_mkdir(PATH)
#define unlink faro_win_unlink
#define chmod faro_win_chmod
#define pread faro_win_pread
#define rmdir faro_win_rmdir
#define getcwd faro_win_getcwd
#define DIR FaroWinDir
#define dirent faro_win_entry
#define opendir faro_win_opendir
#define readdir faro_win_readdir
#define closedir faro_win_closedir

/* ---- The environment and the start of a program. */

/* To be freed. */
static char *faro_win_getenv(const char *key) {
    wchar_t *w = faro_win_wide(key);
    const wchar_t *val = w == NULL ? NULL : _wgetenv(w);
    char *s = val == NULL ? NULL : faro_win_utf8(val, false);
    free(w);
    return s;
}

/* To be freed. */
static char *faro_win_temp_dir(void) {
    wchar_t w[MAX_PATH + 2];
    DWORD n = GetTempPathW(MAX_PATH + 1, w);
    char *s = n == 0u || n > MAX_PATH + 1 ? NULL : faro_win_utf8(w, true);
    size_t len = s == NULL ? 0u : strlen(s);
    if (len > 3u && s[len - 1u] == '/') {
        s[len - 1u] = '\0';
    }
    return s;
}

static UINT faro_win_old_output;
static UINT faro_win_old_input;

static void faro_win_leave(void) {
    (void)SetConsoleOutputCP(faro_win_old_output);
    (void)SetConsoleCP(faro_win_old_input);
}

static LONG CALLBACK faro_win_on_fault(EXCEPTION_POINTERS *e) {
    if (e->ExceptionRecord->ExceptionCode == EXCEPTION_STACK_OVERFLOW) {
        static const char text[] = "faro trap [stack]: the stack is full; calls go too deep\n";
        (void)_write(2, text, (unsigned)sizeof(text) - 1u);
        (void)TerminateProcess(GetCurrentProcess(), 101u);
    }
    return EXCEPTION_CONTINUE_SEARCH;
}

/* Room for faro_win_on_fault when the stack of this thread or fiber is full. */
static void faro_win_keep_stack(void) {
    ULONG size = 32u * 1024u;
    (void)SetThreadStackGuarantee(&size);
}

/* The arguments in UTF-8, and bytes and UTF-8 on the terminal. They stay until the program ends. */
static void faro_win_start(int *argc, char ***argv) {
    int n = 0;
    wchar_t **wide = CommandLineToArgvW(GetCommandLineW(), &n);
    char **args = wide == NULL ? NULL : (char **)calloc((size_t)n + 1u, sizeof(char *));
    for (int i = 0; args != NULL && i < n; i += 1) {
        args[i] = faro_win_utf8(wide[i], false);
    }
    if (args != NULL && n > 0) {
        /* Programs look for files beside them, so the first one is the whole path. */
        static wchar_t self[32768];
        DWORD len = GetModuleFileNameW(NULL, self, 32768u);
        if (len > 0u && len < 32768u) {
            free(args[0]);
            args[0] = faro_win_utf8(self, true);
        }
        *argc = n;
        *argv = args;
    }
    (void)LocalFree(wide);
    (void)_setmode(0, _O_BINARY);
    (void)_setmode(1, _O_BINARY);
    (void)_setmode(2, _O_BINARY);
    faro_win_old_output = GetConsoleOutputCP();
    faro_win_old_input = GetConsoleCP();
    if (faro_win_old_output != 0u) {
        (void)SetConsoleOutputCP(CP_UTF8);
        (void)SetConsoleCP(CP_UTF8);
        (void)atexit(faro_win_leave);
    }
    (void)AddVectoredExceptionHandler(1u, faro_win_on_fault);
    faro_win_keep_stack();
}

static bool faro_win_random(uint8_t *dst, size_t len) {
    while (len > 0u) {
        ULONG n = len > 0x40000000u ? 0x40000000u : (ULONG)len;
        if (BCryptGenRandom(NULL, dst, n, BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) {
            return false;
        }
        dst += n;
        len -= n;
    }
    return true;
}

/* ---- Processes. */

/* One line with all arguments, which CommandLineToArgvW and the C library of the other program take
 * apart again. */
static wchar_t *faro_win_command(char *const *argv) {
    size_t cap = 1u;
    for (size_t i = 0u; argv[i] != NULL; i += 1u) {
        cap += strlen(argv[i]) * 2u + 3u;
    }
    char *line = (char *)malloc(cap);
    if (line == NULL) {
        errno = ENOMEM;
        return NULL;
    }
    size_t at = 0u;
    for (size_t i = 0u; argv[i] != NULL; i += 1u) {
        if (i > 0u) {
            line[at++] = ' ';
        }
        bool has_quotes = argv[i][0] == '\0' || strpbrk(argv[i], " \t\n\v\"") != NULL;
        if (has_quotes) {
            line[at++] = '"';
        }
        size_t slashes = 0u;
        for (const char *c = argv[i]; *c != '\0'; c += 1) {
            if (*c == '"') {
                /* Backslashes count only before a quote. */
                for (; slashes > 0u; slashes -= 1u) {
                    line[at++] = '\\';
                }
                line[at++] = '\\';
            }
            slashes = *c == '\\' ? slashes + 1u : 0u;
            line[at++] = *c;
        }
        if (has_quotes) {
            for (; slashes > 0u; slashes -= 1u) {
                line[at++] = '\\';
            }
            line[at++] = '"';
        }
    }
    line[at] = '\0';
    wchar_t *w = faro_win_wide(line);
    free(line);
    return w;
}

static bool faro_win_is_file(const wchar_t *path) {
    DWORD a = GetFileAttributesW(path);
    return a != INVALID_FILE_ATTRIBUTES && (a & FILE_ATTRIBUTE_DIRECTORY) == 0u;
}

/* The program that `name` means: a path, or a name in PATH; `.exe` need not be there. */
static wchar_t *faro_win_find(const char *name) {
    wchar_t *w = faro_win_wide(name);
    size_t cap = 32768u;
    wchar_t *found = w == NULL ? NULL : (wchar_t *)malloc(cap * sizeof(wchar_t));
    bool is_there = false;
    if (found != NULL && wcslen(w) + 5u < cap) {
        if (strpbrk(name, "/\\:") != NULL) {
            wcscpy(found, w);
            wcscat(found, L".exe");
            is_there = faro_win_is_file(found);
            if (!is_there) {
                wcscpy(found, w);
                is_there = faro_win_is_file(found);
            }
        } else {
            const wchar_t *path = _wgetenv(L"PATH");
            DWORD n = SearchPathW(path == NULL ? L"" : path, w, L".exe", (DWORD)cap, found, NULL);
            is_there = n > 0u && n < cap;
        }
    }
    free(w);
    if (!is_there) {
        free(found);
        errno = ENOENT;
        return NULL;
    }
    /* The command line of a batch file goes through cmd.exe, which has no safe way to quote. */
    size_t len = wcslen(found);
    if (len >= 4u && (_wcsicmp(found + len - 4u, L".bat") == 0 || _wcsicmp(found + len - 4u, L".cmd") == 0)) {
        free(found);
        errno = EINVAL;
        return NULL;
    }
    for (wchar_t *c = found; *c != L'\0'; c += 1) {
        *c = *c == L'/' ? L'\\' : *c;
    }
    return found;
}

/* Starts a program. Where `io` has no handle for its input, output or errors, it gets the ones of this
 * program. It gets no other handle. NULL and errno if it did not start. */
static HANDLE faro_win_spawn(char *const *argv, const HANDLE io[3]) {
    static const DWORD std_ids[3] = { STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE };
    wchar_t *program = faro_win_find(argv[0]);
    wchar_t *line = program == NULL ? NULL : faro_win_command(argv);
    if (line == NULL) {
        int err = errno;
        free(program);
        errno = err;
        return NULL;
    }
    HANDLE given[3] = { NULL, NULL, NULL };
    DWORD n = 0u;
    STARTUPINFOEXW si;
    memset(&si, 0, sizeof(si));
    si.StartupInfo.cb = (DWORD)sizeof(si);
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    HANDLE *std_at[3] = { &si.StartupInfo.hStdInput, &si.StartupInfo.hStdOutput, &si.StartupInfo.hStdError };
    for (int i = 0; i < 3; i += 1) {
        HANDLE own = io[i] != NULL ? io[i] : GetStdHandle(std_ids[i]);
        HANDLE copy = NULL;
        if (own != NULL && own != INVALID_HANDLE_VALUE &&
            DuplicateHandle(GetCurrentProcess(), own, GetCurrentProcess(), &copy, 0u, TRUE, DUPLICATE_SAME_ACCESS) != 0) {
            given[n] = copy;
            n += 1u;
            *std_at[i] = copy;
        }
    }
    SIZE_T size = 0u;
    (void)InitializeProcThreadAttributeList(NULL, 1u, 0u, &size);
    si.lpAttributeList = (LPPROC_THREAD_ATTRIBUTE_LIST)malloc(size);
    PROCESS_INFORMATION pi;
    memset(&pi, 0, sizeof(pi));
    int err = ENOMEM;
    if (si.lpAttributeList != NULL && InitializeProcThreadAttributeList(si.lpAttributeList, 1u, 0u, &size) != 0) {
        bool has_list = n == 0u || UpdateProcThreadAttribute(si.lpAttributeList, 0u, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, given, n * sizeof(HANDLE), NULL, NULL) != 0;
        bool is_ok = has_list && CreateProcessW(program, line, NULL, NULL, n > 0u, EXTENDED_STARTUPINFO_PRESENT, NULL, NULL, &si.StartupInfo, &pi) != 0;
        err = is_ok ? 0 : faro_win_errno(GetLastError());
        DeleteProcThreadAttributeList(si.lpAttributeList);
    }
    free(si.lpAttributeList);
    for (DWORD i = 0u; i < n; i += 1u) {
        (void)CloseHandle(given[i]);
    }
    free(program);
    free(line);
    if (pi.hThread != NULL) {
        (void)CloseHandle(pi.hThread);
    }
    errno = err;
    return pi.hProcess;
}

/* Waits for a program, and gives its exit code. */
static int32_t faro_win_wait(HANDLE process) {
    DWORD code = 0u;
    (void)WaitForSingleObject(process, INFINITE);
    if (GetExitCodeProcess(process, &code) == 0) {
        code = (DWORD)-1;
    }
    (void)CloseHandle(process);
    return (int32_t)code;
}

/* Ctrl-C is for the program that runs, as in a shell. */
static BOOL CALLBACK faro_win_ignore(DWORD event) {
    return event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT;
}

/* One end of a program: its thread reads what comes, or writes what is there. */
typedef struct FaroWinPipe {
    HANDLE end;
    char *data;
    size_t len;
    size_t cap;
    bool has_room;
} FaroWinPipe;

static void *faro_win_read_all(void *raw) {
    FaroWinPipe *p = (FaroWinPipe *)raw;
    p->has_room = true;
    for (;;) {
        if (p->cap - p->len < 4096u) {
            size_t cap = p->cap == 0u ? 16384u : p->cap * 2u;
            char *more = (char *)realloc(p->data, cap);
            if (more == NULL) {
                p->has_room = false;
                break;
            }
            p->data = more;
            p->cap = cap;
        }
        DWORD n = 0u;
        size_t room = p->cap - p->len;
        if (ReadFile(p->end, p->data + p->len, room > 0x40000000u ? 0x40000000u : (DWORD)room, &n, NULL) == 0 || n == 0u) {
            break;
        }
        p->len += n;
    }
    (void)CloseHandle(p->end);
    return NULL;
}

static void *faro_win_write_all(void *raw) {
    FaroWinPipe *p = (FaroWinPipe *)raw;
    size_t at = 0u;
    while (at < p->len) {
        DWORD n = 0u;
        size_t rest = p->len - at;
        if (WriteFile(p->end, p->data + at, rest > 0x40000000u ? 0x40000000u : (DWORD)rest, &n, NULL) == 0) {
            break; /* It does not read any more. */
        }
        at += n;
    }
    (void)CloseHandle(p->end);
    return NULL;
}

/* ---- The network. A socket is a small number here too, and never blocks: faro_net_wait does that.
 * Errors are in errno. */

static int faro_win_net_fail(void) {
    int err = WSAGetLastError();
    switch (err) {
        case WSAEWOULDBLOCK: errno = EAGAIN; break;
        case WSAEINTR: errno = EINTR; break;
        case WSAEACCES: errno = EACCES; break;
        case WSAEINVAL: errno = EINVAL; break;
        case WSAENOTSOCK:
        case WSAEBADF: errno = EBADF; break;
        case WSAEADDRINUSE: errno = EADDRINUSE; break;
        case WSAEADDRNOTAVAIL: errno = EADDRNOTAVAIL; break;
        case WSAECONNREFUSED: errno = ECONNREFUSED; break;
        case WSAECONNRESET: errno = ECONNRESET; break;
        case WSAECONNABORTED: errno = ECONNABORTED; break;
        case WSAETIMEDOUT: errno = ETIMEDOUT; break;
        case WSAENOTCONN: errno = ENOTCONN; break;
        case WSAESHUTDOWN: errno = EPIPE; break;
        case WSAEMFILE: errno = EMFILE; break;
        default: errno = EIO; break;
    }
    return -1;
}

static pthread_once_t faro_win_net_once = PTHREAD_ONCE_INIT;

static void faro_win_net_begin(void) {
    WSADATA data;
    (void)WSAStartup(MAKEWORD(2, 2), &data);
}

static int faro_win_new_socket(SOCKET s) {
    if (s == INVALID_SOCKET) {
        return faro_win_net_fail();
    }
    u_long yes = 1u;
    (void)ioctlsocket(s, (long)FIONBIO, &yes);
    return (int)s;
}

static int faro_win_socket(int family, int type, int protocol) {
    (void)pthread_once(&faro_win_net_once, faro_win_net_begin);
    return faro_win_new_socket(socket(family, type, protocol));
}

static int faro_win_getaddrinfo(const char *host, const char *port, const struct addrinfo *hints, struct addrinfo **res) {
    (void)pthread_once(&faro_win_net_once, faro_win_net_begin);
    return getaddrinfo(host, port, hints, res);
}

static int faro_win_accept(int fd) {
    return faro_win_new_socket(accept((SOCKET)fd, NULL, NULL));
}

static int faro_win_bind(int fd, const struct sockaddr *addr, socklen_t len) {
    return bind((SOCKET)fd, addr, len) == 0 ? 0 : faro_win_net_fail();
}

static int faro_win_listen(int fd, int backlog) {
    return listen((SOCKET)fd, backlog) == 0 ? 0 : faro_win_net_fail();
}

static int faro_win_connect(int fd, const struct sockaddr *addr, size_t len) {
    if (connect((SOCKET)fd, addr, (int)len) == 0) {
        return 0;
    }
    (void)faro_win_net_fail();
    errno = errno == EAGAIN ? EINPROGRESS : errno;
    return -1;
}

static ssize_t faro_win_send(int fd, const char *data, size_t len) {
    int n = send((SOCKET)fd, data, len > 0x40000000u ? 0x40000000 : (int)len, 0);
    return n >= 0 ? n : faro_win_net_fail();
}

static ssize_t faro_win_recv(int fd, char *data, size_t len) {
    int n = recv((SOCKET)fd, data, len > 0x40000000u ? 0x40000000 : (int)len, 0);
    if (n < 0 && WSAGetLastError() == WSAESHUTDOWN) {
        /* The end, as on other systems. */
        return 0;
    }
    return n >= 0 ? n : faro_win_net_fail();
}

/* The error of a connection that was made in the background. */
static int faro_win_getsockopt(int fd, int level, int name, void *value, socklen_t *len) {
    if (getsockopt((SOCKET)fd, level, name, (char *)value, len) != 0) {
        return faro_win_net_fail();
    }
    if (name == SO_ERROR && *(int *)value != 0) {
        WSASetLastError(*(int *)value);
        (void)faro_win_net_fail();
        *(int *)value = errno;
    }
    return 0;
}

static int faro_win_setsockopt(int fd, int level, int name, const void *value, socklen_t len) {
    return setsockopt((SOCKET)fd, level, name, (const char *)value, len) == 0 ? 0 : faro_win_net_fail();
}

/* Whether this program said that it reads no more from it, which WSAPoll does not tell. */
static bool faro_win_is_deaf(int fd) {
    char c;
    return recv((SOCKET)fd, &c, 1, MSG_PEEK) < 0 && WSAGetLastError() == WSAESHUTDOWN;
}

/* ---- Waiting for many sockets. The driver below Winsock tells a completion port once when a socket is
 * ready, as epoll does with EPOLLONESHOT. Its interface has no header; libuv, mio and wepoll use it so. */

typedef struct {
    LARGE_INTEGER timeout;
    ULONG count;
    ULONG exclusive;
    HANDLE socket;
    ULONG events;
    LONG status;
} FaroAfdInfo;

typedef struct FaroAfdWait {
    /* First, since the port gives back its address. The status and the length are what the kernel writes. */
    struct {
        union {
            LONG status;
            void *pointer;
        } u;
        ULONG_PTR length;
    } io;
    FaroAfdInfo info;
    HANDLE device;
    /* Negative if the answer is for nobody any more. */
    int fd;
    struct FaroAfdWait *next;
} FaroAfdWait;

enum {
    FARO_AFD_READ = 0x0001 | 0x0008 | 0x0010 | 0x0020 | 0x0080, /* receive, disconnect, abort, close, accept */
    FARO_AFD_WRITE = 0x0004 | 0x0010 | 0x0020 | 0x0100,         /* send, abort, close, connect failed */
    /* A device goes through all of its waits to cancel one, so there are several. */
    FARO_AFD_DEVICES = 32
};

typedef struct {
    USHORT len;
    USHORT max;
    const wchar_t *text;
} FaroNtText;

typedef struct {
    ULONG len;
    HANDLE root;
    const FaroNtText *name;
    ULONG attributes;
    void *security;
    void *quality;
} FaroNtObject;

typedef LONG(NTAPI *FaroNtCreateFile)(HANDLE *, ULONG, const FaroNtObject *, void *, void *, ULONG, ULONG, ULONG, ULONG, void *, ULONG);
typedef LONG(NTAPI *FaroNtControl)(HANDLE, HANDLE, void *, void *, void *, ULONG, void *, ULONG, void *, ULONG);
typedef LONG(NTAPI *FaroNtCancel)(HANDLE, void *, void *);

static FaroNtCreateFile faro_nt_create;
static FaroNtControl faro_nt_control;
static FaroNtCancel faro_nt_cancel;
static pthread_once_t faro_nt_once = PTHREAD_ONCE_INIT;

static void faro_nt_find(void) {
    HMODULE nt = GetModuleHandleW(L"ntdll.dll");
    FARPROC p[3] = { NULL, NULL, NULL };
    if (nt != NULL) {
        p[0] = GetProcAddress(nt, "NtCreateFile");
        p[1] = GetProcAddress(nt, "NtDeviceIoControlFile");
        p[2] = GetProcAddress(nt, "NtCancelIoFileEx");
    }
    memcpy(&faro_nt_create, &p[0], sizeof(p[0]));
    memcpy(&faro_nt_control, &p[1], sizeof(p[1]));
    memcpy(&faro_nt_cancel, &p[2], sizeof(p[2]));
}

/* A way to the driver whose answers come to `port`, or NULL. */
static HANDLE faro_afd_open(HANDLE port) {
    static const wchar_t path[] = L"\\Device\\Afd\\Faro";
    FaroNtText name = { (USHORT)(sizeof(path) - sizeof(wchar_t)), (USHORT)sizeof(path), path };
    FaroNtObject object = { (ULONG)sizeof(FaroNtObject), NULL, &name, 0, NULL, NULL };
    FaroAfdWait none;
    HANDLE device = NULL;
    (void)pthread_once(&faro_nt_once, faro_nt_find);
    if (faro_nt_create == NULL || faro_nt_control == NULL || faro_nt_cancel == NULL ||
        faro_nt_create(&device, SYNCHRONIZE, &object, &none.io, NULL, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, 1 /* open */, 0, NULL, 0) != 0) {
        return NULL;
    }
    if (CreateIoCompletionPort(device, port, 0, 0) == NULL) {
        (void)CloseHandle(device);
        return NULL;
    }
    return device;
}

/* False if the driver takes no such wait. Otherwise the port gives `w` back once, also after faro_afd_cancel.
 * Of several waits for one socket the driver answers the first only, whatever that asked for. An exclusive
 * one ends the one before it, also that of another port, which then comes back with a count of 0. */
static bool faro_afd_wait(FaroAfdWait *w, int fd, ULONG events) {
    SOCKET base = (SOCKET)fd;
    DWORD got = 0;
    if (WSAIoctl((SOCKET)fd, SIO_BASE_HANDLE, NULL, 0, &base, sizeof(base), &got, NULL, NULL) != 0) {
        base = (SOCKET)fd;
    }
    w->info.timeout.QuadPart = INT64_MAX;
    w->info.count = 1;
    w->info.exclusive = 1;
    w->info.socket = (HANDLE)base;
    w->info.events = events;
    w->info.status = 0;
    w->io.u.status = 0x103; /* pending */
    LONG status = faro_nt_control(w->device, NULL, NULL, w, &w->io, 0x00012024 /* poll */, &w->info, sizeof(w->info), &w->info, sizeof(w->info));
    return status == 0 || status == 0x103;
}

static void faro_afd_cancel(FaroAfdWait *w) {
    FaroAfdWait done;
    w->fd = -1;
    if (*(volatile LONG *)&w->io.u.status == 0x103) {
        (void)faro_nt_cancel(w->device, &w->io, &done.io);
    }
}

#define socket faro_win_socket
#define getaddrinfo faro_win_getaddrinfo
#define accept(FD, ADDR, LEN) faro_win_accept(FD)
#define bind faro_win_bind
#define listen faro_win_listen
#define connect faro_win_connect
#define send(FD, DATA, LEN, FLAGS) faro_win_send(FD, DATA, LEN)
#define recv(FD, DATA, LEN, FLAGS) faro_win_recv(FD, DATA, LEN)
#define getsockopt faro_win_getsockopt
#define setsockopt faro_win_setsockopt
#define poll WSAPoll
#define SHUT_RD SD_RECEIVE
#define SHUT_WR SD_SEND

#endif
