#ifndef FARO_RT_H
#define FARO_RT_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* Unit representation (ISO C11 forbids zero-sized structs). */
typedef struct FaroUnit {
    uint8_t _unused;
} FaroUnit;

/* Perceus reference counting */
typedef void (*FaroDropFn)(void *payload);

#define FARO_RC_MT ((uint32_t)1u)

#define FARO_TAG_RAW 0u
#define FARO_TAG_STR 1u
#define FARO_TAG_VEC 2u
#define FARO_TAG_MAP 3u
#define FARO_TAG_CLOSURE 5u
#define FARO_TAG_ATOMIC_I64 7u
#define FARO_TAG_MUTEX_I64 8u
#define FARO_TAG_CHAN_I64 9u
#define FARO_TAG_CHAN_STR 10u

typedef struct FaroRcHeader {
    _Alignas(16) _Alignas(max_align_t) union {
        int64_t rc;
        _Atomic int64_t atomic_rc;
    };
    uint32_t flags;
    uint32_t tag;
    size_t alloc_size;
    FaroDropFn drop_fn;
} FaroRcHeader;

/* Set before the first thread starts and never cleared. From then on every count is atomic: marking
 * single objects misses what they refer to, such as the vectors inside a vector. */
extern _Atomic bool faro_g_threads;

void *faro_rc_alloc(size_t payload_size, uint32_t tag, FaroDropFn drop_fn);
void faro_rc_inc(void *payload);
void faro_rc_dec(void *payload);

bool faro_rc_is_unique(const void *payload);
/* Must be called while payload is still thread-confined before cross-thread handoff. */
void faro_rc_mark_mt(void *payload);

int64_t faro_rt_live_allocs(void);

/* Compiler-optimization-proof memory wiping */
void faro_secure_zero(void *ptr, size_t len);

/* Optimization hints */
#ifndef FARO_COLD_NORETURN
#if defined(__GNUC__) || defined(__clang__)
#define FARO_COLD_NORETURN _Noreturn __attribute__((cold))
#else
#define FARO_COLD_NORETURN _Noreturn
#endif
#endif

/* Deterministic runtime trap */
FARO_COLD_NORETURN void faro_trap(const char *kind, const char *msg, const char *file, uint32_t offset);
/* Called first, if there is one; `faroc test --verify` goes on after a trap with it. */
extern void (*faro_trap_hook)(const char *kind, const char *msg, const char *file, uint32_t offset);

/* Checked signed-to-unsigned integer conversions */
static inline size_t faro_usize_from_i64(int64_t val) {
    if (val < 0 || (uint64_t)val > (uint64_t)SIZE_MAX) {
        faro_trap("overflow", "i64 to usize conversion out of range", __FILE__, (uint32_t)__LINE__);
    }
    return (size_t)val;
}

static inline uint64_t faro_u64_from_i64(int64_t val) {
    if (val < 0) {
        faro_trap("overflow", "negative i64 to u64 conversion", __FILE__, (uint32_t)__LINE__);
    }
    return (uint64_t)val;
}

static inline uint32_t faro_u32_from_i64(int64_t val) {
    if (val < 0 || val > (int64_t)UINT32_MAX) {
        faro_trap("overflow", "i64 to u32 conversion out of range", __FILE__, (uint32_t)__LINE__);
    }
    return (uint32_t)val;
}

static inline uint8_t faro_u8_from_i64(int64_t val) {
    if (val < 0 || val > (int64_t)UINT8_MAX) {
        faro_trap("overflow", "i64 to u8 conversion out of range", __FILE__, (uint32_t)__LINE__);
    }
    return (uint8_t)val;
}

/* Shift amount check: C leaves shifts by at least the bit width undefined. */
static inline uint32_t faro_shift_amt(uint64_t n, uint32_t bits, const char *file, uint32_t offset) {
    if (n >= bits) {
        faro_trap("overflow", "shift amount out of range", file, offset);
    }
    return (uint32_t)n;
}

#include "faro_arith.h"

