/* Fuzzing led by coverage: inputs that reach new code are kept and changed further.
 *
 * Compiled twice. With FUZZ_GEN it is the program under test (the runtime and the C code that
 * `faroc emit-c` made), which clang instruments; without, the engine. See `fuzz-cover-%` in the Makefile.
 *
 * The program has `pub fn fuzz_name(i64) -> String`, which is empty after the last target,
 * `pub fn fuzz_seed(i64, i64) -> String`, empty after the last seed of a target, and
 * `pub fn fuzz_one(i64, str, i32)`. For targets whose name starts with "net_", the i32 is a socket whose
 * peer has sent the input and nothing more. A trap, a crash, memory that is left over and too much time
 * are findings. */
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE
#else
#define _GNU_SOURCE
#endif

#ifdef FUZZ_GEN

#include "faro_rt.c"

void fuzz_saw(const char *a, size_t a_len, const char *b, size_t b_len);
static bool fuzz_str_eq(FaroStr a, FaroStr b) {
    bool is_same = faro_str_eq(a, b);
    if (!is_same) {
        fuzz_saw(a.data, a.len, b.data, b.len);
    }
    return is_same;
}
#define faro_str_eq fuzz_str_eq
#define main faro_main
#include FUZZ_GEN
#undef main

static size_t fuzz_take(FaroStr s, char *out, size_t max) {
    size_t n = s.len < max ? s.len : max;
    memcpy(out, s.data, n);
    faro_str_drop(s);
    return n;
}
void fuzz_start(int argc, char **argv) { faro_rt_set_args(argc, argv); }
size_t fuzz_name(int64_t target, char *out, size_t max) { return fuzz_take(faro_fn_fuzz_name(target), out, max); }
size_t fuzz_seed(int64_t target, int64_t k, char *out, size_t max) { return fuzz_take(faro_fn_fuzz_seed(target, k), out, max); }
/* Returns what is still allocated. */
int64_t fuzz_one(int64_t target, const char *data, size_t len, int fd) {
    (void)faro_fn_fuzz_one(target, (FaroStr){ .data = data, .len = len, .is_heap = false }, fd);
    return faro_rt_live_allocs();
}

#else

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

void fuzz_start(int argc, char **argv);
size_t fuzz_name(int64_t target, char *out, size_t max);
size_t fuzz_seed(int64_t target, int64_t k, char *out, size_t max);
int64_t fuzz_one(int64_t target, const char *data, size_t len, int fd);

enum { MAX_LEN = 4096, MAX_WORKERS = 64, MAX_CORPUS = 1 << 16, MAX_SEEN = 64, WORD = 32, MAX_KINDS = 8, CPU_SECONDS = 5, WALL_SECONDS = 60 };
#define ARENA ((size_t)MAX_CORPUS * 1024)

typedef struct { _Atomic size_t at; size_t len; } Entry;
typedef struct { _Atomic int64_t since; _Atomic uint64_t runs; size_t len; char data[MAX_LEN]; } Slot;
typedef struct {
    _Atomic size_t count;
    _Atomic size_t used;
    _Atomic size_t features;
    _Atomic bool stop;
    /* The inputs from outside, which run as they are first, and the next of them. */
    size_t given;
    _Atomic size_t next;
    Entry entries[MAX_CORPUS];
    Slot slots[MAX_WORKERS];
} Shared;
static Shared *g;
static char *arena;
/* For each counter, the ranges of counts that were seen. */
static _Atomic unsigned char *seen;
static unsigned char *cov;
static size_t cov_len;

void __sanitizer_cov_8bit_counters_init(char *start, char *stop);
void __sanitizer_cov_8bit_counters_init(char *start, char *stop) {
    cov = (unsigned char *)start;
    cov_len = (size_t)(stop - start);
}
void __sanitizer_cov_pcs_init(const uintptr_t *start, const uintptr_t *stop);
void __sanitizer_cov_pcs_init(const uintptr_t *start, const uintptr_t *stop) { (void)start; (void)stop; }

