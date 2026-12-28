/* std/tls on macOS and iOS: Network.framework. It has its own connections and gives no descriptors, so
 * each of them gets a pair of sockets: the program has one end, and a queue of the system carries the
 * bytes between the other end and the connection. */
#include <CoreFoundation/CoreFoundation.h>
#include <Network/Network.h>
#include <Security/Security.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sys/socket.h>
#include <unistd.h>

#define FARO_TLS_BACKEND 1
#include "faro_tls.h"

enum {
    PART = 65536,
    /* How long a connection may go on after the program closed it, and how long the end of the program
     * waits for all of them. */
    LEAVE_S = 30,
    EXIT_MS = 5000
};

/* ---- Blocks in plain C11. Who gets one copies it, with the pointer that it takes along. */

extern void *_NSConcreteStackBlock[];

typedef struct {
    unsigned long reserved;
    unsigned long size;
} BlockInfo;

typedef struct {
    void *isa;
    int flags;
    int reserved;
    void (*run)(void);
    const BlockInfo *info;
    void *with;
} Block;

static const BlockInfo block_info = { 0, sizeof(Block) };

#define BLOCK(f, with) (&(Block){ _NSConcreteStackBlock, 0, 0, (void (*)(void))(f), &block_info, with })

/* ---- Connections. */

typedef struct {
    FaroNetLayer layer;
    /* The program, the system and everything that is under way hold on to it. */
    _Atomic int refs;
    /* All that follows belongs to this queue. */
    dispatch_queue_t queue;
    nw_connection_t to;
    int inner;
    int outer;
    bool is_client;
    bool is_ready;
    bool is_closed;
    bool is_over;
    /* The peer said that nothing more comes. */
    bool in_done;
    /* From the network; those before `at` are with the program. */
    char *in;
    size_t in_at;
    size_t in_len;
    dispatch_source_t reader;
    dispatch_source_t writer;
    dispatch_source_t deadline;
    CFStringRef host;
    CFArrayRef roots;
    char why[200];
    /* `why` says more; anyone may read it then. */
    _Atomic bool is_failed;
} Conn;

/* Connections that the program closed and that still have something to send. */
static _Atomic int leaving;

static void take(Conn *c);
static void give(Conn *c);

static void hold(Conn *c) {
    (void)atomic_fetch_add(&c->refs, 1);
}

static void drop(void *arg) {
    Conn *c = (Conn *)arg;
    if (atomic_fetch_sub(&c->refs, 1) != 1) {
        return;
    }
    (void)close(c->inner);
    if (c->to != NULL) {
        nw_release(c->to);
    }
    if (c->host != NULL) {
        CFRelease(c->host);
    }
    if (c->roots != NULL) {
        CFRelease(c->roots);
    }
    dispatch_release(c->queue);
    free(c->in);
    if (c->is_closed) {
        (void)atomic_fetch_sub(&leaving, 1);
    }
    free(c);
}

/* The first reason counts. */
static void fail(Conn *c, const char *form, const char *more) {
    if (!atomic_load(&c->is_failed)) {
        (void)snprintf(c->why, sizeof(c->why), form, more);
        atomic_store(&c->is_failed, true);
    }
}

static void text_of(CFStringRef s, char *to, size_t cap) {
    if (s == NULL || !CFStringGetCString(s, to, (CFIndex)cap, kCFStringEncodingUTF8)) {
        (void)snprintf(to, cap, "unknown reason");
    }
    if (s != NULL) {
        CFRelease(s);
    }
}

static void explain(Conn *c, nw_error_t error) {
    char text[160] = "it ended";
    if (error != NULL && nw_error_get_error_domain(error) == nw_error_domain_posix) {
        (void)snprintf(text, sizeof(text), "%s", strerror(nw_error_get_error_code(error)));
    } else if (error != NULL && nw_error_get_error_domain(error) == nw_error_domain_dns) {
        (void)snprintf(text, sizeof(text), "no such host");
    } else if (error != NULL) {
        text_of(SecCopyErrorMessageString(nw_error_get_error_code(error), NULL), text, sizeof(text));
    }
    fail(c, c->is_ready ? "%s" : error != NULL && nw_error_get_error_domain(error) == nw_error_domain_tls ? "the handshake failed: %s" : "cannot connect: %s", text);
}

