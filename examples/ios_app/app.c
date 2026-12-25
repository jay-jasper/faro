/* An app with one button. Each tap shows the next prime, which the Faro library finds. */
#include "primes_api.h"

#include <CoreGraphics/CoreGraphics.h>
#include <objc/message.h>
#include <objc/runtime.h>
#include <stdio.h>

int UIApplicationMain(int argc, char **argv, id app_class, id delegate_class);

static int64_t prime = 0;

/* A message needs the exact types of its method. */
#define SEND(ret, ...) ((ret(*)(id, SEL, __VA_ARGS__))objc_msgSend)

static id send(id to, const char *name) {
    return ((id(*)(id, SEL))objc_msgSend)(to, sel_registerName(name));
}

static void tapped(id self, SEL name, id button) {
    (void)self;
    (void)name;
    prime = primes_next_prime(prime);
    char text[32];
    (void)snprintf(text, sizeof text, "%lld", (long long)prime);
    id title = SEND(id, const char *)((id)objc_getClass("NSString"), sel_registerName("stringWithUTF8String:"), text);
    SEND(void, id, unsigned long)(button, sel_registerName("setTitle:forState:"), title, 0);
}

static void connected(id self, SEL name, id scene, id session, id options) {
    (void)name;
    (void)session;
    (void)options;
    id window = SEND(id, id)(send((id)objc_getClass("UIWindow"), "alloc"), sel_registerName("initWithWindowScene:"), scene);
    id screen = send(send((id)objc_getClass("UIViewController"), "alloc"), "init");
    id button = SEND(id, long)((id)objc_getClass("UIButton"), sel_registerName("buttonWithType:"), 1);
    SEND(void, id, SEL, unsigned long)(button, sel_registerName("addTarget:action:forControlEvents:"), self, sel_registerName("tapped:"), 1UL << 6);
    tapped(self, NULL, button);
    SEND(void, id)(screen, sel_registerName("setView:"), button);
    SEND(void, id)(button, sel_registerName("setBackgroundColor:"), send((id)objc_getClass("UIColor"), "systemBackgroundColor"));
    SEND(void, id)(window, sel_registerName("setRootViewController:"), screen);
    (void)send(window, "makeKeyAndVisible"); /* and keeps it, as this file never releases it */
    printf("the first prime is %lld\n", (long long)prime);
    (void)fflush(stdout);
}

int main(int argc, char **argv) {
    /* Info.plist names this class. */
    Class c = objc_allocateClassPair(objc_getClass("UIResponder"), "SceneDelegate", 0);
    (void)class_addProtocol(c, objc_getProtocol("UIWindowSceneDelegate"));
    (void)class_addMethod(c, sel_registerName("scene:willConnectToSession:options:"), (IMP)connected, "v@:@@@");
    (void)class_addMethod(c, sel_registerName("tapped:"), (IMP)tapped, "v@:@");
    objc_registerClassPair(c);
    return UIApplicationMain(argc, argv, NULL, NULL);
}