/* Strings */
typedef struct FaroStr {
    const char *data;
    size_t len;
    bool is_heap;
} FaroStr;

typedef struct FaroPanicInfo {
    FaroStr message;
    FaroStr file;
    uint32_t line;
} FaroPanicInfo;

FaroStr faro_str_static(const char *lit, size_t len);
FaroStr faro_str_from_bytes(const char *bytes, size_t len);
static inline FaroStr faro_str_dup(FaroStr s) {
    if (s.is_heap) {
        faro_rc_inc((void *)(uintptr_t)s.data);
    }
    return s;
}
static inline void faro_str_drop(FaroStr s) {
    if (s.is_heap) {
        faro_rc_dec((void *)(uintptr_t)s.data);
    }
}
bool faro_str_eq(FaroStr a, FaroStr b);
FaroStr faro_str_concat(FaroStr a, FaroStr b);
FaroStr faro_str_slice(FaroStr s, size_t start, size_t end, const char *file, uint32_t offset);
static inline size_t faro_str_len(FaroStr s) {
    return s.len;
}
bool faro_str_is_empty(FaroStr s);
uint8_t faro_str_byte_at(FaroStr s, size_t idx, const char *file, uint32_t offset);
bool faro_str_contains(FaroStr hay, FaroStr needle);
bool faro_str_starts_with(FaroStr s, FaroStr prefix);
bool faro_str_ends_with(FaroStr s, FaroStr suffix);
FaroStr faro_str_trim(FaroStr s);
FaroStr faro_str_from_i64(int64_t val);
FaroStr faro_str_from_u64(uint64_t val);
FaroStr faro_str_from_f32(float val);
FaroStr faro_str_from_f64(double val);

/* Slices. `owner` is the counted allocation that holds the elements, NULL when nothing needs to keep
 * them alive. A Vec that is changed while a slice of it exists copies itself first. */
typedef struct FaroSlice {
    const void *ptr;
    size_t len;
    void *owner;
} FaroSlice;

static inline FaroSlice faro_slice_dup(FaroSlice s) {
    if (s.owner != NULL) {
        faro_rc_inc(s.owner);
    }
    return s;
}
static inline void faro_slice_drop(FaroSlice s) {
    if (s.owner != NULL) {
        faro_rc_dec(s.owner);
    }
}

/* Takes over the reference that `s` holds. */
FaroSlice faro_str_as_bytes(FaroStr s);
/* Elements start to end, without the last. Takes over the reference that `s` holds. */
FaroSlice faro_slice_part(FaroSlice s, size_t start, size_t end, size_t elem_size);
FaroStr faro_str_concat_slice(FaroSlice parts);

static inline void faro_slice_bounds_check(size_t idx, size_t len, const char *file, uint32_t offset) {
    if (idx >= len) {
        faro_trap("bounds", "slice index out of bounds", file, offset);
    }
}

/* Element operations descriptor for hosted collections.
 * - dup_elem == NULL: bitwise memcpy(dst, src, elem_size)
 * - drop_elem == NULL: no-op
 * - eq_elem == NULL: memcmp(a, b, elem_size) == 0
 * - hash_elem == NULL: FNV-1a 64-bit hash over elem_size bytes
 * - mark_mt_elem == NULL: no-op (for Copy element types)
 */
typedef struct FaroElemOps {
    size_t elem_size;
    void (*dup_elem)(void *dst, const void *src);
    void (*drop_elem)(void *elem);
    bool (*eq_elem)(const void *a, const void *b);
    uint64_t (*hash_elem)(const void *elem);
    void (*mark_mt_elem)(void *elem);
} FaroElemOps;

void faro_str_elem_dup(void *dst, const void *src);
void faro_str_elem_drop(void *elem);
bool faro_str_elem_eq(const void *a, const void *b);
uint64_t faro_str_elem_hash(const void *elem);
void faro_str_elem_mark_mt(void *elem);
extern const FaroElemOps FARO_ELEM_OPS_STR;

