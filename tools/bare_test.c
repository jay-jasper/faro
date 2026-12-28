/* For tools/bare_test.py: compares the numbers of runtime/bare/libc.c with those of the C library here, and
 * then gives the program, whose heap is runtime/bare/faro_bare.c, some work. It is linked twice: with
 * -DNUMBERS and the renamed functions of libc.c, or with the program, whose library takes the place of the
 * one here, so that only `write` is left for the output. */
#define _DEFAULT_SOURCE 1
#include <stdint.h>
#include <string.h>
#include <unistd.h>

#ifdef NUMBERS
#include <math.h>
#include <stdio.h>
#include <stdlib.h>

int bare_snprintf(char *out, size_t max, const char *f, ...);
double bare_strtod(const char *s, char **end);
float bare_strtof(const char *s, char **end);
void faro_bare_write(int fd, const char *data, size_t len);
void faro_bare_write(int fd, const char *data, size_t len) { (void)fd; (void)data; (void)len; }

static int bad = 0;

static void both(double v, int digits) {
    char a[64];
    char b[64];
    snprintf(a, sizeof(a), "%.*g", digits, v);
    int n = bare_snprintf(b, sizeof(b), "%.*g", digits, v);
    double x = strtod(a, NULL);
    double y = bare_strtod(a, NULL);
    float f = strtof(a, NULL);
    float g = bare_strtof(a, NULL);
    if (strcmp(a, b) != 0 || (size_t)n != strlen(a) || memcmp(&x, &y, sizeof(x)) != 0 || memcmp(&f, &g, sizeof(f)) != 0) {
        if (bad++ < 10) { printf("%a with %d digits: %s here, %s there; read as %a and %a, %a and %a\n", v, digits, a, b, x, y, (double)f, (double)g); }
    }
}

int main(void) {
    static const double some[] = { 0.0, -0.0, 1.0, 0.1, 0.5, 2.5, 9.5, 99.95, 1e15, 1e16, 1e17, 123456789012345678.0, 1e21, 1e22, 1e23, 5e-324, 2.2250738585072011e-308, 2.2250738585072014e-308, 1.7976931348623157e308, 1.17549435e-38, 1.401298464e-45, 7.006492321624085e-46, 3.4028235e38, 3.4028236e38, 1e-5, 1e-4, 0.00012345, 9007199254740993.0 };
    uint64_t x = 88172645463325252u;
    for (size_t i = 0; i < sizeof(some) / sizeof(some[0]); i++) {
        for (int d = 1; d <= 17; d++) { both(some[i], d); }
    }
    for (int i = 0; i < 300000; i++) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        double v;
        if (i % 3 == 0) {
            memcpy(&v, &x, sizeof(v));
        } else if (i % 3 == 1) {
            float f;
            uint32_t half = (uint32_t)x;
            memcpy(&f, &half, sizeof(f));
            v = (double)f;
        } else {
            v = (double)(int64_t)(x % 2000000) / 1000.0;
        }
        if (isfinite(v)) { both(v, 1 + i % 17); }
    }
    printf("numbers: %d wrong\n", bad);
    return bad != 0;
}

#else

#include <pthread.h>
#include <signal.h>
#include <sys/time.h>

void *malloc(size_t n);
void *realloc(void *p, size_t n);
void free(void *p);
void words(void);
int64_t churn(int64_t rounds);
void tick(void);
uint64_t ticks(void);
int64_t fill(void);
void host_put(uint8_t b);
_Noreturn void host_stop(void);
unsigned long faro_bare_irq_off(void);
void faro_bare_irq_back(unsigned long before);

unsigned long faro_bare_irq_off(void) {
    sigset_t alarm;
    sigset_t before;
    sigemptyset(&alarm);
    sigaddset(&alarm, SIGALRM);
    pthread_sigmask(SIG_BLOCK, &alarm, &before);
    return (unsigned long)sigismember(&before, SIGALRM);
}
void faro_bare_irq_back(unsigned long before) {
    sigset_t alarm;
    sigemptyset(&alarm);
    sigaddset(&alarm, SIGALRM);
    if (before == 0) { pthread_sigmask(SIG_UNBLOCK, &alarm, NULL); }
}
static void on_alarm(int number) { (void)number; tick(); }
static void every(int us) {
    struct itimerval t = { { 0, us }, { 0, us } };
    setitimer(ITIMER_REAL, &t, NULL);
}
static void *second(void *result) {
    *(int64_t *)result = churn(4000);
    return NULL;
}

void host_put(uint8_t b) { (void)!write(1, &b, 1); }
_Noreturn void host_stop(void) { _exit(0); }
static void say(const char *s) { while (*s != 0) { host_put((uint8_t)*s++); } }

int main(void) {
    enum { MANY = 64 };
    static unsigned char *at[MANY];
    static size_t size[MANY];
    uint64_t x = 88172645463325252u;
    unsigned char *whole = malloc(60000);
    free(whole);
    for (int i = 0; i < 200000; i++) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        size_t k = (size_t)(x % MANY);
        size_t n = (size_t)(x >> 20) % 800;
        for (size_t j = 0; j < size[k]; j++) {
            if (at[k][j] != (unsigned char)(k + j)) { say("a block was changed\n"); _exit(1); }
        }
        if (x >> 40 & 1) {
            free(at[k]);
            at[k] = malloc(n);
        } else {
            at[k] = realloc(at[k], n);
        }
        size[k] = n;
        if (at[k] == NULL || (uintptr_t)at[k] % 16 != 0) { say("a block is missing\n"); _exit(1); }
        for (size_t j = 0; j < n; j++) { at[k][j] = (unsigned char)(k + j); }
    }
    for (size_t k = 0; k < MANY; k++) { free(at[k]); }
    /* All in one piece again. */
    if (whole == NULL || malloc(60000) != whole) { say("the heap is in pieces\n"); _exit(1); }
    free(whole);
    words();
    signal(SIGALRM, on_alarm);
    every(50);
    int64_t other = 100;
#ifdef FARO_BARE_CORES
    pthread_t thread;
    pthread_create(&thread, NULL, second, &other);
#else
    (void)second;
#endif
    int64_t one = churn(4000);
#ifdef FARO_BARE_CORES
    pthread_join(thread, NULL);
#endif
    every(0);
    say(one == 100 && other == 100 && ticks() > 3 ? "churn ok\n" : "churn wrong\n");
    if (malloc(50000) == NULL) { say("the heap is in pieces after the work\n"); _exit(1); }
    (void)fill();
    say("fill came back\n");
    _exit(1);
}
#endif
