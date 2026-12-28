# Changelog

All notable changes to the Faro programming language and `faroc` toolchain are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [2.0.0] - not released yet

[docs/upgrade-2.0.md](docs/upgrade-2.0.md) shows what to change in a program for 1.0.

### Added
- Full Unicode 17.0.0 `str.to_upper()` and `str.to_lower()` (including 1-to-many SpecialCasing such as `"straße".to_upper() == "STRASSE"` and `"ﬁle".to_upper() == "FILE"`), generated from official Unicode data via `tools/gen_unicode_case.py`.
- Multiline strings (`"""..."""`), raw strings (`r"..."`, `r#"..."#`, `r"""..."""`), and interpolated strings (`f"n = {n}"`, `f"""..."""`, with `{{`/`}}` for literal braces; ordinary `"..."` strings remain unchanged). Supported in `faroc fmt`, tree-sitter, and VS Code highlighting.
- `to_string()` works on every value but `unique` ones, also in generic functions: `Point(x: 3, y: 4)`, `[Some(1), None]`, `{"a": 1}`. Texts inside a value are in quotes. A `to_string` method of your own comes first.
- Patterns of `match`: several with `|`, ranges (`1..=5`, `'a'..='z'`), conditions (`n if n > 2 =>`) and the fields of a struct (`Point(x, y: 0)`, `Point(x, ..)`). The check that a `match` covers everything counts ranges, so `0..=255` is every `u8`.
- Traits can have types (`type Item`), which each `impl` sets (`type Item = i64`) and generic functions use (`S.Item`).
- Constant parameters: `struct Ring<T, const N: usize> { at: [T; N] }`, `fn sum<const N: usize>(xs: [i64; N])` and `zeros<8>()`.
- Fixed: what a method of a type parameter uses (`uses [Fs]`) got lost, so a `pub` function that said it was pure could reach files through a generic one. Its arguments were not checked against the trait either, and an unknown name as the length of an array only failed in the C compiler.
- A trait can write methods itself, which an `impl` may leave out. `Self` is the type of the `impl`, in types, values and patterns.
- `std/ui` has a new model: a function gives a `View`, buttons and fields have closures, and the state is in `Signal`s. `Screen` compares two views and tells a `Backend` only what changed. It replaces `UiTree`, `SignalI64` and `SignalStr`. HTML and terminal output work with it; windows come next.
- `ui_run` opens a window with the controls of the system, on macOS and (with GTK 4) on Linux: text, buttons, text fields, checkboxes and scrolling, with input methods, menus for copy and paste, and labels for screen readers. `ui_test` uses the same controls in a test without showing them. Other programs are not linked with the window system. `examples/todo` is a program with a window.
- More for `std/ui`: `text_area`, `select`, `slider`, `progress` and `image`; menus with shortcuts; `ui_alert`, `ui_confirm`, `ui_open_file` and `ui_save_file`; `ui_copy` and `ui_paste`.
- `ui_spawn` runs a task beside the window, for the network and for times; the tasks end with the window. `list` scrolls through any number of rows and makes only those that show.
- `faroc build --target=ios` and `--target=ios-sim` make programs and libraries for the iPhone and its simulator, and `faroc test --target=ios-sim` runs tests there. Starting other programs is an error for them. `examples/ios_app` is an app around a Faro library.
- `faroc` and its programs run on Windows, built with MinGW-w64; `faroc build --target=windows` makes them on other systems. `ui_run` opens windows there, with the controls of Windows.
- `path_is_abs` and the other functions of `std/path` know drives such as `C:/`. `path_safe_join` refuses backslashes and drives, which lead out of a directory on Windows.
- A `scroll` or `list` in `std/ui` leaves room for its bar on systems where that does not lie above the inside. A `Backend` says how much in `measure`.
- `std/fs` reads a file in parts, appends, renames, makes temporary files, and tells and sets the size, the time of the last change and the mode (`Fs.read_at`, `Fs.create_new`, `Fs.modified_ms`, `Fs.mode`, `Fs.set_mode`).
- `std/time` reads ISO 8601, knows the local time zone, and adds days and months.
- `std/regex` gives the groups of a match (`regex_captures`), replaces with them (`regex_replace_all`, `$1`) and splits (`regex_split`), all in linear time. `(?:...)` is a group that is not noted.
- The HTTP/2 server packs its headers with the Huffman code and a table of earlier ones.
- The language server helps with the arguments of a call, finds symbols in all packages, and tells editors what each name is, for its color. A rename works for the methods of a trait and for names that two packages define.
- Native ARM64 and x86-64 code keeps floats in float registers: loops over them run about three times as fast.
- `--emit=wasi` compiles programs that use files, directories, arguments, the environment, clocks, random numbers and standard input. A program sees the directories that its host opened for it.
- WASI programs give memory back: a program that takes memory again and again no longer grows. They collect what nothing refers to when twice as much is in use as after the last time.
- Bare-metal programs can have a heap: `faroc emit-c --freestanding --heap=64K` and `runtime/bare/faro_bare.c` bring `String`, `Vec`, `Map` and closures to them. When the heap is full, the `@panic_handler` is called. Functions with `@interrupt` can use the heap, and so can several processors (`-DFARO_BARE_CORES=2`). `examples/baremetal_qemu_arm64` has a kernel that uses it.
- `std/tls` uses the TLS of the system instead of `curl`: Network.framework on macOS and iOS, OpenSSL on Linux, Schannel on Windows, Java on Android. `tls_connect` and `tls_listen` give connections that `std/net` and `std/http` use like any other, `https_listen` is a server for HTTPS with HTTP/2, and `https_pool` keeps connections open. Certificates are always checked; more authorities can be trusted for a connection. `https_get` and `https_post` need `Net` now instead of `Process`. `tls_generate_self_signed_cert` and `tls_inspect_cert_subject`, which started `openssl`, are gone.
- `std/ui` works on Android, with its own controls. `runtime/android` has the one Java file and the manifest that an app needs.
- A task that looks up the address of a host no longer holds up the other tasks of its thread.
- `http_tunnel` answers `CONNECT`, over HTTP/1.1 and HTTP/2, so that a server can be a proxy.
- `ui_window` opens more windows beside that of `ui_run`, on macOS, Windows and Linux. All of them show the same state.
- `faroc` and its programs run on Windows with an ARM64 processor, built with llvm-mingw; `--target=windows-arm64` makes them on other systems.
- Fixed: where the system allows a stack of more than 64 MiB, as FreeBSD does, a program with too many calls inside of each other ended without a message.
- `ui_run` works on FreeBSD, with GTK 4.
- Fixed: with a recent Clang (seen with version 23), threads could change what a `SpinLock` or `Mutex` in a `static` guards at the same time, because the C code told the compiler that nobody else reaches it.
- Fixed: on Windows, a task that waited to send could sleep until its time limit when another task or thread waited to read from the same socket, which cut slow downloads over HTTP/2.
- `faroc run --profile` works on Windows too.
- A server on Windows can have thousands of open connections; those that say nothing no longer slow down the others.
- TLS on Android uses several threads, so one slow handshake does not hold up the other connections.
- The grammar for tree-sitter follows the compiler: it reads every `.faro` file of the repository without an error.
- `conn_pool_of` makes a pool of connections of any kind, `http_ask` sends one request over a connection that is there, and `http_listen_on` serves on a listener that is there.
- `Process.exec_input` gives a program that it starts its input.
- `"\u{1F600}"` works in texts, as it did in characters; the backslash used to get lost.
- Fixed: over HTTP/1.1, the server refused uploads and the client pool refused answers of more than 4 MiB if they said their length. The limits that the program sets decide now. `http_parse_request` still takes 4 MiB at most; `http_parse_request_head` is for servers that read the body themselves.
- `Hardware.read_reg` and `Hardware.write_reg` reach the registers of ARM64 and RISC-V processors. Kernels with timer interrupts run on both (`examples/baremetal_qemu_riscv64`). `Hardware.asm` with a text that is no literal is an error; it used to do nothing.
- `--verify-elide` asks the solver far less, keeps its answers for the next build, and now drops checks in large functions too. Invariants that `faroc verify` found by itself are kept as well.
- A `faro.toml` more than six directories above a file is found.
- Fixed: `path_safe_join("/srv", "a/../C:/x")` led to the drive `C:`, and `path_normalize("a/../C:/x")` turned a relative path into an absolute one.
- A full cache of compiled parts loses only its oldest ones.
- Fixed: the language server got lost in directories with spaces and other special characters in their names.
- Fixed: two builds at the same time could stop with "failed to write .faro-cache/obj".
- Programs with `std/ui` run on iOS with the controls of the system.
- `--target=android` and `--target=android-x64` do the same for Android with its NDK. `examples/android_app` is an app without Java.
- Warnings: `faroc check` lists them in `warnings` and still says `ok`, and editors show them. The first one is `W_NO_LABEL`, for a control that a screen reader has no name for.
- `Signal` and `Ui` work in WASI programs.
- `for x in it` works for every type with `next(inout self) -> Option<T>`. After `in`, a list or a range in parentheses can have `.enumerate()`, `.rev()`, `.step(n)` and `.zip(other)`; none of them makes a new list.
- `@rows for ...` gives a loop a name, and `break @rows` and `continue @rows` reach it from the loops inside.
- `m[k]` reads and `m[k] = v` sets a value of a `Map`. A key that is not there stops the program and is in the message.
- `t.0` for the parts of a tuple, `let (a, b): (u8, str) = ...`, `Point(..p, x: 3)` for a copy with some other fields, and functions inside of functions.
- Operators for your own structs and enums: `impl Add for Money`, and `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Eq` and `Ord`. Generic functions, lists and `faroc verify` use them too.
- Types that contain themselves: `enum Expr { Num(i64), Add(Expr, Expr) }`, `struct Node { next: Option<Node> }`. Making a list of a million such values and dropping it does not use up the stack.
- The Wasm and native backends compile contracts with `forall` and `exists`.
- `?` works on an `Option` in a function that returns one. `std/core` has the methods `map`, `and_then`, `unwrap_or`, `filter`, `ok_or`, `is_ok`, `is_err`, `map_err` and `ok` for `Option` and `Result`.
- The result of a closure takes its type from the place of the call: `let x: u8 = f(|n| 2)`. A type that nothing decides is an error (`E_CANNOT_INFER`), no longer broken C.
- `f64` and `f32` math in `std/core`: `sqrt`, `pow`, `exp`, `log`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `floor`, `ceil`, `round`, `trunc`, `is_nan`, `is_infinite`, `is_finite`, plus built-in `to_bits`/`from_bits` on every backend. Written in pure Faro so C, Wasm/WASI, native ARM64/x86-64 and freestanding produce bit-identical results (0 ULP for `sqrt` and rounding; <= 1 ULP for `exp`/`log`/`pow`/`sin`/`cos`/`atan`/`asin`/`acos`/`atan2`; <= 3 ULP for `tan`).
- Exact `str.parse_f64() -> Option<f64>` (correctly rounded to nearest-even, round-trips `to_string()` bit-for-bit on C and WASI).
- Number and text formatting in `std/text`: `f64.to_fixed(n)`, `f32.to_fixed(n)`, `to_hex()` and `to_bin()` on integers, and `str.pad_left(width, fill)` / `str.pad_right(width, fill)`.
- `for (k, v) in map`, `map.keys()` and `map.values()`. A `Map` keeps the order in which its keys came, on every backend; a `remove` puts the last entry in the place of the one that left. It also takes less memory.
- Text has `<`, `<=`, `>` and `>=`, by its bytes. Every built-in type can have methods and traits (`impl Show for i64`, `impl<T> Vec<T>`, `impl Vec<String>`). An enum without values can be the key of a `Map`.
- `std/collections` works with any type: `Vec<T>` has the methods `map`, `filter`, `fold`, `find`, `sorted`, `sorted_by` (stable) and more, and there are `Deque<T>` and `Set<K>`. `std/text` gives text `split`, `lines`, `find`, `replace`, `repeat`, `to_upper` and `to_lower`, and `std/core` gives numbers `abs`, `min` and `max`.
- `faroc verify` understands structs, enums, tuples, `Option`, `Result`, lists, text, integers of every width, `match`, `?`, `defer`, `old`, `forall`, `exists`, methods and `inout` parameters. It used to skip functions with any of them.
- `faroc verify` shows the inputs that break a contract, and finds simple loop invariants that nobody wrote down.
- `invariant` on `for i in a..=b`, `for x in list` and `for inout x in list`.
- `faroc verify` proves invariants inside closures. What holds where the closure is made holds in it too, for variables that nothing changes: a `require`, the `if` around it, an invariant. One that is not proved this way is skipped, not failed.
- A backslash in a text before a sign that it does not belong to is an error (`"\d"`); it used to get lost. `r"\d"` has no escapes.
- `std/regex` works on characters: `.`, `[à-ü]` and `[^a]` stand for whole ones, and `\D`, `\W` and `\S` are new. A pattern with an escape that it does not know matches nothing.
- `faroc run`, `check` and `test` with one file from `src/` or `tests/` of a package take the rest of the package along. `faroc test` runs the tests of that file only.
- The language server checks a package once for many changes that come together, and tells editors about the other open files too. It no longer shows errors for files that lie beside a package or have none.
- `Io.has_input()` says whether `Io.read_line` and `Io.read_exact` have something to read without waiting.
- Every error of `faroc check` and `faro_check` has a `code` (`E_TYPE_MISMATCH`), which stays the same when its text changes. Errors of the parser have `E_SYNTAX`.
- Rust written out of habit (`&x`, `Vec::new()`, `println!`, `.clone()`, `if let`, `a += 1`, lifetimes and 14 more) gets an error of its own, `E_RUSTISM_*`, that says what Faro has instead.
- `faroc check` and `faro_check` say with an error which edit mends it (`verified_patches`), and whether the whole program is correct after it. Editors offer the same edits, now for syntax errors too.
- `faroc test --verify` runs each contract on random inputs, shows one that breaks it, and tells how many wrong versions of the function the contract and the tests catch, and which not. `faroc audit --verify` shows the result.
- `faroc test --json` reports a failed test and errors of the compiler as JSON too.
- `faroc explain <code>` and the MCP tool `faro_explain` explain an error with a wrong and a right example. [spec/errors.md](spec/errors.md) has all of them, and `make test-errors` compiles the examples.
- `E_UNUSED_VALUE` for a `Result` that nobody looks at, and for statements without an effect like `x == 5`. `E_UNREACHABLE_ARM` for arms of a `match` that never run.
- `faroc help`, `faroc <command> --help`, and `faroc spec --ai`, which prints the language on a few pages for a model.
- `String.fmt("{} {}", [a])` is an error while compiling, not while running.
- `faroc audit` prints the audit view that the specification describes: types, signatures, comments, exact errors, capabilities, contracts and their proofs, `with` bindings and everything unsafe, without function bodies. `--json` gives the same facts to tools, and the MCP tool `faro_audit` takes a `path` as well as `code`. It used to print counts.
- `faroc audit --baseline` reports changed methods, constants and statics that a contract uses, and compares what `old(...)` stands for.
- `faroc build --release` (`-O3`, link-time optimization) and `--hardened` (stack protector, fortified libc calls, PIE); tail calls to the same function become loops, and constants are folded.
- `unsafe { ... }` blocks, required for raw hardware access. `faroc audit` counts them.
- Checker errors for aliased `inout` arguments, escaping views, use after move, unconsumed `unique` values and missing returns.
- Dependencies can be limited with `allow_caps` in `faro.toml`. `faro.lock` records a SHA-256 per package, and `--frozen` refuses to build when it does not match.
- `faroc verify --bitvec` also proves that arithmetic does not overflow.
- `make test-sanitizers`, `make test-fuzz` and `make test-diff` (the C11, ARM64, x86-64 and Wasm backends must agree on random programs).
- `T.wrapping_add(a, b)`, `T.wrapping_sub(a, b)` and `T.wrapping_mul(a, b)` for every integer type, on all three backends and in `faroc verify`.
- The checker reports undefined names and functions (`E_UNDEFINED_IDENT`) wherever they are read, and `unique` values still unconsumed at a `?` (`E_UNIQUE_NOT_CONSUMED`). The C compiler used to find the first; nothing found the second.
- A type checker. It reports wrong argument, return, field and element types (`E_TYPE_MISMATCH`, `E_ARG_MISMATCH`, `E_RET_MISMATCH`), missing or unknown fields, methods and enum variants, mixed integer widths, numbers that do not fit their type, conditions that are not `bool`, a missing `inout`, and contracts that are not pure (`E_CONTRACT_IMPURE`). 1.0.0 announced part of this, but the self-hosted compiler never had it: most of these reached the C compiler, and some compiled silently.
- `.await` and tasks that wait. A function with `uses [Async]` is called with `.await` (`E_AWAIT`), and `s.spawn(|| f().await)` starts a task on the same thread. Others go on while one waits for the network, a channel or `Clock.sleep_ms`.
- A server in `std/http` for HTTP/1.1 (connections that stay open, several requests in one packet, chunked bodies) and HTTP/2: `http_listen`, `http_serve`, `http_stop`, bodies in parts both ways, and limits for size, time and number. `make test-http` sends it slow, broken and hostile requests.
- `std/crypto` has ChaCha20-Poly1305 (`chacha20_poly1305_seal`, `chacha20_poly1305_open`), Ed25519 signatures, X25519 key exchange, HKDF-SHA-256, SHA-512 and `random_bytes`. `make test-vectors` runs 1313 test vectors of Project Wycheproof. Nobody outside the project has audited this code.
- `ConnPool` in `std/net`, and `http_pool_get` and `http_pool_send` in `std/http`, which keep connections open.
- `StringBuilder.push_bytes(Slice<u8>)` and `Net.tcp_shutdown(fd, is_write)`.
- Dependencies by version from a registry, which is a git repository with one text file for each package: `[registry] url = "..."` and `json = "1.2"` in `faro.toml`, and `faroc pkg add`, `update`, `search`, `publish` and `yank`. A program gets the lowest version that is enough for all who ask, and the code must have the SHA-256 that the registry records.
- Releases carry a bill of materials (`make sbom`: the compiler and all std packages), and signed statements of the commit and workflow that made them (`gh attestation verify`) once the repository is public. `make test-sbom` checks the document against the CycloneDX 1.5 schema.
- `faroc test --coverage` shows which lines the tests did not run, and `--coverage=<file>` writes LCOV. `faroc run --profile` shows which functions use the processor, in all threads, and `--profile=<file>` writes stacks for flame graph tools.
- `faroc debug <file>` starts lldb (or gdb) on a program. In lldb, `locals` shows variables with the names, types and values of the source.
- `Process.run(program, args)` runs a program on the same terminal and gives its exit code.
- `faroc lsp` knows types: after a dot it offers the fields, methods and variants of that type with their signatures, and elsewhere the variables in scope, also while the line does not parse yet. Hover, go to definition, references and rename tell a local variable, a field of one struct and a method of one type from others of the same name, and reach into other packages.
- Errors about unknown names, fields, methods and variants suggest the closest known one (`did you mean 'x'?`), and editors can apply it.
- Type errors carry a line and column, and `faroc check`, the language server and `faro_check` list all of them (`errors` in the JSON output).
- Errors as the specification writes them: `fail e`, error sets `T ! A | B`, `return v` for success, and `?` from a smaller error set into a larger one.
- Tuples `(a, b)` as types, values and patterns, in `let` and `for` too. Patterns nest (`Err(DbErr.NotFound)`, `(0, Some(n))`) and match strings; a match arm can be `return`, `break`, `continue` or `fail`.
- Named arguments (`resize(width: 3, height: 4)`), and closure parameters without a type where the place of the closure decides it.
- `==` and `!=` on structs, enums with values, `Option`, `Result`, tuples and lists.
- Capabilities that a program declares itself: `cap Name { ... }`, an `impl` for a type, and `with { Name: value } { ... }` to bind one for a block. `uses` reaches through calls; private functions without `uses` get theirs from their bodies.
- `old(e)` in `ensure`, `onfail` for what holds after an error, `forall` and `exists` over ranges, and an `invariant` in a struct, checked whenever a literal builds it and after every function that changes it. They run as checks, and `faroc verify` uses them.
- `const`, type aliases, `comptime { ... }`, `size_of` and `align_of`, computed by the compiler.
- `for inout x in xs`, slices `xs[a..b]`, `match` on `store.get_mut(h)`, `unique` parameters taken with `take self`, blocks as values, and closures with an `inout` parameter.
- A `unique` value with a `discard(take self)` method is discarded when `fail` or `?` leaves the function, the last one first.
- `Store<T>` with `Handle<T>`, `Shared<T>`, `Signal<T>` with `Ui` and `View`, `Atomic<T>` in statics, and `Mmio<T>` with `Volatile<T>` registers. Tests see registers as plain memory.
- `i8`, `i16`, `u16` and `isize` as full integer types with checked arithmetic, and `char` with literals, patterns, `str.chars()`, `StringBuilder.push_char` and conversions. The names used to be accepted but did not compile.
- Enums with type parameters (`enum Tree<T> { Leaf(T), Node(Vec<Tree<T>>) }`).
- `static str` as a type of its own that structs, enums and statics can hold; only literals and other `static str` values fit it.
- `Ptr<T>` and `MutPtr<T>` for functions of C and raw memory, `PanicInfo` for `@panic_handler`, and 16-bit registers.
- Functions that return `Never`; the checker makes sure that they cannot reach their end.
- `static Slice<T>`, a table that the compiler puts into the program. `Atomic<bool>`, `compare_exchange`, and memory orders that reach the generated C code. `SpinLock<T>` and `Mutex<T>` for statics, used through `with`.
- Packages are name spaces: two packages can define the same name. `use std.text` allows `text.split(...)`, `use std.text.{split}` picks one name, and `mod m { ... }` allows `m.name`.
- `faroc` uses the C compiler that `CC` names. The object cache empties itself when it holds more than 400 files.
- `f(inout place)` on a closure of type `fn(inout T)`.
- `task.scope(|s| { ... })` with `s.spawn(|| ...)` on the same thread and `s.spawn_parallel(|| ...)` on a thread of its own. Parallel tasks can change variables around them; the checker rejects two uses of such a variable (`E_INOUT_ALIAS`) and values that threads cannot share (`E_NOT_SENDABLE`). The first error ends the scope.
- `String.fmt`, `parse_u64` and `parse_i64` on text, and methods on values of generic types.
- `while` loops accept `invariant` and `decreases` clauses, and `for i in a..b` accepts `invariant`. Invariants are checked at run time on all three backends, and `faroc verify` uses both to prove loops ([examples](examples/verified_loops/verified_loops.faro)).
- `faroc audit --baseline` and the MCP tool `faro_audit_diff` compare contracts by meaning with Z3 instead of counting clauses, and report changed functions that contracts call (`CONTRACT_HELPER_CHANGED`).
- `faroc build`, `run`, `test` and `bench` reuse C objects from `.faro-cache/obj`, keyed by the SHA-256 of the C source, runtime header, flags and C compiler version. With `--debug` on macOS the debug info stays in those objects; run `dsymutil` on the binary to keep a copy.
- `std/testing` has property tests: `prop_check_i64`, `prop_check_i64_pair`, `prop_check_vec_i64` and `prop_check_str` try boundary values and random ones, and report a shrunk input on failure. `make test-properties` applies them to std packages.
- The WebAssembly and ARM64 backends compile floats, `str`, structs, enums, tuples, `Option`, `Result`, `match`, `?`, `inout`, generics, methods and every integer type. They used to handle only functions on numbers up to 64 bits. A note names each public function that they leave out, and why.
- `faroc build --emit=x64-obj`, `--emit=x64-elf` and `--emit=arm64-elf` write objects for Intel Macs and for Linux. All native objects come from one code generator, which gives registers to the locals that are used most.
- `faroc build --emit=wasi` compiles a program with text and console output into a module that a WASI host runs.
- Large programs are compiled in parts, up to four at a time, and `.faro-cache/obj` keeps each part. After a change inside one function only its part is compiled again: for `faroc` itself 3.5 s instead of 20.8 s, and 9.8 s from scratch.
- Reading, writing and extending a `Vec` no longer calls the runtime for each element. Loops over lists take about a third of the time.
- `--verify-elide` also removes checks in functions without a contract, and the bounds checks of `Vec`.
- `make test-perf` fails if a program executes over 5 % more instructions than with the compiler of another git revision (`PERF_BASE`, by default `origin/main`).
- `faroc audit --sbom <pkg_dir>` prints a reproducible CycloneDX 1.5 SBOM with the source hash, capabilities and unsafe blocks of every package.
- `make test-verify-sound` runs random functions to look for contracts that were proved but do not hold. `make test-obj-cache` checks the object cache.
- `make test-fuzz-cover`: fuzzing that keeps the inputs which reach new code (17 targets for std, the HTTP server among them, and 3 for the compiler). `FUZZ_TIME=3600` runs it for hours, and `-m` makes a finding small. `make san-races` lets threads do random things to shared values under ThreadSanitizer and AddressSanitizer.
- A licence: [MIT](LICENSE).
- A [tutorial](docs/tutorial.md), and a site with it, the guide, the standard library and a playground (`make site`, `make site-serve`). The playground is the compiler itself as one WebAssembly module: programs compile and run in the page, and no server takes part. `make test-site` runs every program of the tutorial through it.
- `--emit=wasi`, and with it the playground, compiles closures and functions as values. `defer` works in every backend.
- `locals` in gdb, as in lldb (`runtime/faro_gdb.py`). `faroc debug` loads it.
- `--emit=wasi` compiles programs with `Vec`, `Map`, slices, arrays, `static str` and `to_string()` on `f64` and `f32`. `make test-wasi` compares random programs with what the C backend makes of them.
- `faroc doc` shows the comment above a definition, one section for each package named, and neither private fields nor what a dependency defines.
- `E_ENDLESS_TYPE` for a struct or enum that contains itself without a `Vec` between. The C compiler used to find these.