/* A source that rings once and is gone; then `c` goes on. */
static void source_rings(void *arg) {
    dispatch_source_cancel(*(dispatch_source_t *)arg);
}
static void reader_rings(void *arg) {
    source_rings(&((Conn *)arg)->reader);
}
static void writer_rings(void *arg) {
    source_rings(&((Conn *)arg)->writer);
}
static void reader_gone(void *arg) {
    Conn *c = (Conn *)arg;
    dispatch_release(c->reader);
    c->reader = NULL;
    if (!c->is_over) {
        take(c);
    }
    drop(c);
}
static void writer_gone(void *arg) {
    Conn *c = (Conn *)arg;
    dispatch_release(c->writer);
    c->writer = NULL;
    if (!c->is_over) {
        give(c);
    }
    drop(c);
}

static void deadline_rings(void *arg) {
    nw_connection_force_cancel(((Conn *)arg)->to);
}
static void deadline_gone(void *arg) {
    Conn *c = (Conn *)arg;
    dispatch_release(c->deadline);
    c->deadline = NULL;
    drop(c);
}

static dispatch_source_t new_source(Conn *c, dispatch_source_type_t type, uintptr_t handle, dispatch_function_t rings, dispatch_function_t gone) {
    dispatch_source_t s = dispatch_source_create(type, handle, 0, c->queue);
    if (s == NULL) {
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    hold(c);
    dispatch_set_context(s, c);
    dispatch_source_set_event_handler_f(s, rings);
    dispatch_source_set_cancel_handler_f(s, gone);
    return s;
}

static void sent(const Block *b, nw_error_t error) {
    Conn *c = (Conn *)b->with;
    if (error != NULL) {
        explain(c, error);
        nw_connection_cancel(c->to);
    } else if (!c->is_over) {
        take(c);
    }
    drop(c);
}

/* From the program to the network. */
static void take(Conn *c) {
    static _Thread_local char part[PART];
    int64_t n = faro_net_recv_some(c->inner, part, sizeof(part));
    if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
        c->reader = new_source(c, DISPATCH_SOURCE_TYPE_READ, (uintptr_t)c->inner, reader_rings, reader_gone);
        dispatch_resume(c->reader);
        return;
    }
    if (n <= 0) {
        /* Everything before has left. The system cannot end one direction of TLS alone, so the answer to
         * what was said may be lost, which has to be an error for the one who waits for it. */
        if (!c->in_done) {
            fail(c, "%s", "the program ended the connection");
        }
        nw_connection_cancel(c->to);
        return;
    }
    hold(c);
    dispatch_data_t data = dispatch_data_create(part, (size_t)n, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
    nw_connection_send(c->to, data, NW_CONNECTION_DEFAULT_STREAM_CONTEXT, false, (nw_connection_send_completion_t)(void *)BLOCK(sent, c));
    dispatch_release(data);
}

static void got(const Block *b, dispatch_data_t content, nw_content_context_t context, bool is_complete, nw_error_t error) {
    Conn *c = (Conn *)b->with;
    (void)context;
    if (content != NULL) {
        const void *bytes = NULL;
        size_t len = 0u;
        dispatch_data_t map = dispatch_data_create_map(content, &bytes, &len);
        memcpy(c->in, bytes, len);
        c->in_at = 0u;
        c->in_len = len;
        dispatch_release(map);
    }
    if (error != NULL) {
        explain(c, error);
    }
    c->in_done = is_complete || error != NULL;
    if (!c->is_over) {
        give(c);
    }
    drop(c);
}

/* From the network to the program. */
static void give(Conn *c) {
    while (c->in_at < c->in_len) {
        int64_t n = faro_net_send_some(c->inner, c->in + c->in_at, c->in_len - c->in_at);
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            c->writer = new_source(c, DISPATCH_SOURCE_TYPE_WRITE, (uintptr_t)c->inner, writer_rings, writer_gone);
            dispatch_resume(c->writer);
            return;
        }
        /* If the program reads no more, the rest is for nobody. */
        c->in_at = n < 0 ? c->in_len : c->in_at + (size_t)n;
    }
    if (c->in_done) {
        (void)shutdown(c->inner, SHUT_WR);
        return;
    }
    hold(c);
    nw_connection_receive(c->to, 1, PART, (nw_connection_receive_completion_t)(void *)BLOCK(got, c));
}

