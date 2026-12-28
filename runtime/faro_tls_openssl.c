/* std/tls on Linux and the BSDs: the OpenSSL of the system, found when a program first needs it. So the
 * compiler needs no headers of it, and a program runs with version 1.1.1 and all later ones. */
#if defined(__linux__) && !defined(_DEFAULT_SOURCE)
#define _DEFAULT_SOURCE 1
#endif

#include <dlfcn.h>
#include <stdbool.h>

typedef struct {
    void *ssl;
    /* They belong to `ssl`. */
    void *in;
    void *out;
} Engine;

typedef struct {
    void *ctx;
} Listening;

#include "faro_tls_core.h"

#ifndef FARO_TLS_LIBS
#define FARO_TLS_LIBS "libssl.so.3", "libssl.so.4", "libssl.so", "libssl.so.1.1"
#endif

/* The functions, with their types in OpenSSL. Structures are `void *` here. */
#define SSL_FUNCTIONS(F) \
    F(const void *, TLS_client_method, (void)) \
    F(const void *, TLS_server_method, (void)) \
    F(void *, SSL_CTX_new, (const void *)) \
    F(void, SSL_CTX_free, (void *)) \
    F(long, SSL_CTX_ctrl, (void *, int, long, void *)) \
    F(void, SSL_CTX_set_verify, (void *, int, void *)) \
    F(int, SSL_CTX_set_default_verify_paths, (void *)) \
    F(void *, SSL_CTX_get_cert_store, (const void *)) \
    F(int, SSL_CTX_use_certificate, (void *, void *)) \
    F(int, SSL_CTX_use_PrivateKey, (void *, void *)) \
    F(int, SSL_CTX_check_private_key, (const void *)) \
    F(void, SSL_CTX_set_alpn_select_cb, (void *, int (*)(void *, const unsigned char **, unsigned char *, const unsigned char *, unsigned, void *), void *)) \
    F(int, SSL_CTX_set_num_tickets, (void *, size_t)) \
    F(int, SSL_select_next_proto, (unsigned char **, unsigned char *, const unsigned char *, unsigned, const unsigned char *, unsigned)) \
    F(void *, SSL_new, (void *)) \
    F(void, SSL_free, (void *)) \
    F(void, SSL_set_bio, (void *, void *, void *)) \
    F(void, SSL_set_connect_state, (void *)) \
    F(void, SSL_set_accept_state, (void *)) \
    F(int, SSL_set_alpn_protos, (void *, const unsigned char *, unsigned)) \
    F(long, SSL_ctrl, (void *, int, long, void *)) \
    F(void *, SSL_get0_param, (void *)) \
    F(int, SSL_do_handshake, (void *)) \
    F(int, SSL_read, (void *, void *, int)) \
    F(int, SSL_write, (void *, const void *, int)) \
    F(int, SSL_shutdown, (void *)) \
    F(int, SSL_get_error, (const void *, int)) \
    F(long, SSL_get_verify_result, (const void *)) \
    F(int, X509_VERIFY_PARAM_set1_host, (void *, const char *, size_t)) \
    F(int, X509_VERIFY_PARAM_set1_ip_asc, (void *, const char *)) \
    F(void, X509_VERIFY_PARAM_set_hostflags, (void *, unsigned)) \
    F(const char *, X509_verify_cert_error_string, (long)) \
    F(int, X509_STORE_add_cert, (void *, void *)) \
    F(void *, d2i_X509, (void **, const unsigned char **, long)) \
    F(void, X509_free, (void *)) \
    F(void *, d2i_AutoPrivateKey, (void **, const unsigned char **, long)) \
    F(void, EVP_PKEY_free, (void *)) \
    F(void *, BIO_new, (const void *)) \
    F(const void *, BIO_s_mem, (void)) \
    F(int, BIO_read, (void *, void *, int)) \
    F(int, BIO_write, (void *, const void *, int)) \
    F(size_t, BIO_ctrl_pending, (void *)) \
    F(unsigned long, ERR_get_error, (void)) \
    F(void, ERR_clear_error, (void)) \
    F(const char *, ERR_reason_error_string, (unsigned long))

static struct {
#define AS_FIELD(ret, name, args) ret(*name) args;
    SSL_FUNCTIONS(AS_FIELD)
} ossl;

/* Numbers of its headers, which stay the same for good. */
enum {
    CTRL_SET_MIN_VERSION = 123,
    CTRL_ADD_CHAIN_CERT = 14,
    CTRL_SET_HOSTNAME = 55,
    VERSION_1_2 = 0x0303,
    VERIFY_PEER = 1,
    NO_PARTIAL_WILDCARDS = 4,
    ERROR_WANT_READ = 2,
    ERROR_ZERO_RETURN = 6,
    ALPN_OK = 0,
    ALPN_NONE = 3
};

static pthread_once_t load_once = PTHREAD_ONCE_INIT;
static const char *load_missing = "";
/* For clients that trust only what the system trusts. */
static void *plain_ctx;