### Changed
- **Breaking:** what is not `pub` stays inside its package: functions, methods and fields (`E_PRIVATE`). Other packages can read a `pub` field but not change it (`E_READONLY_FIELD`).
- **Breaking:** `uses` counts through calls for built-in capabilities too, and `println`, lists, texts, closures that take variables along and other memory from the heap count as well (`E_MISSING_CAP`). Before, a `pub` function could print, or write files through another function, without saying so, and a limit on a dependency (`allow_caps`) did not see that in its private functions. A private function without `uses` now gets built-in capabilities from its body, and does not have to write them.
- **Breaking:** a `static mut` needs `unsafe { ... }` and `uses [RawMem]`; a static with an `Atomic`, `SpinLock` or `Mutex` needs `uses [Global]`. A static whose type needs the heap is an error (`E_STATIC_TYPE`), and so is a variable or parameter that holds an `Atomic`.
- **Breaking:** integer `+`, `-`, `*`, unary `-`, division by zero and out-of-range shifts trap on every backend, for signed and unsigned types. Overflow used to wrap or was undefined in the generated C. Code that relies on wrap-around, such as hashes, needs `T.wrapping_*`.
- **Breaking:** `faroc build`, `run`, `test`, `bench`, `emit-c` and `verify` refuse programs that `faroc check` rejects. They used to run only the dependency firewall.
- **Breaking:** calling an `extern` function needs `uses [Ffi]`, as the specification says, and `@export("C")` exports the function under its own name instead of `C`.
- Checked arithmetic is inlined from the new header `runtime/faro_arith.h`. The generated C and the runtime need GCC or Clang for the overflow builtins.
- Reads that only borrow no longer touch reference counts, struct fields are ordered by alignment, and the ARM64 backend keeps locals in registers. See the [measurements](docs/benchmarks/safety_perf_report.md).
- A failed check, `assert` or `panic` names the line of the Faro source: `faro trap [assert]: assertion failed at main.faro:12`. It used to name a line of the generated C file, or nothing.
- Freed blocks up to 256 bytes are kept for the next object of the same thread, and texts of one byte need none. Programs that make many small objects take 20 to 60 % less time. `--hardened` turns this off.
- The runtime and std packages limit input sizes, nesting and memory use, and resist hash flooding.
- `--verify-elide` removes only the individual checks that were proved. It used to remove every check in a proved function, including `require`.
- `faroc verify` reports `SKIPPED` instead of `FAILED` when the counterexample depends on something it does not model.