static void state_changed(const Block *b, nw_connection_state_t state, nw_error_t error) {
    Conn *c = (Conn *)b->with;
    if (state == nw_connection_state_ready && !c->is_ready) {
        c->is_ready = true;
        if (c->is_client) {
            (void)faro_net_send_some(c->inner, "k", 1u);
        }
        take(c);
        give(c);
    } else if (state == nw_connection_state_waiting || state == nw_connection_state_failed) {
        /* It waits for a better network; the program does not. */
        explain(c, error);
        nw_connection_cancel(c->to);
    } else if (state == nw_connection_state_cancelled) {
        c->is_over = true;
        (void)shutdown(c->inner, SHUT_RDWR);
        for (dispatch_source_t s = c->reader; s != NULL; s = NULL) {
            dispatch_source_cancel(s);
        }
        for (dispatch_source_t s = c->writer; s != NULL; s = NULL) {
            dispatch_source_cancel(s);
        }
        for (dispatch_source_t s = c->deadline; s != NULL; s = NULL) {
            dispatch_source_cancel(s);
        }
        /* The system lets go of the block, and of what it takes along. */
        nw_connection_set_state_changed_handler(c->to, NULL);
        drop(c);
    }
}

static int64_t conn_read(FaroNetLayer *l, int fd, char *buf, size_t len) {
    Conn *c = (Conn *)l;
    int64_t n = 0;
    do {
        n = faro_net_recv_some(fd, buf, len);
    } while (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) && faro_net_wait(fd, false));
    if (n == 0 && atomic_load(&c->is_failed)) {
        errno = ECONNRESET;
        return -1;
    }
    return n;
}

static void closed(void *arg) {
    Conn *c = (Conn *)arg;
    c->is_closed = true;
    if (!c->is_ready) {
        nw_connection_force_cancel(c->to);
    } else if (!c->is_over) {
        c->deadline = new_source(c, DISPATCH_SOURCE_TYPE_TIMER, 0u, deadline_rings, deadline_gone);
        dispatch_source_set_timer(c->deadline, dispatch_time(DISPATCH_TIME_NOW, (int64_t)LEAVE_S * (int64_t)NSEC_PER_SEC), DISPATCH_TIME_FOREVER, NSEC_PER_SEC);
        dispatch_resume(c->deadline);
    }
    drop(c);
}

/* What the program wrote before it ends still has to leave. */
static void wait_for_leaving(void) {
    for (int i = 0; i < EXIT_MS && atomic_load(&leaving) > 0; i += 1) {
        (void)usleep(1000);
    }
}

static void wait_at_exit(void) {
    (void)atexit(wait_for_leaving);
}

static void conn_close(FaroNetLayer *l, int fd) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    Conn *c = (Conn *)l;
    (void)fd;
    (void)pthread_once(&once, wait_at_exit);
    (void)atomic_fetch_add(&leaving, 1);
    hold(c);
    dispatch_async_f(c->queue, c, closed);
}

static void conn_free(FaroNetLayer *l) {
    drop(l);
}

/* A pair of sockets that do not stop a thread, that no other program gets, and that send no signals. */
static bool new_pair(int type, int fds[2]) {
    if (socketpair(AF_UNIX, type, 0, fds) != 0) {
        say("%s", strerror(errno));
        return false;
    }
    for (int i = 0; i < 2; i += 1) {
        int yes = 1;
        int size = 2 * PART;
        (void)fcntl(fds[i], F_SETFD, FD_CLOEXEC);
        faro_net_no_block(fds[i]);
        (void)setsockopt(fds[i], SOL_SOCKET, SO_NOSIGPIPE, &yes, (socklen_t)sizeof(yes));
        (void)setsockopt(fds[i], SOL_SOCKET, SO_SNDBUF, &size, (socklen_t)sizeof(size));
    }
    return true;
}

