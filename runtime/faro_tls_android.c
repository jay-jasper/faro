/* std/tls on Android: the SSLEngine of Java, since C has no TLS there. It turns bytes into other bytes, and
 * faro_tls_core.h does the rest.
 *
 * The program must run in an app. One that begins in C itself, as a native activity does, calls
 * `faro_tls_android(vm)` first; `System.loadLibrary` does it for all others. */
#define FARO_JNI_LOCAL _Thread_local
#include "faro_android.h"

#include <stddef.h>
#include <unistd.h>

typedef struct {
    jobject engine;
    /* What came out of a record and did not fit. */
    uint8_t *plain;
    size_t plain_at;
    size_t plain_len;
} Engine;

typedef struct {
    jobject context;
} Listening;

#include "faro_tls_core.h"

/* More than any record with what is around it. */
enum { ROOM = 18432 };

/* ---- Tasks have stacks of their own, which Java does not accept, so a few threads make all the calls:
 * as many as there are processors, and no more than are needed at one time. */

enum { MANY = 8 };

typedef void (*JavaCall)(void *arg);

typedef struct {
    JavaCall call;
    void *arg;
    bool is_taken;
    bool has_thread;
    pthread_cond_t changed;
} JavaThread;

static JavaVM *the_vm;
static pthread_mutex_t call_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t one_is_free = PTHREAD_COND_INITIALIZER;
static JavaThread threads[MANY];

void faro_tls_android(JavaVM *vm);
void faro_tls_android(JavaVM *vm) {
    the_vm = vm;
}

__attribute__((weak)) JNIEXPORT jint JNICALL JNI_OnLoad(JavaVM *vm, void *reserved) {
    (void)reserved;
    faro_tls_android(vm);
    return JNI_VERSION_1_6;
}

static void *java_thread(void *arg) {
    JavaThread *me = arg;
    if ((*the_vm)->AttachCurrentThreadAsDaemon(the_vm, (void *)&env, NULL) != JNI_OK) {
        faro_trap("java", "no thread for Java", __FILE__, (uint32_t)__LINE__);
    }
    may_throw = true;
    pthread_mutex_lock(&call_lock);
    while (true) {
        while (me->call == NULL) {
            pthread_cond_wait(&me->changed, &call_lock);
        }
        pthread_mutex_unlock(&call_lock);
        JAVA {
            me->call(me->arg);
            (*env)->ExceptionClear(env);
        }
        pthread_mutex_lock(&call_lock);
        me->call = NULL;
        pthread_cond_broadcast(&me->changed);
    }
    return NULL;
}

static JavaThread *free_thread(void) {
    long most = sysconf(_SC_NPROCESSORS_ONLN);
    most = most < 1 ? 1 : most > MANY ? MANY : most;
    while (true) {
        for (long i = 0; i < most; i += 1) {
            if (!threads[i].is_taken) {
                return &threads[i];
            }
        }
        pthread_cond_wait(&one_is_free, &call_lock);
    }
}

static void in_java(JavaCall f, void *arg) {
    pthread_mutex_lock(&call_lock);
    JavaThread *t = free_thread();
    t->is_taken = true;
    if (!t->has_thread) {
        pthread_t thread;
        if (pthread_cond_init(&t->changed, NULL) != 0 || pthread_create(&thread, NULL, java_thread, t) != 0) {
            faro_trap("java", "no thread for Java", __FILE__, (uint32_t)__LINE__);
        }
        (void)pthread_detach(thread);
        t->has_thread = true;
    }
    t->arg = arg;
    t->call = f;
    pthread_cond_broadcast(&t->changed);
    while (t->call != NULL) {
        pthread_cond_wait(&t->changed, &call_lock);
    }
    t->is_taken = false;
    pthread_cond_signal(&one_is_free);
    pthread_mutex_unlock(&call_lock);
}

static bool engine_is_there(void) {
    if (the_vm == NULL) {
        say("TLS on Android works only in an app; see docs/guide.md");
    }
    return the_vm != NULL;
}

