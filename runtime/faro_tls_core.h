/* What the backends share that turn bytes into other bytes (OpenSSL and Schannel): the sockets, the
 * waiting and the layers. Such a file defines `Engine` and `Listening`, includes this one, and writes
 * the functions below. */
#define FARO_TLS_BACKEND 1
#include "faro_tls.h"

#include <errno.h>
#include <pthread.h>

/* The most that fits into one record. */
#define RECORD 16384u

/* Bytes that wait; those before `at` are gone. */
typedef struct {
    uint8_t *data;
    size_t at;
    size_t len;
    size_t cap;
} Bytes;

/* Room for `more` bytes at the end. */
static uint8_t *bytes_room(Bytes *b, size_t more) {
    if (b->at == b->len) {
        b->at = b->len = 0u;
    }
    if (b->cap - b->len < more && b->at > 0u) {
        memmove(b->data, b->data + b->at, b->len - b->at);
        b->len -= b->at;
        b->at = 0u;
    }
    if (b->cap - b->len < more) {
        b->cap = (b->len + more) * 2u;
        b->data = (uint8_t *)realloc(b->data, b->cap);
        if (b->data == NULL) {
            faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
        }
    }
    return b->data + b->len;
}

typedef struct {
    FaroNetLayer layer;
    Listening on;
    char *protocols;
    size_t protocols_len;
} Listener;

typedef struct {
    FaroNetLayer layer;
    /* Held for a step, never while waiting. */
    pthread_mutex_t lock;
    enum { SHAKING, OPEN, FAILED } state;
    bool is_deaf;
    bool said_bye;
    /* Calls that write now; they send what is in `out`. */
    int writers;
    /* From the network, and to it. */
    Bytes in;
    Bytes out;
    char why[200];
    /* Where a server's connection comes from; else NULL. */
    Listener *from;
    Engine engine;
} Tls;

/* ---- For each backend to write. All but the first two run under the lock; they take from `in` and add
 * to `out`. After a failure `why` says more. */

static bool engine_begin(Tls *t, FaroStr host, FaroStr roots, FaroStr protocols);
static bool engine_serve(Tls *t);
/* 1: the handshake is done, 0: needs more input, -1: failed. */
static int engine_shake(Tls *t);
/* How many bytes came, 0 at the end that the peer told, -1: needs more input, -2: failed. */
static int64_t engine_take(Tls *t, char *buf, size_t len);
/* At most a record. */
static bool engine_put(Tls *t, const char *buf, size_t len);
static void engine_bye(Tls *t);
static void engine_free(Engine *e);
static bool listen_begin(Listener *l, FaroStr certs, FaroStr key);
static void listen_free(Listening *on);
/* False if this computer has no TLS. */
static bool engine_is_there(void);

/* ---- Connections. */

typedef enum { GO_ON, WAIT_IN, WAIT_OUT, GONE } Step;

static bool is_later(int err) {
    return err == EAGAIN || err == EWOULDBLOCK;
}

static Step send_out(Tls *t, int fd) {
    while (t->out.at < t->out.len) {
        int64_t n = faro_net_send_some(fd, (const char *)t->out.data + t->out.at, t->out.len - t->out.at);
        if (n < 0) {
            return is_later(errno) ? WAIT_OUT : GONE;
        }
        t->out.at += (size_t)n;
    }
    return GO_ON;
}

static Step get_in(Tls *t, int fd) {
    int64_t n = faro_net_recv_some(fd, (char *)bytes_room(&t->in, RECORD), RECORD);
    if (n > 0) {
        t->in.len += (size_t)n;
        return GO_ON;
    }
    if (n < 0 && is_later(errno)) {
        return WAIT_IN;
    }
    /* The end came without a word: someone may have cut the connection. */
    errno = n == 0 ? ECONNRESET : errno;
    return GONE;
}

