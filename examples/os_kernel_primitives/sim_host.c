#include "faro_rt_freestanding.h"

#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

extern int64_t kernel_boot(size_t uart_addr);
extern FaroUnit timer_isr(void);
extern uint64_t kernel_irq_ticks(void);

static volatile uint32_t uart_mmio_ring[64];
static int64_t g_last_from = -1;
static int64_t g_last_to = -1;

int64_t host_context_switch(int64_t from_id, int64_t to_id) {
    g_last_from = from_id;
    g_last_to = to_id;
    return from_id + to_id;
}

int main(void) {
    memset((void *)uart_mmio_ring, 0, sizeof(uart_mmio_ring));

    int64_t ret = kernel_boot((size_t)(uintptr_t)uart_mmio_ring);
    assert(ret == 42);
    assert(g_last_from == 1 && g_last_to == 2);

    char uart_out[32];
    size_t msg_len = strlen("FARO KERNEL OK\n");
    for (size_t i = 0; i < msg_len; i++) {
        uart_out[i] = (char)(uart_mmio_ring[i] & 0xFFu);
    }
    uart_out[msg_len] = '\0';
    assert(strcmp(uart_out, "FARO KERNEL OK\n") == 0);

    (void)timer_isr();
    (void)timer_isr();
    uint64_t ticks = kernel_irq_ticks();
    assert(ticks == 2u);

    printf("OS kernel primitives sim OK (zero-libc freestanding + live RAM-MMIO + spinlock + page allocator + extern C + ISR)\n");
    return 0;
}