static Conn *new_conn(void) {
    int fds[2];
    if (!new_pair(SOCK_STREAM, fds)) {
        return NULL;
    }
    Conn *c = (Conn *)get_mem(sizeof(Conn));
    c->in = (char *)get_mem(PART);
    atomic_store(&c->refs, 1);
    atomic_store(&c->layer.refs, 1);
    c->layer.on_read = conn_read;
    c->layer.on_close = conn_close;
    c->layer.on_free = conn_free;
    c->inner = fds[0];
    c->outer = fds[1];
    c->queue = dispatch_queue_create("faro.tls", DISPATCH_QUEUE_SERIAL);
    return c;
}

/* Takes over `to`. */
static void start_conn(Conn *c, nw_connection_t to) {
    c->to = to;
    hold(c); /* until it is cancelled */
    nw_connection_set_queue(to, c->queue);
    nw_connection_set_state_changed_handler(to, (nw_connection_state_changed_handler_t)(void *)BLOCK(state_changed, c));
    nw_connection_start(to);
}

/* ---- Certificates. */

static CFDataRef to_data(FaroStr s) {
    return CFDataCreate(NULL, (const uint8_t *)s.data, (CFIndex)s.len);
}

/* NULL if one cannot be read. */
static CFMutableArrayRef read_certs(FaroStr der) {
    CFMutableArrayRef list = CFArrayCreateMutable(NULL, 0, &kCFTypeArrayCallBacks);
    size_t at = 0u;
    while (at < der.len) {
        FaroStr one = { der.data + at, der_len((const uint8_t *)der.data + at, der.len - at), false };
        CFDataRef data = to_data(one);
        SecCertificateRef cert = SecCertificateCreateWithData(NULL, data);
        CFRelease(data);
        if (cert == NULL) {
            CFRelease(list);
            return NULL;
        }
        CFArrayAppendValue(list, cert);
        CFRelease(cert);
        at += one.len;
    }
    return list;
}

static void answer(const void *block, bool is_good) {
    ((void (*)(const void *, bool))((const Block *)block)->run)(block, is_good);
}

static void check_cert(const Block *b, sec_protocol_metadata_t metadata, sec_trust_t given, const void *complete) {
    Conn *c = (Conn *)b->with;
    (void)metadata;
    SecTrustRef trust = sec_trust_copy_ref(given);
    SecPolicyRef policy = SecPolicyCreateSSL(true, c->host);
    CFErrorRef error = NULL;
    bool is_good = SecTrustSetPolicies(trust, policy) == errSecSuccess;
    if (is_good && c->roots != NULL) {
        /* These, and those of the system. */
        is_good = SecTrustSetAnchorCertificates(trust, c->roots) == errSecSuccess && SecTrustSetAnchorCertificatesOnly(trust, false) == errSecSuccess;
    }
    is_good = is_good && SecTrustEvaluateWithError(trust, &error);
    if (!is_good) {
        char text[160];
        text_of(error == NULL ? NULL : CFErrorCopyDescription(error), text, sizeof(text));
        fail(c, "the certificate is not good: %s", text);
    }
    if (error != NULL) {
        CFRelease(error);
    }
    CFRelease(policy);
    CFRelease(trust);
    answer(complete, is_good);
}

static void add_protocols(sec_protocol_options_t options, const char *names, size_t len) {
    for (size_t at = 0u; at < len; at += (size_t)(uint8_t)names[at] + 1u) {
        char name[256];
        size_t n = (uint8_t)names[at];
        n = n < len - at ? n : len - at - 1u;
        memcpy(name, names + at + 1u, n);
        name[n] = '\0';
        sec_protocol_options_add_tls_application_protocol(options, name);
    }
}

typedef struct {
    Conn *client;
    sec_identity_t identity;
    FaroStr protocols;
} Setup;

