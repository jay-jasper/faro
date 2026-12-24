#ifndef FARO_VERIFY_H
#define FARO_VERIFY_H

/* What `faroc test --verify` compiles into the program that it runs: a source of random inputs, and a
 * driver that runs each function with a contract on them, first as it is and then with one change
 * after the other. A contract or a test that traps has caught the change. The driver writes one line
 * for each result, with tabs between the parts:
 *   F  function  inputs            it passed
 *   X  function  inputs            it failed; the next line says why
 *   N  function                    no input met what it requires
 *   C  input  kind  message  file  line  the change whose place it is if there is no file
 *   M  change  0 nobody, 1 the contract, 2 a test caught it */

#include <pthread.h>
#include <setjmp.h>

#define FARO_VERIFY_CASES 100
#define FARO_VERIFY_TRIES 5000
#define FARO_VERIFY_STEPS 200000
#define FARO_VERIFY_TEST_STEPS 2000000
#define FARO_VERIFY_NOTE 2000u
#define FARO_VERIFY_FNS 4096

typedef struct FaroVerifyFn {
    FaroUnit (*run)(void); /* NULL when only the tests can catch its changes */
    int64_t first;
    int64_t count;
    bool has_input;
    const int64_t *ints;
    int64_t int_count;
    const char *const *texts;
    int64_t text_count;
} FaroVerifyFn;

static struct {
    jmp_buf env;
    const FaroVerifyFn *fn;
    int64_t target; /* the function that is being looked at */
    int64_t change; /* the change that is on, or 0 */
    int64_t wanted;
    int64_t site; /* the last one that was asked about */
    int64_t steps;
    int64_t limit;
    int64_t size;
    int64_t last;
    uint64_t seed;
    bool is_rising;
    bool has_entered;
    bool is_big; /* the input has a number that a loop does not count up to in time */
    const char *kind;
    const char *msg;
    const char *file;
    uint32_t line;
    size_t note_len;
    char note[FARO_VERIFY_NOTE + 8u];
    bool seen[FARO_VERIFY_FNS];
} faro_v;

static uint64_t faro_verify_next(void) {
    faro_v.seed ^= faro_v.seed << 13;
    faro_v.seed ^= faro_v.seed >> 7;
    faro_v.seed ^= faro_v.seed << 17;
    return faro_v.seed;
}

static int64_t faro_verify_below(int64_t n) {
    return n <= 0 ? 0 : (int64_t)((faro_verify_next() >> 8) % (uint64_t)n);
}

static void faro_verify_put(const char *s, size_t len) {
    for (size_t i = 0u; i < len; i += 1u) {
        unsigned char c = (unsigned char)s[i];
        if (faro_v.note_len >= FARO_VERIFY_NOTE) {
            memcpy(faro_v.note + FARO_VERIFY_NOTE, " ...", 5u);
            return;
        }
        faro_v.note[faro_v.note_len] = c < 0x20u ? ' ' : (char)c;
        faro_v.note_len += 1u;
    }
    faro_v.note[faro_v.note_len] = '\0';
}

static void faro_verify_put_text(const char *s, size_t len) {
    faro_verify_put("\"", 1u);
    for (size_t i = 0u; i < len; i += 1u) {
        const char *esc = s[i] == '\n' ? "\\n" : s[i] == '\t' ? "\\t" : s[i] == '\r' ? "\\r" : s[i] == '"' ? "\\\"" : s[i] == '\\' ? "\\\\" : NULL;
        if (esc != NULL) {
            faro_verify_put(esc, 2u);
        } else {
            faro_verify_put(s + i, 1u);
        }
    }
    faro_verify_put("\"", 1u);
}

/* ---- What the program calls */

bool faro_verify_on(int64_t change) {
    faro_v.site = change;
    return change == faro_v.change;
}

bool faro_verify_step(void) {
    faro_v.steps += 1;
    if (faro_v.steps > faro_v.limit) {
        faro_trap("steps", "it does not come to an end", "<faro>", 0u);
    }
    return true;
}

bool faro_verify_entered(int64_t fn) {
    if (fn < FARO_VERIFY_FNS) {
        faro_v.seen[fn] = true;
    }
    faro_v.has_entered = faro_v.has_entered || fn == faro_v.target;
    return true;
}

/* The input is made: from here on a trap counts. */
bool faro_verify_go(void) {
    faro_v.has_entered = false;
    faro_v.change = faro_v.wanted;
    return true;
}

bool faro_verify_note(FaroStr s) {
    faro_verify_put(s.data, s.len);
    return true;
}