/* ---- Exceptions. */

static bool has_thrown(void) {
    return (*env)->ExceptionCheck(env);
}

/* Takes the exception and writes what it says; about a certificate, if that is the reason. */
static void explain(char *to, size_t cap, const char *what) {
    jobject e = (*env)->ExceptionOccurred(env);
    (*env)->ExceptionClear(env);
    jobject why = e;
    for (int i = 0; i < 8 && e != NULL; i += 1) {
        if (is_a(e, "java/security/cert/CertificateException")) {
            what = "the certificate is not good";
            why = e;
            break;
        }
        e = call_obj(e, "getCause", "()Ljava/lang/Throwable;");
    }
    FaroStr text = from_java(why == NULL ? NULL : call_obj(why, "getMessage", "()Ljava/lang/String;"));
    (*env)->ExceptionClear(env);
    (void)snprintf(to, cap, "%s: %.*s", what, (int)text.len, text.len == 0u ? "" : text.data);
    faro_str_drop(text);
}

/* ---- Certificates. */

/* All certificates in these DER bytes, or NULL after an exception. */
static jobjectArray certs_of(FaroStr der) {
    jobject factory = call_static(
        "java/security/cert/CertificateFactory", "getInstance", "(Ljava/lang/String;)Ljava/security/cert/CertificateFactory;", c_java("X.509"));
    jobject list = make("java/util/ArrayList", "()V");
    const uint8_t *data = (const uint8_t *)der.data;
    for (size_t at = 0u; at < der.len && !has_thrown();) {
        size_t len = der_len(data + at, der.len - at);
        if (len == 0u) {
            return NULL;
        }
        JAVA {
            jobject bytes = make("java/io/ByteArrayInputStream", "([B)V", to_bytes(data + at, len));
            jobject cert = call_obj(factory, "generateCertificate", "(Ljava/io/InputStream;)Ljava/security/cert/Certificate;", bytes);
            (void)call_bool(list, "add", "(Ljava/lang/Object;)Z", cert);
            /* An exception stays when the frame ends. */
        }
        at += len;
    }
    if (has_thrown()) {
        return NULL;
    }
    jobjectArray room = (*env)->NewObjectArray(env, 0, class_of("java/security/cert/Certificate"), NULL);
    return call_obj(list, "toArray", "([Ljava/lang/Object;)[Ljava/lang/Object;", room);
}

static jobject key_store(const char *kind) {
    jobject store = call_static("java/security/KeyStore", "getInstance", "(Ljava/lang/String;)Ljava/security/KeyStore;", c_java(kind));
    call(store, "load", "(Ljava/io/InputStream;[C)V", NULL, NULL);
    return store;
}

static void trust(jobject store, const char *name, jobject cert) {
    call(store, "setCertificateEntry", "(Ljava/lang/String;Ljava/security/cert/Certificate;)V", c_java(name), cert);
}

/* The managers that trust the authorities of the system and `roots`. */
static jobject trust_managers(FaroStr roots) {
    jobject store = key_store("PKCS12");
    jobjectArray more = certs_of(roots);
    jsize n = more == NULL ? 0 : (*env)->GetArrayLength(env, more);
    char name[32];
    for (jsize i = 0; i < n && !has_thrown(); i += 1) {
        (void)snprintf(name, sizeof name, "own-%d", (int)i);
        trust(store, name, (*env)->GetObjectArrayElement(env, more, i));
    }
    jobject system = key_store("AndroidCAStore");
    jobject names = call_obj(system, "aliases", "()Ljava/util/Enumeration;");
    for (int i = 0; call_bool(names, "hasMoreElements", "()Z"); i += 1) {
        JAVA {
            jobject one = call_obj(names, "nextElement", "()Ljava/lang/Object;");
            (void)snprintf(name, sizeof name, "system-%d", i);
            trust(store, name, call_obj(system, "getCertificate", "(Ljava/lang/String;)Ljava/security/cert/Certificate;", one));
        }
    }
    jobject factory = call_static(
        "javax/net/ssl/TrustManagerFactory", "getInstance", "(Ljava/lang/String;)Ljavax/net/ssl/TrustManagerFactory;", c_java("PKIX"));
    call(factory, "init", "(Ljava/security/KeyStore;)V", store);
    return call_obj(factory, "getTrustManagers", "()[Ljavax/net/ssl/TrustManager;");
}