static uint64_t rng = 1;
static uint64_t next_random(void) {
    rng ^= rng << 13;
    rng ^= rng >> 7;
    rng ^= rng << 17;
    return rng;
}
static size_t below(size_t n) { return n == 0 ? 0 : (size_t)(next_random() % n); }

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

/* Texts that the program compared without success, to be put into inputs. */
typedef struct { size_t a_len, b_len; char a[WORD], b[WORD]; } Pair;
static Pair pairs[MAX_SEEN];
static size_t pair_count;
void fuzz_saw(const char *a, size_t a_len, const char *b, size_t b_len);
void fuzz_saw(const char *a, size_t a_len, const char *b, size_t b_len) {
    if (a_len > WORD || b_len > WORD || a_len + b_len == 0) { return; }
    Pair *p = &pairs[pair_count < MAX_SEEN ? pair_count : (size_t)(next_random() % MAX_SEEN)];
    pair_count += pair_count < MAX_SEEN;
    p->a_len = a_len;
    p->b_len = b_len;
    if (a_len > 0) { memcpy(p->a, a, a_len); }
    if (b_len > 0) { memcpy(p->b, b, b_len); }
}

static void keep(const char *data, size_t len) {
    size_t at = atomic_fetch_add(&g->used, len + 1);
    if (at + len + 1 > ARENA) { return; }
    size_t i = atomic_fetch_add(&g->count, 1);
    if (i >= MAX_CORPUS) { atomic_store(&g->count, MAX_CORPUS); return; }
    memcpy(arena + at, data, len);
    g->entries[i].len = len;
    /* 0 means that the entry is not finished yet. */
    atomic_store(&g->entries[i].at, at + 1);
}
static size_t pick(const char **data) {
    size_t n = atomic_load(&g->count);
    n = n > MAX_CORPUS ? MAX_CORPUS : n;
    if (n == 0) { return 0; }
    /* Half of the time one of the latest. */
    size_t i = below(2) == 0 && n > 16 ? n - 1 - below(n / 8 + 1) : below(n);
    size_t at = atomic_load(&g->entries[i].at);
    if (at == 0) { return 0; }
    *data = arena + at - 1;
    return g->entries[i].len;
}

static size_t put_in(char *buf, size_t len, size_t at, size_t cut, const char *data, size_t n) {
    if (cut > len - at) { cut = len - at; }
    if (len - cut + n > MAX_LEN) { return len; }
    memmove(buf + at + n, buf + at + cut, len - at - cut);
    if (n > 0) { memcpy(buf + at, data, n); }
    return len - cut + n;
}
static size_t find(const char *buf, size_t len, const char *word, size_t n) {
    size_t from = below(len + 1);
    for (size_t k = 0; n > 0 && n <= len && k <= len; k++) {
        size_t at = (from + k) % (len + 1);
        if (at + n <= len && memcmp(buf + at, word, n) == 0) { return at; }
    }
    return SIZE_MAX;
}