/* Dynamic array with Perceus RC and FBIP unique-in-place / CoW mutation */
typedef struct FaroVecInner {
    FaroElemOps ops;
    size_t len;
    size_t cap;
    char *data;
    uint8_t zero_dummy;
} FaroVecInner;

/* Bindings made by `with` belong to the thread that made them. */
#ifdef FARO_BARE
/* faro_bare.c: there is one thread, or with -DFARO_BARE_CORES=2 one for each processor. */
#ifdef FARO_BARE_CORES
#define FARO_THREAD_LOCAL _Thread_local
#else
#define FARO_THREAD_LOCAL
#endif
_Noreturn void faro_user_panic_handler(FaroPanicInfo info);
#else
#define FARO_THREAD_LOCAL _Thread_local
#endif

typedef struct FaroVec {
    FaroVecInner *inner;
} FaroVec;

FaroVec faro_vec_new(FaroElemOps ops);
FaroVec faro_vec_with_capacity(FaroElemOps ops, size_t cap);
FaroVec faro_vec_dup(FaroVec v);
void faro_vec_drop(FaroVec v);
/* Deep-copies every element via ops.dup_elem into a fresh unique FaroVec. */
FaroVec faro_vec_copy(FaroVec v);
static inline size_t faro_vec_len(FaroVec v) {
    return v.inner != NULL ? v.inner->len : 0u;
}
bool faro_vec_is_empty(FaroVec v);
/* A cell is a vector of one element that all its owners see change. Moves *elem in. */
void faro_cell_set(FaroVec cell, const void *elem);
/* Moves *elem into v (transfers ownership from caller to v). */
void faro_vec_push(FaroVec *v, const void *elem);
/* Pops last element: moves it into *out_elem if out_elem != NULL, else drops it. */
bool faro_vec_pop(FaroVec *v, void *out_elem);
/* Returns a borrowed pointer to element at idx (traps on out-of-bounds). */
const void *faro_vec_get(FaroVec v, size_t idx, const char *file, uint32_t offset);
/* Ensures v is unique and returns a mutable pointer to element at idx (traps on OOB). */
void *faro_vec_get_mut(FaroVec *v, size_t idx, const char *file, uint32_t offset);
/* Removes element at idx, moving it into *out_elem (or dropping if NULL). */
void faro_vec_take_at(FaroVec *v, size_t idx, void *out_elem, const char *file, uint32_t offset);
/* Swaps elements at i and j in-place (ensuring uniqueness, trapping on OOB). */
void faro_vec_swap(FaroVec *v, size_t i, size_t j, const char *file, uint32_t offset);
/* Drops old element at idx and moves *elem into idx (traps on out-of-bounds). */
void faro_vec_set(FaroVec *v, size_t idx, const void *elem, const char *file, uint32_t offset);
/* Drops all elements in v (mutates in-place if unique, detaches if shared). */
void faro_vec_clear(FaroVec *v);

/* What compiled code uses: `size` is the size of an element, known when the C is compiled. */
static inline const void *faro_vec_at(FaroVec v, size_t idx, size_t size, const char *file, uint32_t offset) {
    faro_slice_bounds_check(idx, faro_vec_len(v), file, offset);
    return v.inner->data + idx * size;
}
/* Only for an index that is proved to be inside. */
static inline const void *faro_vec_at_proved(FaroVec v, size_t idx, size_t size) {
    return v.inner->data + idx * size;
}
/* False if the vector has other owners, or if threads run: then the slower functions decide. */
static inline bool faro_vec_is_own(FaroVec v) {
    const FaroRcHeader *hdr = (const FaroRcHeader *)((const char *)v.inner - sizeof(FaroRcHeader));
    return hdr->flags == 0u && !atomic_load_explicit(&faro_g_threads, memory_order_relaxed) && hdr->rc == 1;
}
static inline void *faro_vec_at_mut(FaroVec *v, size_t idx, size_t size, const char *file, uint32_t offset) {
    faro_slice_bounds_check(idx, faro_vec_len(*v), file, offset);
    return faro_vec_is_own(*v) ? (void *)(v->inner->data + idx * size) : faro_vec_get_mut(v, idx, file, offset);
}
static inline void *faro_vec_at_mut_proved(FaroVec *v, size_t idx, size_t size, const char *file, uint32_t offset) {
    return faro_vec_is_own(*v) ? (void *)(v->inner->data + idx * size) : faro_vec_get_mut(v, idx, file, offset);
}
static inline void faro_vec_add(FaroVec *v, const void *elem, size_t size) {
    FaroVecInner *vec = v->inner;
    if (vec != NULL && vec->len < vec->cap && faro_vec_is_own(*v)) {
        memcpy(vec->data + vec->len * size, elem, size);
        vec->len += 1u;
    } else {
        faro_vec_push(v, elem);
    }
}
/* Without an owner: valid only while `v` is. */
FaroSlice faro_vec_as_slice(FaroVec v);

