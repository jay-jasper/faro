# The site

`make site` builds the documentation and the playground into `build/site/`, and `make site-serve` shows them at <http://127.0.0.1:8000/>. Any web server that only hands out files can serve that folder.

The playground has no server behind it. `play.faro` and the sources of `faroc` become C, and clang makes one WebAssembly module of that and the runtime. `play.c` and `runtime/bare/libc.c` have the few functions of C that it needs, and `wasm_link.py` turns the object file into a module, so neither `wasm-ld` nor a C library is needed, only a clang that knows wasm32 (`brew install llvm`, or any clang on Linux). In the page the compiler makes a WASI module of the program, and a worker runs it with at most 256 MB of memory, 10 seconds and 256 KB of output.

`make test-site` runs every program of the [tutorial](../../docs/tutorial.md) through that compiler with Node.js and compares what it prints with the text below it.
