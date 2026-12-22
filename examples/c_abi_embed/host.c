#include "faro_core_api.h"

#include <assert.h>
#include <stdio.h>

int main(void) {
    assert(faro_core_clamp_i64(150, 0, 100) == 100);
    assert(faro_core_gcd_i64(48, 18) == 6);
    assert(faro_core_lcm_i64(12, 18) == 36);
    assert(faro_core_pow_u64(2, 10) == 1024);
    assert(faro_core_is_ascii_digit('7') == true);

    int64_t live = faro_core_live_allocs();
    assert(live == 0);
    printf("C ABI embed OK (live_allocs=%lld)\n", (long long)live);
    return 0;
}