### Fixed
- A closure with a body in `{ }` that does not return a value on every way is an error (`E_MISSING_RETURN`); it stopped the program when it ran.
- `std/toml` took `["a.b"]` for `[a.b]`, and lost an empty name at the start of a path. A name that is empty or has a dot in it is now in quotes in `TomlEntry.section` and for `toml_get_*`: `a."b.c"`.
- WASI programs can keep structs of more than 60 words in a list or map.
- `Clock.sleep_ms` never ends early. On Windows and in WASI programs it did so now and then, by less than a millisecond.
- `str.slice` in WASI programs and native objects stops only inside a character, as through C. It also stopped at a byte that no character has.
- Several parameters of a function or closure can be `_`; that was broken C.
- A method of an `impl` with other parameters or another result than its trait is an error (`E_TRAIT_SIGNATURE`). Nothing noticed before.
- `faroc verify` called values a counterexample that cannot occur, when a contract compared lists or used a function with a loop. It knows what `==` of lists means now, and skips the other case.
- Dropping a very long chain of values used up the stack.
- A closure in a `for` or `match` over the result of a generic function, as in `for t in Ui.read(items)`, gave C code that did not compile when it used `t`.
- `main` returning `Result<T, E>` writes the error to standard error, with what it holds, and exits with code 1 on both the C and WASI backends, instead of discarding the error and exiting with 0.
- Generic enum literals (`let e: E<u8> = same(E.A(1))`) defer literal defaulting until the enclosing context decides their type arguments.
- `faroc verify` proves or refutes loop invariants inside closures (including closures without an explicit return type and closures that capture variables from the enclosing scope) instead of skipping them.
- A pattern above 9223372036854775807 (`18446744073709551615 =>` on a `u64`) matched 0. It is an error now, and `-9223372036854775808 =>` works.
- `const` and `static` below 0, and `char` constants, work with WASI and the native backends. The smallest number of a type (`const LOW: i64 = -9223372036854775808`) no longer becomes C that does not compile, and `let a: i8 = -128` no longer traps on WASI.
- `faroc verify` looks at a loop `invariant` in a function without a contract too. It passed over such functions without a word, also when the invariant was wrong.
- The literals in an argument of a generic call take the type that the place of the call decides. `let xs: Vec<u8> = same(same([1, 2]))` gave `1 0`, and with `--emit=wasi` also `same([1, 2])`.
- A method of `Box<i64>` could be called on a `Box<str>`, and the bounds of `impl<T: Show> Box<T>` were not checked.
- The closure in `fold(xs, 0, |a, b| a + b)` knows that the `0` is an `i64`.
- An operator or method that a generic function uses on its type parameter is looked up for each type that the function is called with. `max(p, q)` on structs passed `faroc check` and failed in the C compiler, as did `==` on them, which works now, and a struct as the key of a `Map`.
- `run` and `test` leave no C file in the temporary directory when the C compiler fails.
- The packages `compiler/faro_syntax`, `faro_check`, `faro_audit`, `faro_fmt`, `faro_pkg` and `faro_diag` are gone. They were the first versions of what `faroc` does.
- Functions that no generated program called are gone from the runtime (`faro_store_*`, `faro_shared_*`, `faro_str_fmt` and others).
- `--emit=wasi` compiles `is_some`, `is_none`, `Store`, and `None` or `[]` as an argument whose type a later argument decides.
- `Option<str>` where `Option<String>` is wanted, and the same inside `Result`, function types and generic structs, passed `faroc check` and then failed in the C compiler.
- The text of an `f64` or `f32` gives the same number back when it is read: `0.1 + 0.2` is `0.30000000000000004`, not `0.3`. Different numbers could have the same text, also in JSON.
- A program whose calls go too deep stops with `faro trap [stack]`, in tasks too. It used to die without a word. Threads have 8 MiB of stack on macOS too, where they had 512 KiB.
- An arm after `_` in a `match`, and two parameters with one name, are errors of `faroc` (`E_UNREACHABLE_ARM`, `E_DUPLICATE_DEF`) and not of the C compiler.
- `faroc check` lists the errors of every function together with all type errors. An error of the checker of moves and capabilities used to be the only one shown.
- A closure that changes a variable around it is an error (`E_CLOSURE_WRITE`). It changed its own copy, and the change was lost without a word.
- `let` holds for fields, elements, `inout` arguments and methods that change their value (`E_IMMUTABLE_ASSIGN`). Only assignments to the whole variable were refused. `faroc check` offers the edit to `let mut`.
- `let v = Vec.new()` and `let x = None`, whose type nothing gives, and constants such as `1 / 0` and `1 << 70` passed the checks and then failed in the C compiler.
- `unique` values could be consumed twice through a field, a list element, a closure, a pattern, an enum, a generic function or an `inout` parameter, and could vanish unnoticed in `make()` as a statement, `let _ =`, `Some(_)`, an assignment, or a list or `Option` that nobody emptied. The checker now follows them by their type through all of these, and `make test-unique` has a program for each. A parameter without `take` no longer counts as giving the value away, a struct with a unique field must be `unique` too (`E_UNIQUE_IN_NON_UNIQUE`), and `fail` and `?` also discard what came in as a `take` parameter.
- On Linux, `faroc run --profile` could give one of two busy threads three times the samples of the other. Each thread has its own timer now.
- Errors about what a dependency may use, and about a capability that `discard` needs, named the line after the one they meant, and the first kind no file.
- `faroc doc` leaves out no comments. It skipped empty lines when it counted, so most functions had no text or that of another one.
- A struct without fields could not be made: `A()` passed the checks and then failed in the C compiler.
- `Task.spawn_parallel` took a closure from a variable without looking at what it holds, so two threads could share what must not be shared. That is `E_NOT_SENDABLE` now.
- Leaving a `with` with an error gives up the `unique` values still owed. For one made before the `with`, a missing capability went unnoticed; for one made inside, a capability that the `with` binds was asked for again.
- `faroc verify --bitvec` skipped functions with Z3 before 4.13, which has other names for the overflow checks.
- Some errors named the internal type `__infer__` instead of the real mistake.
- Programs of more than about 600 KB of generated C could fail to build with `internal linkage but is not defined` when they use closures.
- `Map.clear()` did not compile.
- A type written without its type arguments (`static F: Atomic = Atomic.new(false)`) could stop the compiler with a trap instead of an error.
- A `defer` block used the wrong variable when a later one had the same name: in `let x = 1; defer print(x); if c { let x = 2; return }` it printed 2. `faroc verify` made the same mistake, and so could prove a contract that does not hold.
- `ensure` was checked before the `defer` blocks of a function ran, so a contract about what they change could trap although `faroc verify` had proved it. It is checked after them now.
- `defer` in a function that ends with a call of itself ran before that call.
- `faroc build --emit=wasi` says why `main` cannot be compiled. It used to say that `main` is needed.
- The runtime compiles for `wasm32` again.
- Found by fuzzing with coverage:
  - `faroc` crashed on a value whose type is not known (`let x = None`, then `x == None`), on a generic type with too few arguments, and on a chain of about 500 calls or operators. These are `E_CANNOT_INFER`, `E_TYPE_ARGS` and, above 256, `E_RECURSION_LIMIT` now.
  - Errors about types in definitions name their file.
  - `str_split` and `str_replace` trapped when the separator was a part of a character.
  - `base64_decode` and `base64url_decode_str` took several texts for the same bytes, so a token could be changed at its end and stay valid. They refuse all but one.
  - `toml_parse` read tables in tables that `toml_stringify` wrote in a form `toml_parse` refused.
  - A character literal could hold broken UTF-8, or a line break after it.