/* Hash map with its entries in the order in which they came, RC, and FBIP/CoW mutation */
typedef struct FaroMapInner FaroMapInner;

typedef struct FaroMap {
    FaroMapInner *inner;
} FaroMap;

FaroMap faro_map_new(FaroElemOps key_ops, FaroElemOps val_ops);
FaroMap faro_map_dup(FaroMap m);
void faro_map_drop(FaroMap m);
/* Deep-copies all live key/value pairs into a fresh unique FaroMap. */
FaroMap faro_map_copy(FaroMap m);
size_t faro_map_len(FaroMap m);
bool faro_map_contains(FaroMap m, const void *key);
/* Returns a borrowed pointer to the value for key, or NULL if absent. */
const void *faro_map_get(FaroMap m, const void *key);
/* Borrowed pointers to the parts of entry `i`, which is less than the length. */
const void *faro_map_key_at(FaroMap m, size_t i);
const void *faro_map_val_at(FaroMap m, size_t i);
/* Moves *key and *val into m (FBIP/CoW).
 * If key is new: inserts entry and returns true.
 * If key exists: drops old value and caller's duplicate *key, moves *val in, returns false.
 */
bool faro_map_insert(FaroMap *m, const void *key, const void *val);
/* Moves *key and *val into m (FBIP/CoW).
 * If key is new: inserts entry and returns true.
 * If key exists: moves old value into *out_old (or drops if NULL), drops *key, moves *val in, returns false.
 */
bool faro_map_insert_old(FaroMap *m, const void *key, const void *val, void *out_old);
/* Removes key (FBIP/CoW): drops stored key, moves value into *out_val (or drops if NULL). */
bool faro_map_remove(FaroMap *m, const void *key, void *out_val);
void faro_map_clear(FaroMap *m);

static inline void faro_str_mark_mt(FaroStr s) {
    if (s.is_heap && s.data != NULL) {
        faro_rc_mark_mt((void *)(uintptr_t)s.data);
    }
}

void faro_vec_mark_mt(FaroVec v);
void faro_map_mark_mt(FaroMap m);

/* Structured concurrency */
typedef struct FaroTaskScope FaroTaskScope;
typedef void (*FaroTaskFn)(void *env);

FaroTaskScope *faro_task_scope_begin(void);
/* Runs `fn(env)` on this thread, on a stack of its own, until it waits for I/O, a time, a channel or a
 * lock. Then the caller goes on, and the task continues while others wait. Takes `env` (+1).
 * After `faro_task_scope_cancel` it only drops `env`.
 */
void faro_task_scope_spawn(FaroTaskScope *scope, FaroTaskFn fn, void *env);
/* Launches a parallel worker pthread on `scope`. Takes ownership of caller's `+1` `env` (if non-NULL),
 * marks `env` multi-threaded via `faro_rc_mark_mt(env)` before `pthread_create`, and calls
 * `faro_rc_dec(env)` when the worker finishes before `faro_task_scope_end` joins.
 */