static Step shake(Tls *t, int fd) {
    while (t->state == SHAKING) {
        Step next = send_out(t, fd);
        if (next == GO_ON) {
            int done = engine_shake(t);
            if (done > 0) {
                t->state = OPEN;
                break;
            }
            if (done < 0) {
                /* Tells the peer why. */
                (void)send_out(t, fd);
                t->state = FAILED;
                break;
            }
            next = t->out.at < t->out.len ? GO_ON : get_in(t, fd);
        }
        if (next == GONE) {
            (void)snprintf(t->why, sizeof(t->why), "the connection ended during the handshake");
            t->state = FAILED;
        } else if (next != GO_ON) {
            return next;
        }
    }
    if (t->state == FAILED) {
        errno = ECONNRESET;
        return GONE;
    }
    return GO_ON;
}

/* False if the connection closed meanwhile or the time is up. */
static bool wait_for(Tls *t, int fd, Step what) {
    pthread_mutex_unlock(&t->lock);
    bool is_ready = faro_net_wait(fd, what == WAIT_OUT);
    int why = errno;
    pthread_mutex_lock(&t->lock);
    errno = why;
    return is_ready;
}

static int64_t tls_read(FaroNetLayer *l, int fd, char *buf, size_t len) {
    Tls *t = (Tls *)l;
    int64_t n = -1;
    pthread_mutex_lock(&t->lock);
    while (true) {
        Step next = shake(t, fd);
        if (next == GO_ON) {
            n = engine_take(t, buf, len);
            if (n >= 0) {
                break;
            }
            if (n == -2) {
                t->state = FAILED;
                (void)send_out(t, fd);
                errno = ECONNRESET;
                n = -1;
                break;
            }
            next = send_out(t, fd);
            if (next == GO_ON || (next == WAIT_OUT && t->writers > 0)) {
                next = get_in(t, fd);
            }
        }
        if (next == GONE || (next != GO_ON && !wait_for(t, fd, next))) {
            n = next == GONE && t->is_deaf ? 0 : -1;
            break;
        }
    }
    int why = errno;
    pthread_mutex_unlock(&t->lock);
    errno = why;
    return n;
}

static int64_t tls_write(FaroNetLayer *l, int fd, const char *buf, size_t len) {
    Tls *t = (Tls *)l;
    size_t done = 0u;
    bool is_ok = false;
    pthread_mutex_lock(&t->lock);
    t->writers += 1;
    while (true) {
        Step next = shake(t, fd);
        next = next == GO_ON ? send_out(t, fd) : next;
        if (next == GO_ON && done == len) {
            is_ok = true;
            break;
        }
        if (next == GO_ON) {
            size_t part = len - done < RECORD ? len - done : RECORD;
            errno = EPIPE;
            if (t->said_bye || !engine_put(t, buf + done, part)) {
                break;
            }
            done += part;
        } else if (next == GONE || !wait_for(t, fd, next)) {
            break;
        }
    }
    int why = errno;
    t->writers -= 1;
    pthread_mutex_unlock(&t->lock);
    errno = why;
    return is_ok ? (int64_t)done : -1;
}

static void say_bye(Tls *t, int fd, bool can_wait) {
    pthread_mutex_lock(&t->lock);
    if (t->state == OPEN && !t->said_bye) {
        engine_bye(t);
        t->said_bye = true;
        while (send_out(t, fd) == WAIT_OUT && can_wait && wait_for(t, fd, WAIT_OUT)) {
        }
    }
    pthread_mutex_unlock(&t->lock);
}

static void tls_shutdown(FaroNetLayer *l, int fd, bool is_write) {
    Tls *t = (Tls *)l;
    if (is_write) {
        say_bye(t, fd, true);
        return;
    }
    pthread_mutex_lock(&t->lock);
    t->is_deaf = true;
    pthread_mutex_unlock(&t->lock);
}

static void tls_close(FaroNetLayer *l, int fd) {
    say_bye((Tls *)l, fd, false);
}

static void listener_drop(Listener *l) {
    if (l != NULL && atomic_fetch_sub(&l->layer.refs, 1) == 1) {
        l->layer.on_free(&l->layer);
    }
}

