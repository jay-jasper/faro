/* Calls Java from C, for the files that use what Android has only there. A thread that calls sets `env`
 * first. Tasks have stacks of their own, which Java does not accept: they must not come here. */
#ifndef FARO_ANDROID_H
#define FARO_ANDROID_H

#include "faro_rt.h"

#include <jni.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* A file that uses Java on several threads defines this as `_Thread_local`. */
#ifndef FARO_JNI_LOCAL
#define FARO_JNI_LOCAL
#endif
static FARO_JNI_LOCAL JNIEnv *env;

/* Java objects that C holds are released together: `JAVA { ... }`, without a jump out of it. */
static inline bool frame_begin(void) {
    if ((*env)->PushLocalFrame(env, 32) != 0) {
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    return true;
}
static inline bool frame_end(void) {
    (void)(*env)->PopLocalFrame(env, NULL);
    return false;
}
#define JAVA for (bool in_frame = frame_begin(); in_frame; in_frame = frame_end())

/* Unless `may_throw` is on, an exception is a mistake in the file that includes this. */
static FARO_JNI_LOCAL bool may_throw;

static inline void check(const char *what) {
    if ((*env)->ExceptionCheck(env) && !may_throw) {
        (*env)->ExceptionDescribe(env);
        faro_trap("java", what, __FILE__, (uint32_t)__LINE__);
    }
}

static inline jclass class_of(const char *name) {
    if ((*env)->ExceptionCheck(env)) {
        return NULL;
    }
    jclass c = (*env)->FindClass(env, name);
    check(name);
    return c;
}

static inline jmethodID method_of(jobject o, const char *name, const char *sig) {
    jclass c = (*env)->GetObjectClass(env, o);
    jmethodID m = (*env)->GetMethodID(env, c, name, sig);
    (*env)->DeleteLocalRef(env, c);
    check(name);
    return m;
}

/* After an exception nothing else runs until someone looks at it. */
#define CALLS(type, name, how, none)                                               \
    static inline type name(jobject o, const char *method, const char *sig, ...) { \
        if (o == NULL || (*env)->ExceptionCheck(env)) {                            \
            return none;                                                           \
        }                                                                          \
        jmethodID m = method_of(o, method, sig);                                   \
        if (m == NULL) {                                                           \
            return none;                                                           \
        }                                                                          \
        va_list args;                                                              \
        va_start(args, sig);                                                       \
        type out = (*env)->how(env, o, m, args);                                   \
        va_end(args);                                                              \
        check(method);                                                             \
        return out;                                                                \
    }
CALLS(jobject, call_obj, CallObjectMethodV, NULL)
CALLS(jint, call_int, CallIntMethodV, 0)
CALLS(jboolean, call_bool, CallBooleanMethodV, JNI_FALSE)

static inline void call(jobject o, const char *method, const char *sig, ...) {
    if (o == NULL || (*env)->ExceptionCheck(env)) {
        return;
    }
    jmethodID m = method_of(o, method, sig);
    if (m != NULL) {
        va_list args;
        va_start(args, sig);
        (*env)->CallVoidMethodV(env, o, m, args);
        va_end(args);
        check(method);
    }
}

static inline jobject call_static(const char *class, const char *method, const char *sig, ...) {
    if ((*env)->ExceptionCheck(env)) {
        return NULL;
    }
    jclass c = class_of(class);
    jmethodID m = c == NULL ? NULL : (*env)->GetStaticMethodID(env, c, method, sig);
    check(method);
    if (m == NULL) {
        return NULL;
    }
    va_list args;
    va_start(args, sig);
    jobject out = (*env)->CallStaticObjectMethodV(env, c, m, args);
    va_end(args);
    check(method);
    return out;
}

static inline jobject make_of(jclass c, const char *sig, va_list args) {
    jmethodID m = c == NULL ? NULL : (*env)->GetMethodID(env, c, "<init>", sig);
    check(sig);
    jobject out = m == NULL ? NULL : (*env)->NewObjectV(env, c, m, args);
    check(sig);
    return out;
}

static inline jobject make(const char *class, const char *sig, ...) {
    if ((*env)->ExceptionCheck(env)) {
        return NULL;
    }
    va_list args;
    va_start(args, sig);
    jobject out = make_of(class_of(class), sig, args);
    va_end(args);
    return out;
}

static inline bool is_a(jobject o, const char *class) {
    return o != NULL && !(*env)->ExceptionCheck(env) && (*env)->IsInstanceOf(env, o, class_of(class));
}

static inline jbyteArray to_bytes(const void *data, size_t len) {
    if ((*env)->ExceptionCheck(env)) {
        return NULL;
    }
    jbyteArray bytes = (*env)->NewByteArray(env, (jsize)len);
    check("NewByteArray");
    if (bytes != NULL && len > 0u) {
        (*env)->SetByteArrayRegion(env, bytes, 0, (jsize)len, data);
    }
    return bytes;
}

/* Java has an UTF-8 of its own for C, without the usual form of rare characters; this is the real one. */
static inline jstring to_java(FaroStr s) {
    jbyteArray bytes = to_bytes(s.data, s.len);
    return bytes == NULL ? NULL : make("java/lang/String", "([BLjava/lang/String;)V", bytes, (*env)->NewStringUTF(env, "UTF-8"));
}

static inline jstring c_java(const char *s) {
    return to_java(faro_str_static(s, strlen(s)));
}

/* What an object shows as. */
static inline FaroStr from_java(jobject o) {
    jobject text = call_obj(o, "toString", "()Ljava/lang/String;");
    jobject bytes = text == NULL ? NULL : call_obj(text, "getBytes", "(Ljava/lang/String;)[B", (*env)->NewStringUTF(env, "UTF-8"));
    if (bytes == NULL) {
        return faro_str_static("", 0);
    }
    jsize len = (*env)->GetArrayLength(env, bytes);
    jbyte *data = (*env)->GetByteArrayElements(env, bytes, NULL);
    FaroStr out = faro_str_from_bytes((const char *)data, (size_t)len);
    (*env)->ReleaseByteArrayElements(env, bytes, data, JNI_ABORT);
    return out;
}

static inline jobject keep(jobject o) {
    return o == NULL || (*env)->ExceptionCheck(env) ? NULL : (*env)->NewGlobalRef(env, o);
}

static inline void let_go(jobject *o) {
    if (*o != NULL) {
        (*env)->DeleteGlobalRef(env, *o);
        *o = NULL;
    }
}

#endif