int64_t faro_verify_pick(int64_t n) {
    return faro_verify_below(n);
}

int64_t faro_verify_len(int64_t depth) {
    return depth <= 0 ? 0 : faro_verify_below((faro_v.size < 8 ? faro_v.size : 8) + 1);
}

/* 64-bit numbers stay below 2^31, so that a sum of a few does not overflow; proofs look at the rest. */
int64_t faro_verify_int(int64_t bits, bool is_signed) {
    int64_t top = bits == 8 ? (is_signed ? 127 : 255) : bits == 16 ? (is_signed ? 32767 : 65535) : bits == 32 ? 32767 : INT32_MAX;
    int64_t low = is_signed ? (bits <= 16 ? -top - 1 : -top) : 0;
    int64_t span = faro_v.size < top ? faro_v.size : top;
    int64_t v = faro_verify_below(span + 1);
    int64_t how = faro_verify_below(16);
    if (faro_v.is_rising) {
        v = faro_v.last + faro_verify_below(4);
    } else if (how < 4 && faro_v.fn->int_count > 0) {
        v = faro_v.fn->ints[faro_verify_below(faro_v.fn->int_count)];
        v = v > low && v < top ? v + faro_verify_below(3) - 1 : v;
    } else if (how == 4) {
        v = top - faro_verify_below(2);
    } else if (how == 5) {
        v = low;
    } else if (is_signed && how < 11) {
        v = -v;
    }
    v = v < low ? low : v > top ? top : v;
    faro_v.last = v;
    faro_v.is_big = faro_v.is_big || v > 10000;
    char text[24];
    int len = snprintf(text, sizeof(text), "%lld", (long long)v);
    faro_verify_put(text, (size_t)len);
    return v;
}

bool faro_verify_bool(void) {
    bool v = faro_verify_below(2) == 1;
    faro_verify_put(v ? "true" : "false", v ? 4u : 5u);
    return v;
}

double faro_verify_float(void) {
    double v = (double)(faro_verify_below(faro_v.size * 8 + 1) - faro_v.size * 4) / 4.0;
    char text[40];
    int len = snprintf(text, sizeof(text), "%.2f", v);
    faro_verify_put(text, (size_t)len);
    return v;
}

/* Lives as long as the program. */
FaroStr faro_verify_text(void) {
    static const char letters[] = "ab01 ,:=\"-_x\n";
    int64_t how = faro_verify_below(3);
    const char *from = NULL;
    size_t len = 0u;
    if (how == 0 && faro_v.fn->text_count > 0) {
        from = faro_v.fn->texts[faro_verify_below(faro_v.fn->text_count)];
        len = strlen(from);
    }
    size_t more = from != NULL ? 0u : (size_t)faro_verify_len(1);
    char *s = (char *)malloc(len + more + 1u);
    if (s == NULL) {
        faro_trap("oom", "no memory for an input", "<faro>", 0u);
    }
    if (from != NULL) {
        memcpy(s, from, len);
    }
    for (size_t i = 0u; i < more; i += 1u) {
        s[len + i] = letters[faro_verify_below((int64_t)sizeof(letters) - 1)];
    }
    len += more;
    s[len] = '\0';
    faro_verify_put_text(s, len);
    return (FaroStr){ .data = s, .len = len, .is_heap = false };
}

/* ---- The driver */

static void faro_verify_trapped(const char *kind, const char *msg, const char *file, uint32_t line) {
    faro_v.kind = kind;
    faro_v.msg = msg;
    faro_v.file = file;
    faro_v.line = line;
    longjmp(faro_v.env, 1);
}

/* shortcut: what a run holds when it traps is never freed; a child process for each run would. */
static bool faro_verify_ends(FaroUnit (*run)(void)) {
    faro_v.steps = 0;
    if (setjmp(faro_v.env) != 0) {
        faro_v.change = 0;
        return false;
    }
    (void)run();
    faro_v.change = 0;
    return true;
}

static bool faro_verify_try(const FaroVerifyFn *fn, int64_t change, int64_t attempt) {
    faro_v.fn = fn;
    faro_v.wanted = change;
    faro_v.change = 0;
    faro_v.has_entered = false;
    faro_v.is_rising = attempt % 3 == 2;
    faro_v.last = 0;
    faro_v.is_big = false;
    faro_v.size = 1 + attempt % 200;
    faro_v.seed = ((uint64_t)attempt + 1u) * UINT64_C(0x9E3779B97F4A7C15);
    faro_v.note_len = 0u;
    faro_v.note[0] = '\0';
    (void)faro_verify_next();
    return faro_verify_ends(fn->run);
}