static void tls_free(FaroNetLayer *l) {
    Tls *t = (Tls *)l;
    engine_free(&t->engine);
    listener_drop(t->from);
    if (t->in.data != NULL) {
        faro_secure_zero(t->in.data, t->in.cap);
    }
    free(t->in.data);
    free(t->out.data);
    pthread_mutex_destroy(&t->lock);
    free(t);
}

static Tls *tls_new(Listener *from) {
    Tls *t = (Tls *)get_mem(sizeof(Tls));
    atomic_store(&t->layer.refs, 1);
    t->layer.on_read = tls_read;
    t->layer.on_write = tls_write;
    t->layer.on_shutdown = tls_shutdown;
    t->layer.on_close = tls_close;
    t->layer.on_free = tls_free;
    t->from = from;
    if (from != NULL) {
        (void)atomic_fetch_add(&from->layer.refs, 1);
    }
    (void)pthread_mutex_init(&t->lock, NULL);
    return t;
}

int64_t faro_tls_connect(FaroStr host, int64_t port, FaroStr roots, FaroStr protocols) {
    int32_t fd = -1;
    int32_t err = 0;
    if (!engine_is_there()) {
        return -1;
    }
    if (port < 0 || port > 65535 || !faro_net_tcp_connect(host, (int32_t)port, &fd, &err)) {
        say("cannot connect to %.*s:%lld", (int)(host.len < 200u ? host.len : 200u), host.data, (long long)port);
        return -1;
    }
    Tls *t = tls_new(NULL);
    faro_net_no_block(fd);
    (void)faro_net_tcp_set_timeout_ms(fd, SHAKE_MS, &err);
    bool is_ok = engine_begin(t, host, roots, protocols);
    if (is_ok && tls_write(&t->layer, fd, "", 0u) < 0) {
        is_ok = false;
        if (t->why[0] == '\0') {
            (void)snprintf(t->why, sizeof(t->why), "%s", is_later(errno) ? "the handshake took too long" : strerror(errno));
        }
    }
    if (!is_ok) {
        say("%s", t->why);
        tls_free(&t->layer);
        faro_net_tcp_close(fd);
        return -1;
    }
    (void)faro_net_tcp_set_timeout_ms(fd, 0, &err);
    faro_net_put_layer(fd, &t->layer);
    return fd;
}

/* ---- Listeners. */

static int listener_accept(FaroNetLayer *l, int fd) {
    int got = faro_net_accept_one(fd);
    if (got >= 0) {
        Tls *t = tls_new((Listener *)l);
        faro_net_no_block(got);
        if (!engine_serve(t)) {
            t->state = FAILED;
        }
        faro_net_put_layer(got, &t->layer);
    }
    return got;
}

static void listener_close(FaroNetLayer *l, int fd) {
    (void)l;
    (void)fd;
}

static void listener_free(FaroNetLayer *layer) {
    Listener *l = (Listener *)layer;
    listen_free(&l->on);
    free(l->protocols);
    free(l);
}

int64_t faro_tls_listen(FaroStr host, int64_t port, FaroStr certs, FaroStr key, FaroStr inner_key, bool is_curve, FaroStr protocols) {
    (void)inner_key;
    (void)is_curve;
    if (!engine_is_there()) {
        return -1;
    }
    Listener *l = (Listener *)get_mem(sizeof(Listener));
    atomic_store(&l->layer.refs, 1);
    l->layer.on_accept = listener_accept;
    l->layer.on_close = listener_close;
    l->layer.on_free = listener_free;
    l->protocols = (char *)get_mem(protocols.len + 1u);
    l->protocols_len = protocols.len;
    if (protocols.len > 0u) {
        memcpy(l->protocols, protocols.data, protocols.len);
    }
    int32_t fd = -1;
    int32_t err = 0;
    if (!listen_begin(l, certs, key)) {
        listener_free(&l->layer);
        return -1;
    }
    if (port < 0 || port > 65535 || !faro_net_tcp_listen(host, (int32_t)port, &fd, &err)) {
        say("cannot listen on %.*s:%lld", (int)(host.len < 200u ? host.len : 200u), host.data, (long long)port);
        listener_free(&l->layer);
        return -1;
    }
    faro_net_put_layer(fd, &l->layer);
    return fd;
}