static jobject new_context(jobject keys, jobject trusts) {
    jobject context = call_static("javax/net/ssl/SSLContext", "getInstance", "(Ljava/lang/String;)Ljavax/net/ssl/SSLContext;", c_java("TLS"));
    call(
        context, "init", "([Ljavax/net/ssl/KeyManager;[Ljavax/net/ssl/TrustManager;Ljava/security/SecureRandom;)V", keys, trusts, NULL);
    return context;
}

/* ---- Connections. */

typedef struct {
    Tls *t;
    FaroStr host;
    FaroStr roots;
    FaroStr protocols;
    char *buf;
    size_t len;
    int64_t out;
} Work;

/* TLS 1.2 and 1.3, of which Android 9 has only the first. */
static void set_versions(jobject engine) {
    static const char *const wanted[] = {"TLSv1.3", "TLSv1.2"};
    jobjectArray has = call_obj(engine, "getSupportedProtocols", "()[Ljava/lang/String;");
    if (has == NULL) {
        return;
    }
    jsize n = (*env)->GetArrayLength(env, has);
    jobject found[2];
    jsize len = 0;
    for (int w = 0; w < 2; w += 1) {
        for (jsize i = 0; i < n && len < 2; i += 1) {
            jobject one = (*env)->GetObjectArrayElement(env, has, i);
            if (call_bool(one, "equals", "(Ljava/lang/Object;)Z", c_java(wanted[w]))) {
                found[len++] = one;
                break;
            }
            (*env)->DeleteLocalRef(env, one);
        }
    }
    jobjectArray use = (*env)->NewObjectArray(env, len, class_of("java/lang/String"), NULL);
    for (jsize i = 0; i < len; i += 1) {
        (*env)->SetObjectArrayElement(env, use, i, found[i]);
    }
    call(engine, "setEnabledProtocols", "([Ljava/lang/String;)V", use);
}

/* The names, each after its length, for ALPN. Android 9 has none for this kind of connection, and
 * without it both sides speak HTTP/1.1. */
static void set_names(jobject params, FaroStr names) {
    jsize n = 0;
    for (size_t at = 0u; at < names.len; at += 1u + (uint8_t)names.data[at]) {
        n += 1;
    }
    jobjectArray list = (*env)->NewObjectArray(env, n, class_of("java/lang/String"), NULL);
    size_t at = 0u;
    for (jsize i = 0; i < n; i += 1) {
        size_t len = (uint8_t)names.data[at];
        (*env)->SetObjectArrayElement(env, list, i, to_java(faro_str_static(names.data + at + 1u, len)));
        at += 1u + len;
    }
    call(params, "setApplicationProtocols", "([Ljava/lang/String;)V", list);
    (*env)->ExceptionClear(env);
}

static void set_up(Tls *t, jobject engine, bool is_client, FaroStr protocols) {
    call(engine, "setUseClientMode", "(Z)V", is_client ? JNI_TRUE : JNI_FALSE);
    set_versions(engine);
    jobject params = call_obj(engine, "getSSLParameters", "()Ljavax/net/ssl/SSLParameters;");
    if (is_client) {
        /* Checks the name in the certificate. */
        call(params, "setEndpointIdentificationAlgorithm", "(Ljava/lang/String;)V", c_java("HTTPS"));
    }
    if (protocols.len > 0u && !has_thrown()) {
        set_names(params, protocols);
    }
    call(engine, "setSSLParameters", "(Ljavax/net/ssl/SSLParameters;)V", params);
    call(engine, "beginHandshake", "()V");
    t->engine.engine = keep(engine);
    t->engine.plain = get_mem(ROOM);
}