void faro_task_scope_spawn_parallel(FaroTaskScope *scope, FaroTaskFn fn, void *env);
void faro_task_scope_cancel(FaroTaskScope *scope);
bool faro_task_scope_is_cancelled(const FaroTaskScope *scope);
/* Waits for the tasks and the threads of `scope`, and frees it. */
void faro_task_scope_end(FaroTaskScope *scope);
/*
 * Like cancel and end, but the tasks do not get to wait any more: sleeping ends, the network says
 * that the connection is closed, and a channel that there is no message.
 */
void faro_task_scope_finish(FaroTaskScope *scope);
/*
 * For a thread that waits in the loop of a window system. `hold` gives a descriptor that can be read
 * when a task can go on, or -1 if tasks never wait here. `turn` lets every task that can go on run
 * once, waits for one at most `max_ns`, and says whether any did something. `next` says in how many
 * nanoseconds `turn` has to run even if the descriptor says nothing; -1 for never.
 */
int faro_loop_hold(void);
bool faro_loop_turn(int64_t max_ns);
int64_t faro_loop_next(void);
void faro_loop_release(void);
#if defined(_WIN32)
/* Posts `message` to `window` when a task can go on because of the network or another thread. That also
 * reaches a window whose menu is open or whose edge somebody drags. Holds until the next call. */
void faro_loop_watch(void *window, uint32_t message);
#endif

/* StringBuilder (wraps FaroVec of u8 with FBIP unique-in-place growth) */
typedef struct FaroStringBuilder {
    FaroVec bytes;
} FaroStringBuilder;

FaroStringBuilder faro_sb_new(void);
FaroStringBuilder faro_sb_dup(FaroStringBuilder sb);
void faro_sb_drop(FaroStringBuilder sb);
void faro_sb_mark_mt(FaroStringBuilder sb);
void faro_sb_push_str(FaroStringBuilder *sb, FaroStr s);
void faro_sb_push_byte(FaroStringBuilder *sb, uint8_t b);
/* Bytes as they are, also parts of characters. */
void faro_sb_push_bytes(FaroStringBuilder *sb, FaroSlice b);
size_t faro_sb_len(FaroStringBuilder sb);
bool faro_sb_is_empty(FaroStringBuilder sb);
FaroStr faro_sb_finish(FaroStringBuilder sb);

/* CLI args & Env capability */
void faro_rt_set_args(int argc, char **argv);
FaroVec faro_env_args(void);
bool faro_env_var(FaroStr key, FaroStr *out);
FaroStr faro_env_temp_dir(void);
bool faro_env_current_dir(FaroStr *out, int32_t *err_code);

/* Fs capability (err_code matches IoErr: 0=NotFound, 1=PermissionDenied, 2=AlreadyExists, 3=InvalidInput, 4=Other) */
bool faro_fs_read_to_string(FaroStr path, FaroStr *out, int32_t *err_code);
bool faro_fs_write(FaroStr path, FaroStr content, int32_t *err_code);
bool faro_fs_append(FaroStr path, FaroStr content, int32_t *err_code);
bool faro_fs_rename(FaroStr src, FaroStr dst, int32_t *err_code);
bool faro_fs_file_size(FaroStr path, int64_t *out_size, int32_t *err_code);
/* When its content last changed, in milliseconds since 1970. */
bool faro_fs_modified_ms(FaroStr path, int64_t *out_ms, int32_t *err_code);
/* Who may do what, as in `chmod`. Windows knows only whether anybody may write. */
bool faro_fs_mode(FaroStr path, int64_t *out_mode, int32_t *err_code);
bool faro_fs_set_mode(FaroStr path, int64_t mode, int32_t *err_code);
/* Like write, but fails if there is something already. Only the user may read the file. */
bool faro_fs_create_new(FaroStr path, FaroStr content, int32_t *err_code);
/* At most `most` bytes that begin at the byte `from`; fewer only at the end of the file. */
bool faro_fs_read_at(FaroStr path, int64_t from, size_t most, FaroStr *out, int32_t *err_code);
bool faro_fs_exists(FaroStr path);
bool faro_fs_is_dir(FaroStr path);
bool faro_fs_read_dir(FaroStr path, FaroVec *out_names, int32_t *err_code);
bool faro_fs_create_dir_all(FaroStr path, int32_t *err_code);
bool faro_fs_remove_file(FaroStr path, int32_t *err_code);
bool faro_fs_remove_dir(FaroStr path, int32_t *err_code);