static void set_up_tls(const Block *b, nw_protocol_options_t tls) {
    const Setup *with = (const Setup *)b->with;
    sec_protocol_options_t options = nw_tls_copy_sec_protocol_options(tls);
    sec_protocol_options_set_min_tls_protocol_version(options, tls_protocol_version_TLSv12);
    add_protocols(options, with->protocols.data, with->protocols.len);
    /* A connection that goes on where an earlier one was would not look at the certificate again. */
    sec_protocol_options_set_tls_resumption_enabled(options, false);
    sec_protocol_options_set_tls_tickets_enabled(options, false);
    if (with->client != NULL) {
        sec_protocol_options_set_verify_block(options, (sec_protocol_verify_t)(void *)BLOCK(check_cert, with->client), with->client->queue);
    } else {
        sec_protocol_options_set_local_identity(options, with->identity);
    }
    sec_release(options);
}

static nw_parameters_t new_parameters(Setup *with) {
    nw_parameters_t made = nw_parameters_create_secure_tcp((nw_parameters_configure_protocol_block_t)(void *)BLOCK(set_up_tls, with), NW_PARAMETERS_DEFAULT_CONFIGURATION);
    nw_parameters_set_prefer_no_proxy(made, true);
    return made;
}

static bool to_text(FaroStr s, char *to, size_t cap) {
    if (s.len == 0u || s.len >= cap || memchr(s.data, 0, s.len) != NULL) {
        say("this is no name of a host");
        return false;
    }
    memcpy(to, s.data, s.len);
    to[s.len] = '\0';
    return true;
}

int64_t faro_tls_connect(FaroStr host, int64_t port, FaroStr roots, FaroStr protocols) {
    char name[256];
    char number[8];
    if (!to_text(host, name, sizeof(name))) {
        return -1;
    }
    if (port < 1 || port > 65535) {
        say("cannot connect to %s:%lld: there is no such port", name, (long long)port);
        return -1;
    }
    (void)snprintf(number, sizeof(number), "%d", (int)port);
    Conn *c = new_conn();
    if (c == NULL) {
        return -1;
    }
    c->is_client = true;
    c->host = CFStringCreateWithCString(NULL, name, kCFStringEncodingUTF8);
    c->roots = roots.len == 0u ? NULL : read_certs(roots);
    if (c->host == NULL || (roots.len > 0u && c->roots == NULL)) {
        say(c->host == NULL ? "this is no name of a host" : "a certificate to trust cannot be read");
        (void)close(c->outer);
        drop(c);
        return -1;
    }
    Setup with = { c, NULL, protocols };
    nw_parameters_t parameters = new_parameters(&with);
    nw_endpoint_t endpoint = nw_endpoint_create_host(name, number);
    int fd = c->outer;
    int32_t err = 0;
    start_conn(c, nw_connection_create(endpoint, parameters));
    nw_release(endpoint);
    nw_release(parameters);
    (void)faro_net_tcp_set_timeout_ms(fd, SHAKE_MS, &err);
    char ready = 0;
    int64_t n = conn_read(&c->layer, fd, &ready, 1u);
    if (n != 1) {
        const char *why = atomic_load(&c->is_failed) ? c->why : "the handshake took too long";
        static const char no_way[] = "cannot connect: ";
        if (strncmp(why, no_way, sizeof(no_way) - 1u) == 0) {
            say("cannot connect to %s:%s: %s", name, number, why + sizeof(no_way) - 1u);
        } else {
            say("%s", why);
        }
        conn_close(&c->layer, fd);
        drop(c);
        (void)close(fd);
        return -1;
    }
    (void)faro_net_tcp_set_timeout_ms(fd, 0, &err);
    faro_net_put_layer(fd, &c->layer);
    return fd;
}

/* ---- Listeners. */

typedef struct {
    FaroNetLayer layer;
    _Atomic int refs;
    dispatch_queue_t queue;
    nw_listener_t from;
    dispatch_semaphore_t started;
    /* Connections go through here, as pointers. */
    int inner;
    bool is_up;
    char why[160];
} Listener;

static void listener_drop(Listener *l) {
    if (atomic_fetch_sub(&l->refs, 1) == 1) {
        (void)close(l->inner);
        nw_release(l->from);
        dispatch_release(l->started);
        dispatch_release(l->queue);
        free(l);
    }
}