static void begin_work(void *arg) {
    Work *w = arg;
    jobjectArray roots = w->roots.len > 0u ? certs_of(w->roots) : NULL;
    if (w->roots.len > 0u && roots == NULL) {
        (*env)->ExceptionClear(env);
        (void)snprintf(w->t->why, sizeof(w->t->why), "a certificate to trust cannot be read");
        return;
    }
    jobject context = new_context(NULL, w->roots.len > 0u ? trust_managers(w->roots) : NULL);
    jobject engine = call_obj(context, "createSSLEngine", "(Ljava/lang/String;I)Ljavax/net/ssl/SSLEngine;", to_java(w->host), 443);
    set_up(w->t, engine, true, w->protocols);
    if (has_thrown()) {
        explain(w->t->why, sizeof(w->t->why), "Android gave no connection");
        return;
    }
    w->out = 1;
}

static bool engine_begin(Tls *t, FaroStr host, FaroStr roots, FaroStr protocols) {
    Work w = {.t = t, .host = host, .roots = roots, .protocols = protocols};
    in_java(begin_work, &w);
    return w.out == 1;
}

static void serve_work(void *arg) {
    Work *w = arg;
    const Listener *from = w->t->from;
    jobject engine = call_obj(from->on.context, "createSSLEngine", "()Ljavax/net/ssl/SSLEngine;");
    set_up(w->t, engine, false, faro_str_static(from->protocols, from->protocols_len));
    w->out = has_thrown() ? 0 : 1;
}

static bool engine_serve(Tls *t) {
    Work w = {.t = t};
    in_java(serve_work, &w);
    return w.out == 1;
}

/* The order is that of the enums in Java. */
typedef enum { TOO_LITTLE, TOO_MUCH, DONE, CLOSED, BROKEN } Status;
enum { NEED_TASK = 2, NEED_WRAP = 3, NEED_UNWRAP = 4 };

/* Turns `len` bytes at `data` into a record at the end of `out`. */
static Status wrap(Tls *t, const char *data, size_t len, size_t *used) {
    static char empty;
    if (has_thrown()) {
        return BROKEN;
    }
    jobject from = (*env)->NewDirectByteBuffer(env, len == 0u ? &empty : (void *)(uintptr_t)data, (jlong)len);
    jobject to = (*env)->NewDirectByteBuffer(env, bytes_room(&t->out, ROOM), ROOM);
#define TURN "(Ljava/nio/ByteBuffer;Ljava/nio/ByteBuffer;)Ljavax/net/ssl/SSLEngineResult;"
    jobject r = call_obj(t->engine.engine, "wrap", TURN, from, to);
    if (r == NULL) {
        return BROKEN;
    }
    t->out.len += (size_t)call_int(r, "bytesProduced", "()I");
    *used = (size_t)call_int(r, "bytesConsumed", "()I");
    return (Status)call_int(call_obj(r, "getStatus", "()Ljavax/net/ssl/SSLEngineResult$Status;"), "ordinal", "()I");
}

/* Turns a record of `in` into `plain`, which is empty before. */
static Status unwrap(Tls *t) {
    Engine *e = &t->engine;
    jobject from = (*env)->NewDirectByteBuffer(env, t->in.data + t->in.at, (jlong)(t->in.len - t->in.at));
    jobject to = (*env)->NewDirectByteBuffer(env, e->plain, ROOM);
    jobject r = call_obj(e->engine, "unwrap", TURN, from, to);
    if (r == NULL) {
        return BROKEN;
    }
    t->in.at += (size_t)call_int(r, "bytesConsumed", "()I");
    e->plain_at = 0u;
    e->plain_len = (size_t)call_int(r, "bytesProduced", "()I");
    return (Status)call_int(call_obj(r, "getStatus", "()Ljavax/net/ssl/SSLEngineResult$Status;"), "ordinal", "()I");
}

