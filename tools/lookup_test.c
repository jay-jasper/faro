/* Stands in for the `getaddrinfo` of the runtime: a name takes 300 ms and does not exist. */
#define _POSIX_C_SOURCE 200809L
#include <netdb.h>
#include <sys/socket.h>
#include <time.h>

int faro_test_getaddrinfo(const char *host, const char *port, const struct addrinfo *hints, struct addrinfo **res);

int faro_test_getaddrinfo(const char *host, const char *port, const struct addrinfo *hints, struct addrinfo **res) {
    if ((hints->ai_flags & AI_NUMERICHOST) != 0) {
        return getaddrinfo(host, port, hints, res);
    }
    struct timespec ts = { 0, 300000000 };
    (void)nanosleep(&ts, NULL);
    return EAI_NONAME;
}