- `slice` ended the program on a byte that belongs to no character, for example a lone `0x80` after a `?`. Any client could stop a program that splits URLs, routes or tokens this way. It still refuses to cut a character.
- `std/jwt` read a token header such as `{"a":n\u00e9}` beyond a character and ended the program. It now also reads `\u0065xp` as `exp`, as other readers do, and refuses tokens with a `crit` header, as RFC 7515 demands.
- Two packages that both have a `static` list no longer get the error `'static' goes with str and Slice only`.
- `str_split(text, "")` and short flags in `std/cli` work with characters that are not ASCII.
- A program that writes to a connection the other side has closed gets an error. The signal `SIGPIPE` used to end it.
- `http_parse_request` and `http_parse_response` keep bodies that are not UTF-8 text and split anywhere without copying byte by byte.
- A git dependency with another `rev` in `faro.toml` gets the other code; the first checkout used to stay.
- `faroc audit`, `verify`, `doc`, `fmt`, `bench` and the MCP server stop with an error if a dependency cannot be had. They used to go on without it.
- `faroc fmt` no longer rewrites the fetched code of dependencies.
- The language server no longer fetches dependencies by itself; it asks to run `faroc check` first. Addresses in a manifest cannot run commands (`ext::`, or a leading `-`).
- `f64.from_f32(x) == 0.1` compiles with clang, which rejected the generated C.
- Emptying a full `.faro-cache/obj` no longer deletes what another `faroc` is writing there.
- Operands and arguments run from left to right: `x + f(inout x)` read `x` after `f` had changed it.
- A float that does not fit the integer type it is converted to traps. The result used to be undefined.
- `?` checks the `ensure` clauses of the function that it leaves.
- `let x: f64 = 1 / 2` is `0.5`; it was `0`. An integer-only operation where a float belongs is an error.
- `StringBuilder.clear()` and `String.concat` with anything but a list of texts or two texts did not compile as C. The first works, the second is an error of the checker.
- A `panic` message ends its line.
- Integer literals over 64 bits are an error and long float literals work; both crashed the compiler.
- `else { if match x { ... } { a } else { b } }` was taken for a statement without a value.
- Float results no longer depend on whether the C compiler merges a multiplication and an addition.
- A `Slice<T>` keeps the elements it shows alive. It was a bare pointer: returning `v.as_slice()` of a local list, or changing the list while a slice of it existed, read freed memory. A list that changes now copies itself first, and the slice keeps what it had. `FaroSlice` has a new field `owner`. `slice` and `is_empty` work on `[T; N]`.
- `[T; N]` is a value everywhere: as an argument, result, `inout` parameter, element, field, closure capture, enum value and type argument, in `for`, and with `==`. `let b: [i64; 3] = a` used to give zeros without a word, and most other uses did not compile. Arrays of strings and structs are copied and dropped with their elements. A C function sees `const T *` (`T *` for `inout`).
- `let x = Some(value)`, `Some(Some(v))` and lists of lists without a written type; the generated C lacked their types.
- `for i in a..=b` in code that runs while compiling left out the last pass.
- Syntax errors name the file they are in.
- With GCC, a comparison that always has the same answer (`a_u8 <= 255`) did not compile.
- Statics with a struct type compiled only as a whole; reading a field failed in the C compiler. A value that the compiler could not compute, such as `Some(1)`, silently became zero.
- Threads raced on the reference counts of values inside a shared value, such as the vectors in a `Vec<Row>`, and could free one that was still in use. All counts are atomic from the moment a program starts its first thread.
- `Vec<Vec<T>>` and `Vec<StringBuilder>` did not compile, a struct field or enum payload that was the first use of a tuple size got the wrong fields, and an `if` without `else` on one line was an error inside a block with a value.
- `unique` values from a call with `?` were not tracked, so nothing reported one that was never consumed. A plain `self` method no longer counts as consuming the value; `take self` does.
- Struct literals with an array field, closures inside generic functions and `Option<Option<T>>` of a struct did not compile.
- `--emit=lib` tried to export a public generic function when its parameters were plain numbers, and the library did not compile.
- Two `faroc run` or `faroc bench` commands at the same time overwrote each other's files.
- `faroc test` failed to compile when an old `faro_rt.h` lay in `/tmp`. Every run now has its own files, and removes them.
- `faroc` started by path uses the runtime next to it. It used to prefer an older installed copy.
- `faroc run` kept all output until the program ended, and gave it no input. Now both go through while it runs.
- With `--debug`, the line numbers ran ahead inside each statement, so breakpoints stopped too early and stack traces named wrong lines.
- `faroc lsp` renamed every word that was spelled like the one at the cursor. A rename now changes nothing if the file has a syntax error, or if the type before one of the `.name`s is not known.
- `faroc lsp` counted columns in bytes; editors count UTF-16 units, so positions were wrong after text such as `"你好"`.
- `faroc lsp` offered to add a missing capability to the open file when the error was in another one.
- `faroc lsp` and the MCP tool `faro_check` marked the line below the error for several checker errors; `faroc check` did for `E_UNIQUE_NOT_CONSUMED` and `E_UNSAFE_REQUIRED`.
- The bare-metal ARM64 example uses only features the compiler has, and `make test-examples` compiles it. It had stopped parsing.
- `std/testing` and `std/text` can be used in one program. Both defined `str_contains`.
- `faroc verify` could report `PROVED` for functions that break their contract: assignments inside `if`, `else` and `unsafe` were ignored, as were array stores; unsigned wrap-around, division of negative numbers and `u64` literals above the `i64` maximum were modelled wrongly.
- `ensure` read a local variable that shadowed a parameter instead of the parameter.
- The dependency firewall (`allow_caps` in `faro.toml`) was not enforced inside contracts.