static size_t mutate(char *buf, size_t len) {
    static const char odd[] = "\0\1\n\r\t \"'\\/:,;.-+=_&%#[]{}()<>|0129azAZ\x7f\x80\xbf\xc3\xe2\xed\xf0\xff";
    size_t times = 1 + below(below(3) == 0 ? 8 : 3);
    for (size_t t = 0; t < times; t++) {
        size_t at = below(len + 1);
        char tmp[MAX_LEN];
        const char *other = NULL;
        switch (below(12)) {
        case 0:
            if (at < len) { buf[at] = (char)(buf[at] ^ (1 << below(8))); }
            break;
        case 1:
            if (at < len) { buf[at] = odd[below(sizeof(odd) - 1)]; }
            break;
        case 2:
            if (at < len) { buf[at] = (char)next_random(); }
            break;
        case 3:
            if (at < len) { buf[at] = (char)(buf[at] + (char)below(9) - 4); }
            break;
        case 4:
            len = put_in(buf, len, at, 0, &odd[below(sizeof(odd) - 1)], 1);
            break;
        case 5:
            len = put_in(buf, len, at, 1 + below(below(4) == 0 ? 64 : 4), NULL, 0);
            break;
        case 6: { /* A part once more, sometimes many times: nesting and long lists. */
            size_t n = below(len - at + 1);
            n = n > 64 ? 1 + below(64) : n;
            memcpy(tmp, buf + at, n);
            size_t again = below(8) == 0 ? below(200) : 1;
            for (size_t k = 0; k < again; k++) { len = put_in(buf, len, at, 0, tmp, n); }
            break;
        }
        case 7:
        case 8: { /* A part of another input. */
            size_t n = pick(&other);
            if (n == 0) { break; }
            size_t from = below(n);
            size_t part = 1 + below(n - from);
            len = put_in(buf, len, at, below(2) == 0 ? part : 0, other + from, part);
            break;
        }
        default: {
            if (pair_count == 0) { break; }
            const Pair *p = &pairs[below(pair_count)];
            bool is_a = below(2) == 0;
            const char *want = is_a ? p->a : p->b;
            const char *have = is_a ? p->b : p->a;
            size_t want_len = is_a ? p->a_len : p->b_len;
            size_t have_len = is_a ? p->b_len : p->a_len;
            size_t hit = find(buf, len, have, have_len);
            if (hit != SIZE_MAX) { len = put_in(buf, len, hit, have_len, want, want_len); }
            else if (below(4) == 0) { len = put_in(buf, len, at, 0, want, want_len); }
            break;
        }
        }
    }
    return len;
}

/* Runs one input in this process. True if it reached something new. */
static bool run(int64_t target, bool is_net, Slot *slot) {
    char *data = malloc(slot->len + (slot->len == 0)); /* of the exact size, for AddressSanitizer */
    if (data == NULL) { exit(3); }
    memcpy(data, slot->data, slot->len);
    /* The time is that of the processor: other programs do not count. */
    struct itimerval limit = { .it_value = { .tv_sec = CPU_SECONDS } };
    setitimer(ITIMER_VIRTUAL, &limit, NULL);
    atomic_store(&slot->since, (int64_t)now());
    int64_t left[3];
    memset(cov, 0, cov_len);
    for (int i = 0; i < 3; i++) {
        int fds[2] = { -1, -1 };
        if (is_net) {
            int room = 1 << 20;
            if (socketpair(AF_UNIX, SOCK_STREAM, 0, fds) != 0) { perror("socketpair"); exit(3); }
            setsockopt(fds[0], SOL_SOCKET, SO_SNDBUF, &room, sizeof(room));
            setsockopt(fds[1], SOL_SOCKET, SO_SNDBUF, &room, sizeof(room));
            if (write(fds[1], data, slot->len) != (ssize_t)slot->len) { perror("write"); exit(3); }
            shutdown(fds[1], SHUT_WR);
        }
        left[i] = fuzz_one(target, data, slot->len, fds[0]);
        if (is_net) { close(fds[1]); }
        /* What stays after the first time may be a cache; a leak grows each time. */
        if (i > 0 && left[i] <= left[i - 1]) { break; }
        if (i == 0 && left[0] == 0) { break; }
        if (i == 2) { fprintf(stderr, "leak: %lld more blocks each time\n", (long long)(left[2] - left[1])); _exit(102); }
    }
    atomic_store(&slot->since, 0);
    atomic_fetch_add(&slot->runs, 1);
    free(data);
    bool is_new = false;
    for (size_t i = 0; i < cov_len; i++) {
        if (i % 8 == 0 && i + 8 <= cov_len) {
            uint64_t word;
            memcpy(&word, cov + i, 8);
            if (word == 0) { i += 7; continue; }
        }
        unsigned c = cov[i];
        if (c == 0) { continue; }
        unsigned bit = c < 4 ? c - 1 : c < 8 ? 3 : c < 16 ? 4 : c < 32 ? 5 : c < 128 ? 6 : 7;
        if ((atomic_load_explicit(&seen[i], memory_order_relaxed) & (1u << bit)) == 0 &&
            (atomic_fetch_or(&seen[i], (unsigned char)(1u << bit)) & (1u << bit)) == 0) {
            is_new = true;
            atomic_fetch_add(&g->features, 1);
        }
    }
    return is_new;
}