/* Does what the engine wants before anything else. 1: nothing more, 0: needs input, -1: failed. */
static int serve_engine(Tls *t) {
    Engine *e = &t->engine;
    int out = 2;
    while (out == 2) {
        JAVA {
            jobject wants = call_obj(e->engine, "getHandshakeStatus", "()Ljavax/net/ssl/SSLEngineResult$HandshakeStatus;");
            int want = call_int(wants, "ordinal", "()I");
            size_t used = 0u;
            if (has_thrown()) {
                out = -1;
            } else if (want == NEED_TASK) {
                call(call_obj(e->engine, "getDelegatedTask", "()Ljava/lang/Runnable;"), "run", "()V");
            } else if (want == NEED_WRAP) {
                Status s = wrap(t, NULL, 0u, &used);
                out = s == DONE || s == CLOSED ? 2 : -1;
                /* A closed engine has nothing else to say. */
                out = s == CLOSED && t->state == SHAKING ? -1 : out;
            } else if (want < NEED_UNWRAP) {
                out = 1;
            } else if (t->in.at == t->in.len || e->plain_at < e->plain_len) {
                out = e->plain_at < e->plain_len ? 1 : 0;
            } else {
                Status s = unwrap(t);
                out = s == TOO_LITTLE ? 0 : s == DONE ? 2 : -1;
            }
        }
    }
    return out;
}

static void shake_work(void *arg) {
    Work *w = arg;
    Tls *t = w->t;
    w->out = serve_engine(t);
    if (w->out < 0) {
        explain(t->why, sizeof(t->why), "the handshake failed");
        /* What the peer hears about it. */
        size_t used = 0u;
        (void)wrap(t, NULL, 0u, &used);
        (*env)->ExceptionClear(env);
    }
}

static int engine_shake(Tls *t) {
    Work w = {.t = t};
    in_java(shake_work, &w);
    return (int)w.out;
}

static void take_work(void *arg) {
    Work *w = arg;
    Tls *t = w->t;
    Engine *e = &t->engine;
    w->out = -2;
    while (e->plain_at == e->plain_len) {
        if (t->in.at == t->in.len) {
            w->out = -1;
            return;
        }
        Status s = BROKEN;
        JAVA {
            s = unwrap(t);
        }
        if (s == TOO_LITTLE || (s == CLOSED && e->plain_len == 0u)) {
            w->out = s == CLOSED ? 0 : -1;
            return;
        }
        /* The engine may want to answer, for example with a new key. */
        if (s == BROKEN || s == TOO_MUCH || serve_engine(t) < 0) {
            return;
        }
    }
    w->out = 1;
}

static int64_t engine_take(Tls *t, char *buf, size_t len) {
    Engine *e = &t->engine;
    if (e->plain_at == e->plain_len) {
        Work w = {.t = t};
        in_java(take_work, &w);
        if (w.out != 1) {
            return w.out;
        }
    }
    size_t n = e->plain_len - e->plain_at < len ? e->plain_len - e->plain_at : len;
    memcpy(buf, e->plain + e->plain_at, n);
    e->plain_at += n;
    return (int64_t)n;
}

static void put_work(void *arg) {
    Work *w = arg;
    size_t done = 0u;
    Status s = DONE;
    while (done < w->len && s == DONE && !has_thrown()) {
        JAVA {
            size_t used = 0u;
            s = wrap(w->t, w->buf + done, w->len - done, &used);
            done += used;
        }
    }
    w->out = done == w->len;
}

static bool engine_put(Tls *t, const char *buf, size_t len) {
    Work w = {.t = t, .buf = (char *)(uintptr_t)buf, .len = len};
    in_java(put_work, &w);
    return w.out == 1;
}

static void bye_work(void *arg) {
    Tls *t = arg;
    call(t->engine.engine, "closeOutbound", "()V");
    (*env)->ExceptionClear(env);
    size_t used = 0u;
    size_t before = 0u;
    do {
        before = t->out.len;
    } while (wrap(t, NULL, 0u, &used) != BROKEN && t->out.len > before);
}

static void engine_bye(Tls *t) {
    in_java(bye_work, t);
}