## [1.0.0] - 2026-12-22

### Added
- **M1 (`v0.7.0`) — Static Type, Capability & Exhaustiveness Checker (`compiler/faroc/src/checker.faro`)**:
  - Compile-time type checking (`E_TYPE_MISMATCH`, `E_ARG_MISMATCH`, `E_RET_MISMATCH`), undefined symbol/field/variant checks, and immutable binding assignment rejection (`E_IMMUTABLE_ASSIGN`).
  - Transitive explicit capability enforcement (`E_MISSING_CAP` for `Alloc`, `Io`, `Fs`, `Net`, `Clock`, `Rand`, `Env`, `Process`), exhaustive `match` checking (`E_NON_EXHAUSTIVE_MATCH`), and nested generics (`Map<i64, ...>`, `Vec<Option<T>>`).
- **M2 (`v0.7.5`) — Production POSIX Runtime Primitives (`runtime/faro_rt.{h,c}`)**:
  - `Fs.append` (`O_APPEND`), `Fs.rename` (atomic replace), `Fs.file_size`, `Env.current_dir`, and `Env.set_var`, enabling `O(1)` WAL appends and atomic compaction in `std/kv`.
  - DNS hostname resolution via `getaddrinfo` in `Net.tcp_connect`, `Net.tcp_set_timeout_ms` (`SO_RCVTIMEO`/`SO_SNDTIMEO`), `Process.install_sigint_handler()` / `Process.should_exit()`, and thread-safe `ChanStr` (`FaroChanStr`).
