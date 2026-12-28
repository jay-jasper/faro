/* What std/tls needs from an operating system: TLS as the system brings it. `faroc build` adds the file
 * faro_tls_<name>.c of the target to a program that uses std/tls. */
#ifndef FARO_TLS_H
#define FARO_TLS_H

#include "faro_rt.h"

/* A connection whose certificate is good for `host`, or -1. `roots` are more certificates to trust: DER,
 * one after the other. `protocols` is what ALPN offers, each name after a byte with its length. */
int64_t faro_tls_connect(FaroStr host, int64_t port, FaroStr roots, FaroStr protocols);

/* A listener, or -1. `certs` begins with the one of the server. The key is there as PKCS #8, and as what
 * is inside of that: PKCS #1 for RSA, or the point and the number of an elliptic curve. The handshake of
 * a connection is part of its first read or write. */
int64_t faro_tls_listen(FaroStr host, int64_t port, FaroStr certs, FaroStr key, FaroStr inner_key, bool is_curve, FaroStr protocols);

/* Why the last call on this thread gave -1. */
FaroStr faro_tls_error(void);

#ifdef FARO_TLS_BACKEND
/* ---- For the files of the systems. */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* How long the peer may take for the handshake, in milliseconds. */
#define SHAKE_MS 30000

static _Thread_local char last_error[256];

__attribute__((format(printf, 1, 2))) static void say(const char *form, ...) {
    va_list args;
    va_start(args, form);
    (void)vsnprintf(last_error, sizeof(last_error), form, args);
    va_end(args);
}

FaroStr faro_tls_error(void) {
    return faro_str_from_bytes(last_error, strlen(last_error));
}

static void *get_mem(size_t size) {
    void *p = calloc(1u, size);
    if (p == NULL) {
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    return p;
}

/* The length of the first element of DER bytes, or 0. */
static inline size_t der_len(const uint8_t *der, size_t len) {
    if (len < 2u) {
        return 0u;
    }
    size_t n = der[1];
    size_t head = 2u;
    if (n > 0x80u) {
        size_t count = n - 0x80u;
        if (count > 4u || count > len - 2u) {
            return 0u;
        }
        n = 0u;
        for (size_t i = 0u; i < count; i += 1u) {
            n = n << 8 | der[2u + i];
        }
        head += count;
    }
    return n <= len - head ? head + n : 0u;
}
#endif

#endif