typedef struct { int64_t target; bool is_net; Slot *slot; uint64_t seed; const char *log; } Job;
static void *work(void *arg) {
    const int64_t target = ((Job *)arg)->target;
    const bool is_net = ((Job *)arg)->is_net;
    Slot *slot = ((Job *)arg)->slot;
    const uint64_t seed = ((Job *)arg)->seed;
    const char *log = ((Job *)arg)->log;
    int fd = open(log, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0 || dup2(fd, 2) < 0 || dup2(open("/dev/null", O_WRONLY), 1) < 0) { _exit(3); }
    rng = seed * 0x9E3779B97F4A7C15u + 1;
    while (!atomic_load(&g->stop)) {
        const char *from = NULL;
        size_t i = atomic_load(&g->next) < g->given ? atomic_fetch_add(&g->next, 1) : SIZE_MAX;
        bool is_given = i < g->given;
        size_t n = is_given ? g->entries[i].len : pick(&from);
        if (is_given) { from = arena + atomic_load(&g->entries[i].at) - 1; }
        if (n > 0) { memcpy(slot->data, from, n); }
        slot->len = is_given ? n : mutate(slot->data, n);
        if (run(target, is_net, slot) && !is_given) { keep(slot->data, slot->len); }
    }
    _exit(0);
}

/* AddressSanitizer makes stack frames many times larger than they are in a build for use. */
static void on_big_stack(void *(*fn)(void *), void *arg) {
    pthread_attr_t attr;
    pthread_t thread;
    if (pthread_attr_init(&attr) != 0 || pthread_attr_setstacksize(&attr, (size_t)1 << 30) != 0 || pthread_create(&thread, &attr, fn, arg) != 0) { perror("thread"); _exit(3); }
    pthread_join(thread, NULL);
}
static pid_t start(Job job) {
    pid_t pid = fork();
    if (pid == 0) { on_big_stack(work, &job); }
    return pid;
}

/* The line that says what went wrong, so that each problem is reported once. */
static void what_happened(const char *log, int st, char *out, size_t max) {
    out[0] = 0;
    FILE *f = fopen(log, "r");
    char line[1024];
    while (f != NULL && fgets(line, sizeof(line), f) != NULL) {
        if (strstr(line, "faro trap") != NULL || strstr(line, "leak:") != NULL || strstr(line, "runtime error:") != NULL || strstr(line, "SUMMARY:") != NULL) {
            line[strcspn(line, "\n")] = 0;
            snprintf(out, max, "%s", line);
            if (strstr(line, "SUMMARY:") == NULL) { break; }
        }
    }
    if (f != NULL) { fclose(f); }
    if (out[0] == 0) {
        if (WIFSIGNALED(st) && WTERMSIG(st) == SIGVTALRM) { snprintf(out, max, "took more than %d s", CPU_SECONDS); }
        else if (WIFSIGNALED(st)) { snprintf(out, max, "signal %d", WTERMSIG(st)); }
        else { snprintf(out, max, "exit code %d", WEXITSTATUS(st)); }
    }
}