static void forget_conn(Conn *c) {
    conn_close(&c->layer, c->outer);
    (void)close(c->outer);
    drop(c);
}

static void came(const Block *b, nw_connection_t to) {
    Listener *l = (Listener *)b->with;
    Conn *c = new_conn();
    if (c == NULL) {
        nw_connection_force_cancel(to);
        return;
    }
    nw_retain(to);
    start_conn(c, to);
    if (faro_net_send_some(l->inner, (const char *)&c, sizeof(c)) != (int64_t)sizeof(c)) {
        forget_conn(c);
    }
}

static void listener_changed(const Block *b, nw_listener_state_t state, nw_error_t error) {
    Listener *l = (Listener *)b->with;
    if (state == nw_listener_state_ready) {
        l->is_up = true;
        dispatch_semaphore_signal(l->started);
    } else if (state == nw_listener_state_failed || state == nw_listener_state_waiting) {
        (void)snprintf(l->why, sizeof(l->why), "%s", error != NULL && nw_error_get_error_domain(error) == nw_error_domain_posix ? strerror(nw_error_get_error_code(error)) : "the system does not allow it");
        nw_listener_cancel(l->from);
        dispatch_semaphore_signal(l->started);
    } else if (state == nw_listener_state_cancelled) {
        nw_listener_set_state_changed_handler(l->from, NULL);
        nw_listener_set_new_connection_handler(l->from, NULL);
        listener_drop(l);
    }
}

static int listener_accept(FaroNetLayer *layer, int fd) {
    Conn *c = NULL;
    int64_t n = 0;
    (void)layer;
    do {
        n = faro_net_recv_some(fd, (char *)&c, sizeof(c));
    } while (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) && faro_net_wait(fd, false));
    if (n != (int64_t)sizeof(c)) {
        errno = n < 0 ? errno : EBADF;
        return -1;
    }
    faro_net_put_layer(c->outer, &c->layer);
    return c->outer;
}

static int32_t listener_port(FaroNetLayer *layer) {
    return (int32_t)nw_listener_get_port(((Listener *)layer)->from);
}

static void listener_close(FaroNetLayer *layer, int fd) {
    Listener *l = (Listener *)layer;
    Conn *c = NULL;
    nw_listener_cancel(l->from);
    (void)shutdown(l->inner, SHUT_RDWR);
    /* Nobody will ask for those that wait. */
    while (faro_net_recv_some(fd, (char *)&c, sizeof(c)) == (int64_t)sizeof(c)) {
        forget_conn(c);
    }
}

static void listener_free(FaroNetLayer *layer) {
    listener_drop((Listener *)layer);
}

static bool is_same_key(SecCertificateRef cert, SecKeyRef key) {
    SecKeyRef a = SecCertificateCopyKey(cert);
    SecKeyRef b = SecKeyCopyPublicKey(key);
    CFDataRef a_data = a == NULL ? NULL : SecKeyCopyExternalRepresentation(a, NULL);
    CFDataRef b_data = b == NULL ? NULL : SecKeyCopyExternalRepresentation(b, NULL);
    bool is_same = a_data != NULL && b_data != NULL && CFEqual(a_data, b_data);
    CFTypeRef used[] = { a, b, a_data, b_data };
    for (size_t i = 0u; i < sizeof(used) / sizeof(used[0]); i += 1u) {
        if (used[i] != NULL) {
            CFRelease(used[i]);
        }
    }
    return is_same;
}