- **M3 (`v0.8.0`) — Pure-Faro Wasm Backend, Z3 Elision & Benchmarks**:
  - Zero-dependency pure-Faro WebAssembly 1.0 emitter (`compiler/faroc/src/wasm.faro`, `faroc build --emit=wasm`) verified via Node.js `WebAssembly.instantiate`.
  - Perceus RC move optimization on return/borrowed paths, bare-metal `--freestanding` support for `Mmio<T>`/`Volatile<U>`/`@repr(C)`/`@section`/`@panic_handler`, `faroc emit-c --verify-elide`, `@bench` + `faroc bench`, and `faroc test --filter` / `--json`.
- **M4 (`v0.8.5`) — 21-Package Enterprise Standard Library**:
  - Higher-order collection combinators in `std/collections` (`vec_map_i64`, `vec_filter_i64`, `vec_fold_i64`, `vec_any_i64`, `vec_all_i64`, `vec_map_str`, `vec_filter_str`).
  - `std/crypto` additions: `pbkdf2_hmac_sha256_hex` (RFC 2898 / 6070), `chacha20_xor` (RFC 8439), and `crc32` (IEEE 802.3).
  - `std/http` additions: `http_format_request`, `http_post`, and `http_format_cors_response`.
  - New packages: `std/compress` (LZ77 + Adler-32) and `std/db` (embedded WAL-backed document store with collections and secondary queries).