static int fuzz(int64_t target, const char *name, double seconds, int workers, uint64_t seed, const char *dir, char **files, int file_count) {
    memset(g, 0, sizeof(*g));
    memset((void *)seen, 0, cov_len);
    bool is_net = strncmp(name, "net_", 4) == 0;
    static char buf[MAX_LEN];
    size_t n;
    for (int64_t k = 0; (n = fuzz_seed(target, k, buf, MAX_LEN)) > 0; k++) { keep(buf, n); }
    for (int k = 0; k < file_count; k++) {
        FILE *f = fopen(files[k], "rb");
        if (f == NULL) { perror(files[k]); exit(2); }
        keep(buf, fread(buf, 1, MAX_LEN, f));
        fclose(f);
    }
    g->given = atomic_load(&g->count);
    char logs[MAX_WORKERS][512];
    pid_t pids[MAX_WORKERS];
    for (int i = 0; i < workers; i++) {
        snprintf(logs[i], sizeof(logs[i]), "%s/%s.%d.log", dir, name, i);
        pids[i] = start((Job){ target, is_net, &g->slots[i], seed + (uint64_t)i, logs[i] });
        if (pids[i] < 0) { perror("fork"); exit(3); }
    }
    char kinds[MAX_KINDS][1024];
    int kind_count = 0;
    int alive = workers;
    uint64_t again = seed + 1000;
    double end = now() + seconds;
    while (alive > 0) {
        if (now() >= end || kind_count == MAX_KINDS) { atomic_store(&g->stop, true); }
        for (int i = 0; i < workers; i++) {
            int64_t since = atomic_load(&g->slots[i].since);
            if (pids[i] > 0 && since != 0 && now() - (double)since > WALL_SECONDS) { kill(pids[i], SIGVTALRM); }
            int st = 0;
            if (pids[i] <= 0 || waitpid(pids[i], &st, WNOHANG) != pids[i]) { continue; }
            pids[i] = 0;
            alive--;
            if (WIFEXITED(st) && WEXITSTATUS(st) == 0) { continue; }
            char what[1024];
            what_happened(logs[i], st, what, sizeof(what));
            bool is_known = false;
            for (int k = 0; k < kind_count; k++) { is_known = is_known || strcmp(kinds[k], what) == 0; }
            if (!is_known && kind_count < MAX_KINDS) {
                snprintf(kinds[kind_count], sizeof(kinds[0]), "%s", what);
                char path[600];
                snprintf(path, sizeof(path), "%s/%s.%d.input", dir, name, kind_count);
                kind_count++;
                FILE *f = fopen(path, "wb");
                if (f == NULL || fwrite(g->slots[i].data, 1, g->slots[i].len, f) != g->slots[i].len || fclose(f) != 0) { perror(path); }
                printf("%s: %s\n    %s\n", name, what, path);
                fflush(stdout);
            }
            if (!atomic_load(&g->stop)) {
                atomic_store(&g->slots[i].since, 0);
                again++;
                pids[i] = start((Job){ target, is_net, &g->slots[i], again, logs[i] });
                alive += pids[i] > 0;
            }
        }
        struct timespec nap = { .tv_nsec = 20000000 };
        nanosleep(&nap, NULL);
    }
    uint64_t runs = 0;
    for (int i = 0; i < workers; i++) { runs += atomic_load(&g->slots[i].runs); unlink(logs[i]); }
    printf("%s: %llu runs, %zu inputs, %zu features, %d findings\n", name, (unsigned long long)runs, (size_t)atomic_load(&g->count), (size_t)atomic_load(&g->features), kind_count);
    fflush(stdout);
    return kind_count;
}

static void *run_once(void *arg) {
    const Job *job = arg;
    (void)run(job->target, job->is_net, job->slot);
    return NULL;
}