static sec_identity_t read_identity(FaroStr certs, FaroStr inner_key, bool is_curve) {
    CFMutableArrayRef chain = read_certs(certs);
    if (chain == NULL) {
        say("the certificate cannot be used");
        return NULL;
    }
    const void *names[] = { kSecAttrKeyType, kSecAttrKeyClass };
    const void *values[] = { is_curve ? kSecAttrKeyTypeECSECPrimeRandom : kSecAttrKeyTypeRSA, kSecAttrKeyClassPrivate };
    CFDictionaryRef kind = CFDictionaryCreate(NULL, names, values, 2, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFDataRef data = to_data(inner_key);
    SecKeyRef key = SecKeyCreateWithData(data, kind, NULL);
    SecCertificateRef first = (SecCertificateRef)(uintptr_t)CFArrayGetValueAtIndex(chain, 0);
    /* In every version since macOS 10.12 and iOS 11, but only in the headers of late. */
    SecIdentityRef (*create)(CFAllocatorRef, SecCertificateRef, SecKeyRef) = NULL;
    void *found = dlsym(RTLD_DEFAULT, "SecIdentityCreate");
    memcpy(&create, &found, sizeof(found));
    SecIdentityRef both = NULL;
    sec_identity_t made = NULL;
    if (key == NULL) {
        say("the key cannot be used");
    } else if (!is_same_key(first, key)) {
        say("the key belongs to another certificate");
    } else if (create != NULL) {
        both = create(NULL, first, key);
    }
    if (both != NULL) {
        CFArrayRemoveValueAtIndex(chain, 0);
        made = sec_identity_create_with_certificates(both, chain);
        CFRelease(both);
    }
    if (made == NULL && last_error[0] == '\0') {
        say("the system does not take the key");
    }
    if (key != NULL) {
        CFRelease(key);
    }
    CFRelease(data);
    CFRelease(kind);
    CFRelease(chain);
    return made;
}

int64_t faro_tls_listen(FaroStr host, int64_t port, FaroStr certs, FaroStr key, FaroStr inner_key, bool is_curve, FaroStr protocols) {
    char name[256];
    char number[8];
    int fds[2];
    (void)key;
    last_error[0] = '\0';
    if (!to_text(host, name, sizeof(name))) {
        return -1;
    }
    if (port < 0 || port > 65535) {
        say("cannot listen on %s:%lld: there is no such port", name, (long long)port);
        return -1;
    }
    (void)snprintf(number, sizeof(number), "%d", (int)port);
    sec_identity_t identity = read_identity(certs, inner_key, is_curve);
    if (identity == NULL) {
        return -1;
    }
    Setup with = { NULL, identity, protocols };
    nw_parameters_t parameters = new_parameters(&with);
    sec_release(identity);
    nw_endpoint_t local = nw_endpoint_create_host(name, number);
    nw_parameters_set_local_endpoint(parameters, local);
    nw_parameters_set_reuse_local_address(parameters, true);
    nw_release(local);
    nw_listener_t from = nw_listener_create(parameters);
    nw_release(parameters);
    if (from == NULL || !new_pair(SOCK_DGRAM, fds)) {
        if (from != NULL) {
            nw_release(from);
        }
        say("cannot listen on %s:%s", name, number);
        return -1;
    }
    Listener *l = (Listener *)get_mem(sizeof(Listener));
    atomic_store(&l->layer.refs, 1);
    atomic_store(&l->refs, 3); /* the program, the system, and this function */
    l->layer.on_accept = listener_accept;
    l->layer.on_port = listener_port;
    l->layer.on_close = listener_close;
    l->layer.on_free = listener_free;
    l->from = from;
    l->inner = fds[0];
    l->started = dispatch_semaphore_create(0);
    l->queue = dispatch_queue_create("faro.tls.listen", DISPATCH_QUEUE_SERIAL);
    nw_listener_set_queue(from, l->queue);
    nw_listener_set_state_changed_handler(from, (nw_listener_state_changed_handler_t)(void *)BLOCK(listener_changed, l));
    nw_listener_set_new_connection_handler(from, (nw_listener_new_connection_handler_t)(void *)BLOCK(came, l));
    nw_listener_start(from);
    bool has_answer = dispatch_semaphore_wait(l->started, dispatch_time(DISPATCH_TIME_NOW, (int64_t)SHAKE_MS * 1000000)) == 0;
    if (!has_answer) {
        nw_listener_cancel(from);
    }
    int64_t made = -1;
    if (has_answer && l->is_up) {
        faro_net_put_layer(fds[1], &l->layer);
        made = fds[1];
    } else {
        say("cannot listen on %s:%s: %s", name, number, has_answer ? l->why : "the system does not answer");
        (void)close(fds[1]);
        listener_drop(l);
    }
    listener_drop(l);
    return made;
}
