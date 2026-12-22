# Faro Commercial C11 Static Library Embedding Example

This example demonstrates compiling a Faro package (`std/core`) into a standalone ISO C11 static library (`libfaro_core.a`) and header (`faro_core_api.h`), then embedding and calling it from a pure C11 host (`host.c`) without including `faro_rt.h`.

## Build & Run

```sh
# 1. Build the static library and standalone C11 header from std/core
./build/faroc build --emit=lib --rt runtime --prefix faro_core --header build/faro_core_api.h -o build/libfaro_core.a std/core

# 2. Compile and link the C11 host application against the static library
cc -std=c11 -Wall -Wextra -Werror -Ibuild examples/c_abi_embed/host.c build/libfaro_core.a -pthread -o build/c_abi_host

# 3. Execute the embedded host binary
./build/c_abi_host
```

Expected output:

```text
C ABI embed OK (live_allocs=0)
```