/* Runs the input of slot 0 in a process of its own. True if it goes wrong in the way of `want`, or in any if that is empty. */
static bool goes_wrong(int64_t target, bool is_net, const char *log, char *want, size_t max) {
    pid_t pid = fork();
    if (pid == 0) {
        int fd = open(log, O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (fd < 0 || dup2(fd, 2) < 0 || dup2(fd, 1) < 0) { _exit(3); }
        on_big_stack(run_once, &(Job){ target, is_net, &g->slots[0], 0, NULL });
        _exit(0);
    }
    int st = 0;
    if (pid < 0 || waitpid(pid, &st, 0) != pid || (WIFEXITED(st) && WEXITSTATUS(st) == 0)) { return false; }
    char what[1024];
    what_happened(log, st, what, sizeof(what));
    if (want[0] == 0) { snprintf(want, max, "%s", what); }
    return strcmp(want, what) == 0;
}

/* Leaves out what the problem does not need, in parts that get smaller. */
static void shrink(int64_t target, bool is_net, const char *path, const char *dir) {
    char log[600];
    char out[600];
    char want[1024] = "";
    char have[MAX_LEN];
    snprintf(log, sizeof(log), "%s/shrink.log", dir);
    snprintf(out, sizeof(out), "%s.small", path);
    Slot *slot = &g->slots[0];
    if (!goes_wrong(target, is_net, log, want, sizeof(want))) { printf("%s: nothing goes wrong\n", path); return; }
    for (size_t part = slot->len / 2; part > 0; part /= 2) {
        for (size_t at = 0; at < slot->len;) {
            size_t len = slot->len;
            memcpy(have, slot->data, len);
            slot->len = put_in(slot->data, len, at, part, NULL, 0);
            if (!goes_wrong(target, is_net, log, want, sizeof(want))) {
                memcpy(slot->data, have, len);
                slot->len = len;
                at += part;
            }
        }
    }
    unlink(log);
    FILE *f = fopen(out, "wb");
    if (f == NULL || fwrite(slot->data, 1, slot->len, f) != slot->len || fclose(f) != 0) { perror(out); return; }
    printf("%s\n    %s: %zu bytes\n", want, out, slot->len);
}

static void *shared(size_t n) {
    void *p = mmap(NULL, n, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
    if (p == MAP_FAILED) { perror("mmap"); exit(3); }
    return p;
}

int main(int argc, char **argv) {
    double seconds = 3;
    long workers = sysconf(_SC_NPROCESSORS_ONLN);
    uint64_t seed = (uint64_t)time(NULL);
    const char *only = NULL;
    const char *dir = "build/fuzz";
    bool is_shrink = false;
    int c;
    while ((c = getopt(argc, argv, "mt:j:s:o:n:")) != -1) {
        if (c == 'm') { is_shrink = true; }
        else if (c == 't') { seconds = atof(optarg); }
        else if (c == 'j') { workers = atol(optarg); }
        else if (c == 's') { seed = strtoull(optarg, NULL, 10); }
        else if (c == 'o') { dir = optarg; }
        else if (c == 'n') { only = optarg; }
        else {
            fprintf(stderr, "usage: %s [-t seconds for each target] [-j workers] [-s seed] [-o directory] [-n target] [seed files]\n"
                            "With -t 0, runs the files once each; with -m, makes them smaller while the same goes wrong.\n", argv[0]);
            return 2;
        }
    }
    workers = workers < 1 ? 1 : workers > MAX_WORKERS ? MAX_WORKERS : workers;
    signal(SIGPIPE, SIG_IGN);
    fuzz_start(argc, argv);
    (void)mkdir(dir, 0755);
    g = shared(sizeof(Shared));
    arena = shared(ARENA);
    seen = shared(cov_len + 1);
    printf("seed %llu, %ld workers, %zu counters\n", (unsigned long long)seed, workers, cov_len);
    fflush(stdout);
    int bad = 0;
    int ran = 0;
    for (int64_t i = 0;; i++) {
        char name[64];
        size_t n = fuzz_name(i, name, sizeof(name) - 1);
        if (n == 0) { break; }
        name[n] = 0;
        if (only != NULL && strcmp(only, name) != 0) { continue; }
        ran++;
        if (seconds > 0 && !is_shrink) {
            bad += fuzz(i, name, seconds, (int)workers, seed, dir, argv + optind, argc - optind);
            continue;
        }
        for (int k = optind; k < argc; k++) {
            FILE *f = fopen(argv[k], "rb");
            if (f == NULL) { perror(argv[k]); return 2; }
            g->slots[0].len = fread(g->slots[0].data, 1, MAX_LEN, f);
            fclose(f);
            if (is_shrink) { shrink(i, strncmp(name, "net_", 4) == 0, argv[k], dir); continue; }
            on_big_stack(run_once, &(Job){ i, strncmp(name, "net_", 4) == 0, &g->slots[0], 0, NULL });
            printf("%s: %s: ok\n", name, argv[k]);
        }
    }
    if (ran == 0) { fprintf(stderr, "no such target\n"); return 2; }
    return bad == 0 ? 0 : 1;
}

#endif