typedef struct FaroVerifyJob {
    const FaroVerifyFn *fns;
    int64_t fn_count;
    FaroUnit (*const *tests)(void);
    int64_t test_count;
} FaroVerifyJob;

static void faro_verify_fn(const FaroVerifyJob *job, int64_t at, const bool *reach, const int64_t *test_steps) {
    const FaroVerifyFn *fn = &job->fns[at];
    int64_t good[FARO_VERIFY_CASES];
    int64_t count = 0;
    int64_t most = 0;
    int64_t wanted = fn->has_input ? FARO_VERIFY_CASES : 1;
    faro_v.target = at;
    faro_v.limit = FARO_VERIFY_STEPS;
    for (int64_t i = 0; fn->run != NULL && i < FARO_VERIFY_TRIES && count < wanted; i += 1) {
        bool ended = faro_verify_try(fn, 0, i);
        if (ended) {
            good[count] = i;
            count += 1;
            most = faro_v.steps > most ? faro_v.steps : most;
        } else if (faro_v.has_entered && !(faro_v.is_big && (strcmp(faro_v.kind, "steps") == 0 || strcmp(faro_v.kind, "oom") == 0))) {
            printf("X\t%lld\t%lld\n", (long long)at, (long long)count + 1);
            printf("C\t%s\t%s\t%s\t%s\t%u\t%lld\n", faro_v.note, faro_v.kind, faro_v.msg, faro_v.file, (unsigned)faro_v.line, (long long)faro_v.site);
            return;
        }
    }
    printf("%s\t%lld\t%lld\n", fn->run != NULL && count == 0 ? "N" : "F", (long long)at, (long long)count);
    for (int64_t c = fn->first; c < fn->first + fn->count; c += 1) {
        int caught = 0;
        faro_v.limit = most * 10 + 1000;
        for (int64_t i = 0; i < count && caught == 0; i += 1) {
            caught = faro_verify_try(fn, c, good[i]) ? 0 : 1;
        }
        for (int64_t t = 0; t < job->test_count && caught == 0; t += 1) {
            if (reach[t * job->fn_count + at]) {
                faro_v.limit = test_steps[t] * 10 + 1000;
                faro_v.change = c;
                caught = faro_verify_ends(job->tests[t]) ? 0 : 2;
            }
        }
        printf("M\t%lld\t%d\n", (long long)c, caught);
    }
}

static void *faro_verify_all(void *raw) {
    const FaroVerifyJob *job = (const FaroVerifyJob *)raw;
    bool *reach = (bool *)calloc((size_t)(job->test_count * job->fn_count) + 1u, sizeof(bool));
    int64_t *test_steps = (int64_t *)calloc((size_t)job->test_count + 1u, sizeof(int64_t));
    if (reach == NULL || test_steps == NULL) {
        faro_trap("oom", "no memory for the tests", __FILE__, (uint32_t)__LINE__);
    }
    faro_trap_hook = faro_verify_trapped;
    /* Which functions a test reaches. One that takes long would be too slow for every change. */
    for (int64_t t = 0; t < job->test_count; t += 1) {
        memset(faro_v.seen, 0, sizeof(faro_v.seen));
        faro_v.limit = FARO_VERIFY_TEST_STEPS;
        faro_v.target = -1;
        faro_v.change = 0;
        bool ended = faro_verify_ends(job->tests[t]);
        test_steps[t] = faro_v.steps;
        for (int64_t i = 0; ended && i < job->fn_count; i += 1) {
            reach[t * job->fn_count + i] = faro_v.seen[i];
        }
    }
    for (int64_t i = 0; i < job->fn_count; i += 1) {
        faro_verify_fn(job, i, reach, test_steps);
        fflush(stdout);
    }
    faro_trap_hook = NULL;
    free(reach);
    free(test_steps);
    return NULL;
}

/* A change can make a function call itself until its steps are used up, so the stack is large. */
static int faro_verify_main(FaroVerifyJob job) {
    pthread_attr_t attr;
    pthread_t thread;
    (void)pthread_attr_init(&attr);
    (void)pthread_attr_setstacksize(&attr, (size_t)1u << 30);
    if (job.fn_count > FARO_VERIFY_FNS || pthread_create(&thread, &attr, faro_verify_all, &job) != 0) {
        fprintf(stderr, "faro: cannot check the contracts\n");
        return 1;
    }
    (void)pthread_join(thread, NULL);
    printf("E\n");
    return 0;
}

#endif