/* Clock capability */
int64_t faro_clock_now_unix_ms(void);
int64_t faro_clock_monotonic_ns(void);
/* How far the clocks here are ahead of UTC at that time, in seconds. */
int64_t faro_clock_utc_offset_s(int64_t unix_ms);
void faro_clock_sleep_ms(int64_t ms);

/* Rand capability (CSPRNG) */
FaroVec faro_rand_bytes(size_t len);
uint64_t faro_rand_u64(void);

/* Net capability (POSIX TCP) */
bool faro_net_tcp_listen(FaroStr host, int32_t port, int32_t *out_fd, int32_t *err_code);
int32_t faro_net_tcp_local_port(int32_t fd);
bool faro_net_tcp_accept(int32_t listener_fd, int32_t *out_fd, int32_t *err_code);
bool faro_net_tcp_connect(FaroStr host, int32_t port, int32_t *out_fd, int32_t *err_code);
bool faro_net_tcp_set_timeout_ms(int32_t fd, int64_t timeout_ms, int32_t *err_code);
bool faro_net_tcp_read(int32_t fd, size_t max_bytes, FaroStr *out_data, int32_t *err_code);
bool faro_net_tcp_write(int32_t fd, FaroStr data, int64_t *out_written, int32_t *err_code);
void faro_net_tcp_close(int32_t fd);
/* Ends one direction: the peer sees the end of the data, or a waiting read here does. */
void faro_net_tcp_shutdown(int32_t fd, bool is_write);

/* What stands between a connection or a listener and the network, such as TLS. The functions above ask it
 * for what it has. On failure these give -1 and set errno. */
typedef struct FaroNetLayer {
    _Atomic int64_t refs;
    int64_t (*on_read)(struct FaroNetLayer *l, int fd, char *buf, size_t len);
    /* Everything, or a failure. */
    int64_t (*on_write)(struct FaroNetLayer *l, int fd, const char *buf, size_t len);
    void (*on_shutdown)(struct FaroNetLayer *l, int fd, bool is_write);
    int (*on_accept)(struct FaroNetLayer *l, int fd);
    int32_t (*on_port)(struct FaroNetLayer *l);
    /* The descriptor closes after this one. */
    void (*on_close)(struct FaroNetLayer *l, int fd);
    /* Nobody uses it any more. */
    void (*on_free)(struct FaroNetLayer *l);
} FaroNetLayer;

/* Gives a descriptor its layer, until it is closed. */
void faro_net_put_layer(int fd, FaroNetLayer *l);
/* For layers: the network itself. The first two do not wait, but fail with EAGAIN. */
int64_t faro_net_send_some(int fd, const char *buf, size_t len);
int64_t faro_net_recv_some(int fd, char *buf, size_t len);
int faro_net_accept_one(int fd);
/* Never lets the thread stop in a call for this socket. */
void faro_net_no_block(int fd);
/* After EAGAIN: true to try again. Other tasks run meanwhile. */
bool faro_net_wait(int fd, bool is_write);

/* Io capability */
void faro_io_print(FaroStr s);
void faro_io_eprint(FaroStr s);
bool faro_io_read_line(FaroStr *out);
bool faro_io_read_exact(size_t n, FaroStr *out);
/* Whether a read of the standard input would find something, or its end, at once. */
bool faro_io_has_input(void);
_Noreturn void faro_io_exit(int32_t code);

/* Synchronization primitives (thread-safe RC + ISO C11 atomics / POSIX pthreads) */
typedef struct FaroAtomicI64Inner FaroAtomicI64Inner;