static void free_work(void *arg) {
    let_go(arg);
}

static void engine_free(Engine *e) {
    if (e->engine != NULL) {
        in_java(free_work, &e->engine);
    }
    if (e->plain != NULL) {
        faro_secure_zero(e->plain, ROOM);
    }
    free(e->plain);
}

/* ---- Listeners. */

typedef struct {
    Listener *l;
    FaroStr certs;
    FaroStr key;
    /* Empty if all is well. */
    char why[200];
} ListenWork;

/* Whether what `key` signs is right for `cert`. */
static bool belongs(jobject key, jobject cert, bool is_rsa) {
    jobject s = call_static(
        "java/security/Signature", "getInstance", "(Ljava/lang/String;)Ljava/security/Signature;",
        c_java(is_rsa ? "SHA256withRSA" : "SHA256withECDSA"));
    call(s, "initSign", "(Ljava/security/PrivateKey;)V", key);
    jobject signed_by = call_obj(s, "sign", "()[B");
    call(s, "initVerify", "(Ljava/security/PublicKey;)V", call_obj(cert, "getPublicKey", "()Ljava/security/PublicKey;"));
    return call_bool(s, "verify", "([B)Z", signed_by);
}

static void listen_work(void *arg) {
    ListenWork *w = arg;
    jobjectArray certs = certs_of(w->certs);
    if (certs == NULL || (*env)->GetArrayLength(env, certs) == 0) {
        (*env)->ExceptionClear(env);
        (void)snprintf(w->why, sizeof(w->why), "the certificate cannot be used");
        return;
    }
    jobject cert = (*env)->GetObjectArrayElement(env, certs, 0);
    jobject kind = call_obj(call_obj(cert, "getPublicKey", "()Ljava/security/PublicKey;"), "getAlgorithm", "()Ljava/lang/String;");
    bool is_rsa = call_bool(kind, "equals", "(Ljava/lang/Object;)Z", c_java("RSA"));
    jobject factory = call_static("java/security/KeyFactory", "getInstance", "(Ljava/lang/String;)Ljava/security/KeyFactory;", kind);
    jobject spec = make("java/security/spec/PKCS8EncodedKeySpec", "([B)V", to_bytes(w->key.data, w->key.len));
    jobject key = call_obj(factory, "generatePrivate", "(Ljava/security/spec/KeySpec;)Ljava/security/PrivateKey;", spec);
    if (has_thrown() || !belongs(key, cert, is_rsa)) {
        (*env)->ExceptionClear(env);
        (void)snprintf(w->why, sizeof(w->why), "the key belongs to another certificate, or it cannot be used");
        return;
    }
    jcharArray no_password = (*env)->NewCharArray(env, 0);
    jobject store = key_store("PKCS12");
    call(store, "setKeyEntry", "(Ljava/lang/String;Ljava/security/Key;[C[Ljava/security/cert/Certificate;)V", c_java("key"), key, no_password, certs);
    jobject keys = call_static(
        "javax/net/ssl/KeyManagerFactory", "getInstance", "(Ljava/lang/String;)Ljavax/net/ssl/KeyManagerFactory;", c_java("PKIX"));
    call(keys, "init", "(Ljava/security/KeyStore;[C)V", store, no_password);
    jobject context = new_context(call_obj(keys, "getKeyManagers", "()[Ljavax/net/ssl/KeyManager;"), NULL);
    if (has_thrown()) {
        explain(w->why, sizeof(w->why), "the certificate cannot be used");
        return;
    }
    w->l->on.context = keep(context);
}

static bool listen_begin(Listener *l, FaroStr certs, FaroStr key) {
    ListenWork w = {.l = l, .certs = certs, .key = key};
    in_java(listen_work, &w);
    if (w.why[0] != '\0') {
        say("%s", w.why);
    }
    return w.why[0] == '\0';
}

static void listen_free(Listening *on) {
    if (on->context != NULL) {
        in_java(free_work, &on->context);
    }
}
