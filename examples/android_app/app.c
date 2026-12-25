/* An app that shows the first primes, which the Faro library finds. It needs no Java of its own. */
#include "primes_api.h"

#include <android/log.h>
#include <android/native_activity.h>
#include <stdio.h>

/* Calls a method of the activity or a view that gives nothing back. */
#define CALL(env, on, name, types, ...) \
    (*env)->CallVoidMethod(env, on, (*env)->GetMethodID(env, (*env)->GetObjectClass(env, on), name, types), __VA_ARGS__)

void ANativeActivity_onCreate(ANativeActivity *activity, void *saved, size_t saved_size) {
    (void)saved;
    (void)saved_size;
    char text[256];
    size_t len = 0;
    int64_t prime = 0;
    for (int i = 0; i < 30; i++) {
        prime = primes_next_prime(prime);
        len += (size_t)snprintf(text + len, sizeof text - len, i == 0 ? "%lld" : ", %lld", (long long)prime);
    }
    JNIEnv *env = activity->env;
    jobject self = activity->clazz; /* the activity, in spite of its name */
    jclass text_view = (*env)->FindClass(env, "android/widget/TextView");
    jobject view = (*env)->NewObject(env, text_view, (*env)->GetMethodID(env, text_view, "<init>", "(Landroid/content/Context;)V"), self);
    CALL(env, view, "setText", "(Ljava/lang/CharSequence;)V", (*env)->NewStringUTF(env, text));
    CALL(env, view, "setTextSize", "(F)V", 24.0);
    CALL(env, view, "setGravity", "(I)V", 17); /* in the middle */
    /* A native activity wants to draw its window itself; this one leaves that to the view. */
    jmethodID get_window = (*env)->GetMethodID(env, (*env)->GetObjectClass(env, self), "getWindow", "()Landroid/view/Window;");
    jobject window = (*env)->CallObjectMethod(env, self, get_window);
    CALL(env, window, "takeSurface", "(Landroid/view/SurfaceHolder$Callback2;)V", NULL);
    CALL(env, window, "takeInputQueue", "(Landroid/view/InputQueue$Callback;)V", NULL);
    CALL(env, self, "setContentView", "(Landroid/view/View;)V", view);
    (void)__android_log_print(ANDROID_LOG_INFO, "primes", "the first prime is %lld", (long long)primes_next_prime(0));
}