- **M5 (`v0.9.0`) — 9-Provider LSP, VS Code Upgrade & Project Tooling**:
  - Expanded `faroc lsp` with `textDocument/documentSymbol`, `textDocument/references`, `textDocument/rename`, and `textDocument/codeAction` (QuickFix for missing `uses [...]` capabilities & document formatting) alongside diagnostics, hover, definition, completion, formatting, and inlay hints.
  - Upgraded `editors/vscode-faro` to wire all 9 LSP providers + commands (`Faro: Run File`, `Faro: Test Package`, `Faro: Verify File (Z3)`), plus `faroc check --json`, `faro.lock`, and recursive directory `faroc fmt <dir>`.
- **M6 (`v1.0.0` GA) — Full-Stack Production Service, Zero-Rust Installer & Release Docs**:
  - Added [`examples/production_service/`](examples/production_service/) combining HTTP `POST /users` & `GET /me` & `GET /health` (CORS), `std/uuid`, PBKDF2-HMAC-SHA256, HS256 JWT, `std/db` persistence, `std/log` JSON logging, `SIGINT` graceful shutdown, and Z3-proved `ledger_apply_delta`.
  - Added [`scripts/install.sh`](scripts/install.sh) for zero-Rust one-step C11 installation (`$PREFIX/bin/faroc` + `$PREFIX/share/faro/{runtime,std}`).
  - Added empirical performance report [`docs/benchmarks/v1_perf_report.md`](docs/benchmarks/v1_perf_report.md) and regenerated 21-package [`docs/std-api.md`](docs/std-api.md).

### Changed
- Bumped compiler (`compiler/faroc`), `faroc lsp`, `faroc mcp`, `Makefile` (`DIST_VERSION`), and editor packages (`editors/vscode-faro`, `editors/zed-faro`, `editors/tree-sitter-faro`) to `1.0.0`.
- Refreshed 3-stage deterministic fixed-point seed [`bootstrap/faroc.c`](bootstrap/faroc.c) for `faroc 1.0.0`.

## [0.6.0] - 2026-12-22