typedef struct FaroAtomicI64 {
    FaroAtomicI64Inner *inner;
} FaroAtomicI64;

FaroAtomicI64 faro_atomic_i64_new(int64_t val);
FaroAtomicI64 faro_atomic_i64_dup(FaroAtomicI64 a);
void faro_atomic_i64_drop(FaroAtomicI64 a);
int64_t faro_atomic_i64_load(FaroAtomicI64 a);
void faro_atomic_i64_store(FaroAtomicI64 a, int64_t val);
int64_t faro_atomic_i64_fetch_add(FaroAtomicI64 a, int64_t delta);
bool faro_atomic_i64_cas(FaroAtomicI64 a, int64_t expected, int64_t desired);

typedef struct FaroMutexI64Inner FaroMutexI64Inner;

typedef struct FaroMutexI64 {
    FaroMutexI64Inner *inner;
} FaroMutexI64;

FaroMutexI64 faro_mutex_i64_new(int64_t val);
FaroMutexI64 faro_mutex_i64_dup(FaroMutexI64 m);
void faro_mutex_i64_drop(FaroMutexI64 m);
int64_t faro_mutex_i64_get(FaroMutexI64 m);
void faro_mutex_i64_set(FaroMutexI64 m, int64_t val);
int64_t faro_mutex_i64_add(FaroMutexI64 m, int64_t delta);

typedef struct FaroChanI64Inner FaroChanI64Inner;

typedef struct FaroChanI64 {
    FaroChanI64Inner *inner;
} FaroChanI64;

FaroChanI64 faro_chan_i64_new(void);
FaroChanI64 faro_chan_i64_dup(FaroChanI64 c);
void faro_chan_i64_drop(FaroChanI64 c);
bool faro_chan_i64_send(FaroChanI64 c, int64_t val);
bool faro_chan_i64_try_recv(FaroChanI64 c, int64_t *out);
bool faro_chan_i64_recv(FaroChanI64 c, int64_t *out);
void faro_chan_i64_close(FaroChanI64 c);
size_t faro_chan_i64_len(FaroChanI64 c);

typedef struct FaroChanStrInner FaroChanStrInner;

typedef struct FaroChanStr {
    FaroChanStrInner *inner;
} FaroChanStr;

FaroChanStr faro_chan_str_new(void);
FaroChanStr faro_chan_str_dup(FaroChanStr c);
void faro_chan_str_drop(FaroChanStr c);
bool faro_chan_str_send(FaroChanStr c, FaroStr val);
bool faro_chan_str_try_recv(FaroChanStr c, FaroStr *out);
bool faro_chan_str_recv(FaroChanStr c, FaroStr *out);
void faro_chan_str_close(FaroChanStr c);
size_t faro_chan_str_len(FaroChanStr c);

/* Process capability. With `input` the program reads that text; else it has the input of this one. */
bool faro_process_exec_input(
    FaroStr prog,
    FaroSlice args,
    const FaroStr *input,
    int32_t *out_code,
    FaroStr *out_stdout,
    FaroStr *out_stderr,
    int32_t *err_code);
bool faro_process_run(FaroStr prog, FaroSlice args, int32_t *out_code, int32_t *err_code);
void faro_process_install_sigint_handler(void);
bool faro_process_should_exit(void);

/* `faroc test --coverage`: where counter `id` stands in the source. */
typedef struct {
    uint32_t id;
    uint32_t line;
    const char *file;
} FaroCovSite;
#define FARO_COV(ID) ((void)atomic_fetch_add_explicit(&faro_cov_n[ID], 1u, memory_order_relaxed))
void faro_cov_start(const char *out, const _Atomic uint64_t *hits, const FaroCovSite *sites, size_t len);

/* `faroc run --profile`: a function that runs. The fences keep the frame in memory, since GCC for Windows
 * forgets that `faro_prof_top` is volatile. */