static void *new_client_ctx(void) {
    void *ctx = ossl.SSL_CTX_new(ossl.TLS_client_method());
    if (ctx != NULL) {
        (void)ossl.SSL_CTX_ctrl(ctx, CTRL_SET_MIN_VERSION, VERSION_1_2, NULL);
        ossl.SSL_CTX_set_verify(ctx, VERIFY_PEER, NULL);
        (void)ossl.SSL_CTX_set_default_verify_paths(ctx);
        ossl.ERR_clear_error();
    }
    return ctx;
}

static void load(void) {
    static const char *const names[] = { FARO_TLS_LIBS };
    void *lib = NULL;
    for (size_t i = 0u; i < sizeof(names) / sizeof(names[0]) && lib == NULL; i += 1u) {
        lib = dlopen(names[i], RTLD_NOW | RTLD_LOCAL);
    }
    if (lib == NULL) {
        load_missing = NULL;
        return;
    }
    void *found = NULL;
#define AS_LOOKUP(ret, name, args) \
    found = dlsym(lib, #name); \
    if (found == NULL) { \
        load_missing = #name; \
        return; \
    } \
    memcpy(&ossl.name, &found, sizeof(found));
    SSL_FUNCTIONS(AS_LOOKUP)
    plain_ctx = new_client_ctx();
}

static bool engine_is_there(void) {
    (void)pthread_once(&load_once, load);
    if (load_missing == NULL) {
        say("TLS needs OpenSSL, which is not installed; the package is libssl3 on Debian, Ubuntu and Alpine, openssl-libs on Fedora, openssl on Arch");
    } else if (load_missing[0] != '\0') {
        say("the OpenSSL of this system is too old: it has no %s", load_missing);
    }
    return load_missing != NULL && load_missing[0] == '\0';
}

static void explain(char *why, size_t len, const char *instead) {
    const char *text = ossl.ERR_reason_error_string(ossl.ERR_get_error());
    (void)snprintf(why, len, "%s", text == NULL ? instead : text);
    ossl.ERR_clear_error();
}

static bool give_ssl(Tls *t, void *ctx) {
    Engine *e = &t->engine;
    e->ssl = ctx == NULL ? NULL : ossl.SSL_new(ctx);
    if (e->ssl == NULL) {
        explain(t->why, sizeof(t->why), "OpenSSL gave no connection");
        return false;
    }
    e->in = ossl.BIO_new(ossl.BIO_s_mem());
    e->out = ossl.BIO_new(ossl.BIO_s_mem());
    if (e->in == NULL || e->out == NULL) {
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    ossl.SSL_set_bio(e->ssl, e->in, e->out);
    return true;
}

static bool engine_begin(Tls *t, FaroStr host, FaroStr roots, FaroStr protocols) {
    void *ctx = plain_ctx;
    if (roots.len > 0u) {
        ctx = new_client_ctx();
        const unsigned char *at = (const unsigned char *)roots.data;
        const unsigned char *end = at + roots.len;
        while (ctx != NULL && at < end) {
            void *cert = ossl.d2i_X509(NULL, &at, (long)(end - at));
            if (cert == NULL) {
                explain(t->why, sizeof(t->why), "a certificate to trust cannot be read");
                ossl.SSL_CTX_free(ctx);
                return false;
            }
            (void)ossl.X509_STORE_add_cert(ossl.SSL_CTX_get_cert_store(ctx), cert);
            ossl.X509_free(cert);
        }
    }
    bool is_ok = give_ssl(t, ctx);
    if (roots.len > 0u && ctx != NULL) {
        ossl.SSL_CTX_free(ctx); /* the connection holds on to it */
    }
    if (!is_ok) {
        return false;
    }
    void *ssl = t->engine.ssl;
    char name[256];
    if (host.len >= sizeof(name)) {
        (void)snprintf(t->why, sizeof(t->why), "the name of the server is too long");
        return false;
    }
    memcpy(name, host.data, host.len);
    name[host.len] = '\0';
    void *param = ossl.SSL_get0_param(ssl);
    if (ossl.X509_VERIFY_PARAM_set1_ip_asc(param, name) != 1) {
        ossl.ERR_clear_error();
        ossl.X509_VERIFY_PARAM_set_hostflags(param, NO_PARTIAL_WILDCARDS);
        if (ossl.X509_VERIFY_PARAM_set1_host(param, name, 0u) != 1 || ossl.SSL_ctrl(ssl, CTRL_SET_HOSTNAME, 0, name) != 1) {
            explain(t->why, sizeof(t->why), "the name of the server is not valid");
            return false;
        }
    }
    if (protocols.len > 0u) {
        (void)ossl.SSL_set_alpn_protos(ssl, (const unsigned char *)protocols.data, (unsigned)protocols.len);
    }
    ossl.SSL_set_connect_state(ssl);
    return true;
}

static bool engine_serve(Tls *t) {
    if (!give_ssl(t, t->from->on.ctx)) {
        return false;
    }
    ossl.SSL_set_accept_state(t->engine.ssl);
    return true;
}

static void feed(Tls *t) {
    if (t->in.at < t->in.len) {
        (void)ossl.BIO_write(t->engine.in, t->in.data + t->in.at, (int)(t->in.len - t->in.at));
        t->in.at = t->in.len;
    }
}

static void collect(Tls *t) {
    for (size_t n = ossl.BIO_ctrl_pending(t->engine.out); n > 0u; n = ossl.BIO_ctrl_pending(t->engine.out)) {
        n = n < RECORD ? n : RECORD;
        int got = ossl.BIO_read(t->engine.out, bytes_room(&t->out, n), (int)n);
        if (got <= 0) {
            return;
        }
        t->out.len += (size_t)got;
    }
}

static int engine_shake(Tls *t) {
    void *ssl = t->engine.ssl;
    feed(t);
    ossl.ERR_clear_error();
    int done = ossl.SSL_do_handshake(ssl);
    int err = done == 1 ? 0 : ossl.SSL_get_error(ssl, done);
    collect(t);
    if (done == 1) {
        return 1;
    }
    if (err == ERROR_WANT_READ) {
        return 0;
    }
    long bad = t->from == NULL ? ossl.SSL_get_verify_result(ssl) : 0;
    if (bad != 0) {
        (void)snprintf(t->why, sizeof(t->why), "the certificate is not good: %s", ossl.X509_verify_cert_error_string(bad));
        ossl.ERR_clear_error();
    } else {
        explain(t->why, sizeof(t->why), "the handshake failed");
    }
    return -1;
}

static int64_t engine_take(Tls *t, char *buf, size_t len) {
    void *ssl = t->engine.ssl;
    feed(t);
    ossl.ERR_clear_error();
    int n = ossl.SSL_read(ssl, buf, len > 0x40000000u ? 0x40000000 : (int)len);
    int err = n > 0 ? 0 : ossl.SSL_get_error(ssl, n);
    collect(t);
    if (n > 0) {
        return n;
    }
    ossl.ERR_clear_error();
    return err == ERROR_ZERO_RETURN ? 0 : err == ERROR_WANT_READ ? -1 : -2;
}

static bool engine_put(Tls *t, const char *buf, size_t len) {
    ossl.ERR_clear_error();
    int n = ossl.SSL_write(t->engine.ssl, buf, (int)len);
    collect(t);
    return n == (int)len;
}

static void engine_bye(Tls *t) {
    ossl.ERR_clear_error();
    (void)ossl.SSL_shutdown(t->engine.ssl);
    collect(t);
}

static void engine_free(Engine *e) {
    if (e->ssl != NULL) {
        ossl.SSL_free(e->ssl);
    }
}

static int choose_protocol(void *ssl, const unsigned char **out, unsigned char *out_len, const unsigned char *in, unsigned in_len, void *arg) {
    (void)ssl;
    const Listener *l = (const Listener *)arg;
    unsigned char *chosen = NULL;
    if (l->protocols_len == 0u || ossl.SSL_select_next_proto(&chosen, out_len, (const unsigned char *)l->protocols, (unsigned)l->protocols_len, in, in_len) != 1) {
        return ALPN_NONE;
    }
    *out = chosen;
    return ALPN_OK;
}

static bool listen_begin(Listener *l, FaroStr certs, FaroStr key) {
    void *ctx = ossl.SSL_CTX_new(ossl.TLS_server_method());
    l->on.ctx = ctx;
    if (ctx == NULL) {
        explain(last_error, sizeof(last_error), "OpenSSL gave no listener");
        return false;
    }
    (void)ossl.SSL_CTX_ctrl(ctx, CTRL_SET_MIN_VERSION, VERSION_1_2, NULL);
    /* Data that a client never reads would make the end of its connection an error. */
    (void)ossl.SSL_CTX_set_num_tickets(ctx, 0u);
    ossl.SSL_CTX_set_alpn_select_cb(ctx, choose_protocol, l);
    const unsigned char *at = (const unsigned char *)certs.data;
    const unsigned char *end = at + certs.len;
    bool is_first = true;
    while (at < end) {
        void *cert = ossl.d2i_X509(NULL, &at, (long)(end - at));
        bool is_ok = cert != NULL && (is_first ? ossl.SSL_CTX_use_certificate(ctx, cert) == 1 : ossl.SSL_CTX_ctrl(ctx, CTRL_ADD_CHAIN_CERT, 0, cert) == 1);
        if (cert != NULL && (is_first || !is_ok)) {
            ossl.X509_free(cert); /* one of the chain belongs to `ctx` now */
        }
        if (!is_ok) {
            explain(last_error, sizeof(last_error), "the certificate cannot be used");
            return false;
        }
        is_first = false;
    }
    at = (const unsigned char *)key.data;
    void *made = ossl.d2i_AutoPrivateKey(NULL, &at, (long)key.len);
    bool is_ok = made != NULL && ossl.SSL_CTX_use_PrivateKey(ctx, made) == 1 && ossl.SSL_CTX_check_private_key(ctx) == 1;
    if (!is_ok) {
        explain(last_error, sizeof(last_error), "the key cannot be used");
    }
    if (made != NULL) {
        ossl.EVP_PKEY_free(made);
    }
    return is_ok;
}

static void listen_free(Listening *on) {
    if (on->ctx != NULL) {
        ossl.SSL_CTX_free(on->ctx);
    }
}