### Added
- **Arbitrary-type `Result<T, E>` monomorphization**: dynamically emits `FaroRes_<Ok>__<Err>` structs with Perceus dup/drop, `Ok`/`Err` constructors, `match`, and postfix `?` propagation for any user or built-in payload and error types.
- **`trait` & `impl Trait for Type`**: static trait dispatch with compile-time method completeness checks (`E_MISSING_TRAIT_METHOD`).
- **Capturing closures**: fat RC-managed `FaroClosure_<Sig>` closures capturing outer primitive and heap (`String`/`Vec`) locals with `faro_rt_live_allocs() == 0`.
- **Pure-Faro `faroc mcp`**: zero-dependency stdio JSON-RPC 2.0 MCP server (NDJSON & `Content-Length`) exposing `faro_check`, `faro_audit`, `faro_verify` (live Z3), `faro_doc`, and `faro_std_list`, gated by `make test-mcp`.
- **`std/kv`** (19th std package): zero-dependency persistent Write-Ahead Log (WAL) key-value store with SHA-256 per-record integrity checks, crash recovery, corrupted tail resilience, and compaction.
- **`examples/api_server` JWT + KV**: added `/auth/token`, `/auth/me` (`Authorization: Bearer <jwt>`), and `std/kv` persistence verification.

## [0.5.0] - 2026-12-22

### Added
- **Source-mapped C11 debug emission (`--debug`)**: `faroc emit-c --debug`, `faroc build --debug`, and `faroc run --debug` emit `#line` directives mapping generated C11 back to `.faro` source files for DWARF/LLDB/GDB debugging.
- **Tier 3 SMT contract verification (`faroc verify`)**: Translates pure `i64`/`bool` functions with `contract { require ...; ensure ...; }` clauses into SMT-LIB (`QF_LIA`) and invokes `z3` to report `PROVED (Z3)`, `FAILED (counterexample)`, or `SKIPPED (non-linear/loop)`.
- **Automatic documentation generator (`faroc doc`)**: Extracts `pub struct`, `pub enum`, and `pub fn` signatures and capability effects (`pure` vs `uses [...]`) into Markdown API reference files (`faroc doc [-o <out.md>] [--title <T>] <file_or_dir ...>`).
- **4 new enterprise `std/` packages** (18 packages total, 65 `@test`s, 0 memory leaks):
  - `std/regex` (`RegexMatch`, `regex_is_match`, `regex_find`, `regex_find_all`)
  - `std/toml` (`TomlKind`, `TomlEntry`, `TomlDoc`, `toml_parse`, `toml_get_str`, `toml_get_int`, `toml_get_bool`, `toml_stringify`)
  - `std/uuid` (`uuid_v4`, `uuid_v4_from_bytes`, `uuid_is_valid`, `uuid_is_v4`)
  - `std/jwt` (`JwtVerifyResult`, `base64url_encode_bytes`, `base64url_encode_str`, `base64url_decode_str`, `jwt_sign_hs256`, `jwt_verify_hs256`)
- **Documentation & release automation**:
  - [Faro Language & Toolchain Guide](docs/guide.md)
  - Auto-generated [Standard Library API Reference](docs/std-api.md)
  - Multi-platform release workflow [`.github/workflows/release.yml`](.github/workflows/release.yml) for `linux-x64` and `macos-arm64` with `SHA256SUMS.txt`.

### Changed
- `faroc` version bumped to `0.5.0` with updated frozen 3-stage fixed-point seed (`bootstrap/faroc.c`).
- Updated [std/README.md](std/README.md) and [README.md](README.md) for all 18 `std/` packages and new CLI subcommands.

## [0.4.0] - 2026-12-22

### Added
- **Generics & closures**: Compile-time monomorphization of generic structs and functions (`Box<T>`, `fn identity<T>(x: T) -> T`), plus closure expressions (`|x: i64| x + 1`) and `fn(...) -> ...` values.
- **Structured OS-thread parallelism**: `Task.scope_begin()`, `Task.spawn_parallel(scope, fn, arg)`, and `Task.scope_end(scope)` backed by deterministic POSIX pthreads and multi-threaded RC handoff (`faro_rc_mark_mt`).
- **`faroc run` & automatic runtime discovery**: One-step compile-and-run command with automatic `runtime/` discovery relative to the executable or `PREFIX/share/faro/runtime`.
- **Enhanced `faroc lsp` & Zed editor support**: Exact line/column diagnostics, dot/symbol completion, capability/contract inlay hints, hover, go-to-definition, and canonical formatting; added `editors/zed-faro` with Tree-sitter queries, gutter runnables, and tasks.
- **Commercial showcase examples**: Multi-threaded JSON REST API microservice (`examples/api_server`) and RFC 4180 CSV CLI (`examples/csv_cli`).

## [0.3.0] - 2026-12-22

### Added
- **Error propagation & deterministic cleanup**: `?` operator for `Result<T, E>` / `Option<T>`, `Ok`/`Err` codegen, `defer` LIFO scope cleanup, built-in `Map<K, V>`, `f32`/`f64`, `for ... in` loops, and `faro.toml` package/dependency resolution.
- **CLI & toolchain**: `faroc init [--lib]`, `faroc fmt [--check]`, `faroc lsp` stdio JSON-RPC server, C ABI static library emitter (`faroc build --emit=lib --header ... --prefix ...` with `examples/c_abi_embed`), and `make install` / `make dist`.
- **Synchronization & I/O runtime**: Thread-safe `AtomicI64`, `MutexI64`, `ChanI64`, `Fs` directory ops, `Clock`, `Rand` CSPRNG, and `Net` POSIX TCP.
- **8 new `std/` packages**: `std/crypto`, `std/time`, `std/log`, `std/fs`, `std/net`, `std/sync`, `std/http`, and `std/csv`.

## [0.2.0] - 2026-12-21

### Added
- **100% self-hosted zero-Rust cutover**: Replaced the Rust workspace with the pure-Faro compiler (`compiler/faroc/`), frozen ISO C11 bootstrap seed (`bootstrap/faroc.c`), and 3-stage deterministic fixed-point verification (`make verify-fixed-point`).
- **Standalone C11 runtime**: Top-level `runtime/faro_rt.{h,c}` (Perceus exact RC + FBIP in-place reuse + `--check-leaks`) and zero-libc `runtime/faro_rt_freestanding.h`.
- **Freestanding & `@test` support in `faroc`**: `faroc emit-c --freestanding` and `faroc test` native test runner.
- **Initial 6 modular `std/` packages**: `std/core`, `std/collections`, `std/text`, `std/path`, `std/cli`, and `std/testing`.

## [0.1.0] - 2026-12-21 (`v1-rust-bootstrap`)

### Added
- **Initial Rust bootstrap toolchain (`crates/`)**: Archived permanently at git tag **`v1-rust-bootstrap`**.
- **Language specification & AI ergonomics**: Strict LL(1) grammar (`spec/grammar/faro.ebnf`), AI primer (`spec/ai-primer.md`), and std card (`spec/ai-std-card.md`).
- **Targets & verification**: Native zero-dependency `faro-wasm` emitter, QEMU AArch64 PL011 UART bare-metal kernel (`examples/baremetal_qemu_arm64/`), and Phase 0a/0b benchmark suite.