typedef struct FaroProfFrame {
    struct FaroProfFrame *prev;
    uint32_t id;
} FaroProfFrame;
extern FARO_THREAD_LOCAL FaroProfFrame *volatile faro_prof_top;
static inline void faro_prof_pop(FaroProfFrame *f) {
    faro_prof_top = f->prev;
}
#define FARO_PROF(ID)                                                                              \
    __attribute__((cleanup(faro_prof_pop))) FaroProfFrame faro_prof_f = { faro_prof_top, (ID) };   \
    atomic_signal_fence(memory_order_release);                                                     \
    faro_prof_top = &faro_prof_f;                                                                  \
    atomic_signal_fence(memory_order_seq_cst)
void faro_prof_start(const char *out, const char *const *names);

/* Kernel / hardware MMIO, zero-heap raw atomics, barriers, and CPU pause */
#if defined(FARO_SIM_MMIO)
/* Test programs keep registers below 4 GiB, where no process has memory, in simulated pages. */
volatile void *faro_sim_mmio(size_t addr);
#endif

static inline volatile void *faro_mmio_at(size_t addr) {
#if defined(FARO_SIM_MMIO)
    if ((uint64_t)addr < UINT64_C(0x100000000)) {
        return faro_sim_mmio(addr);
    }
#endif
    return (volatile void *)(uintptr_t)addr;
}

static inline uint8_t faro_mmio_read_u8(size_t addr) {
    return *(volatile const uint8_t *)faro_mmio_at(addr);
}

static inline void faro_mmio_write_u8(size_t addr, uint8_t v) {
    *(volatile uint8_t *)faro_mmio_at(addr) = v;
}

static inline uint16_t faro_mmio_read_u16(size_t addr) {
    return *(volatile const uint16_t *)faro_mmio_at(addr);
}

static inline void faro_mmio_write_u16(size_t addr, uint16_t v) {
    *(volatile uint16_t *)faro_mmio_at(addr) = v;
}

static inline uint32_t faro_mmio_read_u32(size_t addr) {
    return *(volatile const uint32_t *)faro_mmio_at(addr);
}

static inline void faro_mmio_write_u32(size_t addr, uint32_t v) {
    *(volatile uint32_t *)faro_mmio_at(addr) = v;
}

static inline uint64_t faro_mmio_read_u64(size_t addr) {
    return *(volatile const uint64_t *)faro_mmio_at(addr);
}

static inline void faro_mmio_write_u64(size_t addr, uint64_t v) {
    *(volatile uint64_t *)faro_mmio_at(addr) = v;
}

static inline uint64_t faro_atomic_raw_load_u64(size_t addr) {
    return atomic_load_explicit((_Atomic uint64_t *)(uintptr_t)addr, memory_order_seq_cst);
}

static inline void faro_atomic_raw_store_u64(size_t addr, uint64_t v) {
    atomic_store_explicit((_Atomic uint64_t *)(uintptr_t)addr, v, memory_order_seq_cst);
}

static inline bool faro_atomic_raw_cas_u64(size_t addr, uint64_t expected, uint64_t desired) {
    uint64_t exp = expected;
    return atomic_compare_exchange_strong_explicit(
        (_Atomic uint64_t *)(uintptr_t)addr,
        &exp,
        desired,
        memory_order_seq_cst,
        memory_order_seq_cst
    );
}

static inline uint64_t faro_atomic_raw_fetch_add_u64(size_t addr, uint64_t delta) {
    return atomic_fetch_add_explicit((_Atomic uint64_t *)(uintptr_t)addr, delta, memory_order_seq_cst);
}

static inline void faro_hw_fence(void) {
    atomic_thread_fence(memory_order_seq_cst);
}

/* Lets other threads run while a Mutex<T> is held. */
void faro_rt_yield(void);

static inline void faro_hw_pause(void) {
#if defined(__aarch64__)
    __asm__ volatile("yield");
#elif defined(__x86_64__)
    __asm__ volatile("pause");
#else
    atomic_signal_fence(memory_order_seq_cst);
#endif
}

#endif /* FARO_RT_H */
