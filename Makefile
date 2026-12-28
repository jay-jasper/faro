CC ?= cc
CFLAGS ?= -std=c11 -Wall -Wextra -Werror -O2
SAN_CFLAGS := -std=c11 -Wall -Wextra -Werror -O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined
ifeq ($(shell uname -s),Darwin)
SAN_ENV := ASAN_OPTIONS=detect_leaks=0 UBSAN_OPTIONS=print_stacktrace=1:halt_on_error=1
else
SAN_ENV := UBSAN_OPTIONS=print_stacktrace=1:halt_on_error=1
endif
PREFIX ?= /usr/local
# For the bare-metal example, which has ARM64 instructions in it.
ARM64_CC ?= $(if $(filter arm64 aarch64,$(shell uname -m)),$(CC),clang --target=aarch64-none-elf)
DIST_VERSION ?= 2.0.0

COMPILER_SRCS := \
	compiler/faroc/src/ast.faro \
	compiler/faroc/src/lexer.faro \
	compiler/faroc/src/parser.faro \
	compiler/faroc/src/codegen.faro \
	compiler/faroc/src/checker.faro \
	compiler/faroc/src/names.faro \
	compiler/faroc/src/elab.faro \
	compiler/faroc/src/typeck.faro \
	compiler/faroc/src/project.faro \
	compiler/faroc/src/registry.faro \
	compiler/faroc/src/lsp.faro \
	compiler/faroc/src/model.faro \
	compiler/faroc/src/verify.faro \
	compiler/faroc/src/doc.faro \
	compiler/faroc/src/audit.faro \
	compiler/faroc/src/mutate.faro \
	compiler/faroc/src/rustisms.faro \
	compiler/faroc/src/mcp.faro \
	compiler/faroc/src/lower.faro \
	compiler/faroc/src/wasm.faro \
	compiler/faroc/src/wasi.faro \
	compiler/faroc/src/native.faro \
	compiler/faroc/src/main.faro

COMPILER_TEST_SRCS := \
	compiler/faroc/src/ast.faro \
	compiler/faroc/src/lexer.faro \
	compiler/faroc/src/parser.faro \
	compiler/faroc/src/codegen.faro \
	compiler/faroc/src/checker.faro \
	compiler/faroc/src/names.faro \
	compiler/faroc/src/elab.faro \
	compiler/faroc/src/typeck.faro \
	compiler/faroc/src/project.faro \
	compiler/faroc/src/registry.faro \
	compiler/faroc/src/lsp.faro \
	compiler/faroc/src/model.faro \
	compiler/faroc/src/verify.faro \
	compiler/faroc/src/doc.faro \
	compiler/faroc/src/audit.faro \
	compiler/faroc/src/mutate.faro \
	compiler/faroc/src/rustisms.faro \
	compiler/faroc/src/mcp.faro \
	compiler/faroc/src/lower.faro \
	compiler/faroc/src/wasm.faro \
	compiler/faroc/src/wasi.faro \
	compiler/faroc/src/native.faro \
	compiler/faroc/tests/frontend_test.faro

.PHONY: test-ui test-ios test-android test-contracts test-perf check-all bootstrap verify-fixed-point test-std test-compiler test-lang test-c-abi test-os-primitives test-bare test-lsp test-mcp test-errors test-unique test-http test-tls test-vectors test-examples test-qemu test-verify-doc test-rattle-verify test-wasm test-wasi test-site test-arm64 test-diff test-verify-sound test-obj-cache test-watch test-properties test-sbom test-pkg test-sanitizers test-fuzz site site-serve test-site install dist clean

check-all: bootstrap verify-fixed-point test-std test-compiler test-lang test-c-abi test-os-primitives test-bare test-lsp test-mcp test-errors test-unique test-contracts test-http test-tls test-vectors test-examples test-qemu test-verify-doc test-rattle-verify test-wasm test-wasi test-site test-arm64 test-diff test-verify-sound test-obj-cache test-watch test-properties test-sbom test-pkg test-ui

# MinGW-w64; faroc links the same for the programs that it builds.
ifeq ($(OS),Windows_NT)
CC := gcc
EXE := .exe
LDLIBS := -static -Wl,--stack,67108864 -lws2_32 -lbcrypt -lshell32
endif

build/faroc: bootstrap/faroc.c runtime/faro_rt.c runtime/faro_rt_windows.h runtime/faro_rt.h runtime/faro_arith.h runtime/faro_verify.h
	@mkdir -p build
	$(CC) $(CFLAGS) -Iruntime bootstrap/faroc.c runtime/faro_rt.c -pthread $(LDLIBS) -o build/faroc

bootstrap: build/faroc

verify-fixed-point: build/faroc
	@mkdir -p build
	./build/faroc --version
	./build/faroc emit-c --check-leaks -o build/faroc_next.c $(COMPILER_SRCS)
	diff -u bootstrap/faroc.c build/faroc_next.c

test-std: build/faroc
	@mkdir -p build
	./build/faroc test --rt runtime -o build/test_core std/core
	./build/faroc test --rt runtime -o build/test_collections std/collections
	./build/faroc test --rt runtime -o build/test_text std/text
	./build/faroc test --rt runtime -o build/test_path std/path
	./build/faroc test --rt runtime -o build/test_cli std/cli
	./build/faroc test --rt runtime -o build/test_testing std/testing
	./build/faroc test --rt runtime -o build/test_crypto std/crypto
	./build/faroc test --rt runtime -o build/test_time std/time
	./build/faroc test --rt runtime -o build/test_log std/log
	./build/faroc test --rt runtime -o build/test_fs std/fs
	./build/faroc test --rt runtime -o build/test_net std/net
	./build/faroc test --rt runtime -o build/test_sync std/sync
	./build/faroc test --rt runtime -o build/test_http std/http
	./build/faroc test --rt runtime -o build/test_csv std/csv
	./build/faroc test --rt runtime -o build/test_regex std/regex
	./build/faroc test --rt runtime -o build/test_toml std/toml
	./build/faroc test --rt runtime -o build/test_uuid std/uuid
	./build/faroc test --rt runtime -o build/test_jwt std/jwt
	./build/faroc test --rt runtime -o build/test_kv std/kv
	./build/faroc test --rt runtime -o build/test_compress std/compress
	./build/faroc test --rt runtime -o build/test_db std/db
	./build/faroc test --rt runtime -o build/test_tls std/tls
	./build/faroc test --rt runtime -o build/test_ui std/ui
	./build/faroc emit-c --freestanding -o build/std_core_fs.c std/core
	$(CC) -std=c11 -ffreestanding -fno-builtin -Wall -Wextra -Werror -Iruntime -c build/std_core_fs.c -o build/std_core_fs.o

test-compiler: build/faroc
	@mkdir -p build
	./build/faroc test --rt runtime -o build/test_faroc $(COMPILER_TEST_SRCS)

# The language the specification describes: programs that use it, and how many files of the
# specification and its benchmarks the compiler accepts. Raise the number when more pass.
SPEC_ACCEPTED := 55
test-lang: build/faroc
	@for f in compiler/faroc/tests/lang/*_test.faro; do ./build/faroc test --rt runtime $$f || exit 1; done
	sh tools/spec_accept.sh ./build/faroc $(SPEC_ACCEPTED)
	sh tools/spec_tests.sh ./build/faroc 30

test-c-abi: build/faroc
	@mkdir -p build
	./build/faroc build --emit=lib --rt runtime --prefix faro_core --header build/faro_core_api.h -o build/libfaro_core.a std/core
	$(CC) -std=c11 -Wall -Wextra -Werror -Ibuild examples/c_abi_embed/host.c build/libfaro_core.a -pthread $(LDLIBS) -o build/c_abi_host
	./build/c_abi_host

test-os-primitives: build/faroc
	@mkdir -p build
	./build/faroc emit-c --freestanding -o build/os_kernel.c examples/os_kernel_primitives/kernel.faro
	$(CC) -std=c11 -ffreestanding -fno-builtin -Wall -Wextra -Werror -Iruntime -c build/os_kernel.c -o build/os_kernel.o
	@if nm -u build/os_kernel.o | grep -E 'malloc|free|printf|faro_rc_'; then \
		echo "ERROR: freestanding kernel object references forbidden libc/RC symbols" >&2; \
		exit 1; \
	fi
	$(CC) -std=c11 -Wall -Wextra -Werror -Iruntime examples/os_kernel_primitives/sim_host.c build/os_kernel.o -o build/os_kernel_sim
	./build/os_kernel_sim

test-bare: build/faroc
	python3 tools/bare_test.py ./build/faroc

test-lsp: build/faroc
	python3 -c 'import json, subprocess; frame=lambda o: (lambda b: f"Content-Length: {len(b)}\r\n\r\n".encode("ascii")+b)(json.dumps(o).encode("utf-8")); doc="struct Point { x: i64 }\nenum Mode { Fast, Safe }\ntrait Measurable { fn size(self) -> i64 }\npub fn add(a: i64, b: i64) -> i64 uses [Alloc] contract { require a >= 0 } {\nreturn a + b\n}\nfn caller() -> i64 uses [Alloc] {\n    return add(1, 2)\n}\n"; comp_doc="fn f() {\n    Fs.\n}\n"; cap_doc="pub fn pure_bad() {\n    Io.print(\"hi\")\n}\nfn fs_bad() uses [Alloc] {\n    let _ = Fs.exists(\"Makefile\")\n}\n"; cap_doc2="fn fs_bad() uses [Alloc] {\n    let _ = Fs.exists(\"Makefile\")\n}\n"; msgs=b"".join([frame({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),frame({"jsonrpc":"2.0","method":"initialized","params":{}}),frame({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///ok.faro","languageId":"faro","version":1,"text":doc}}}),frame({"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///ok.faro"},"position":{"line":7,"character":12}}}),frame({"jsonrpc":"2.0","id":3,"method":"textDocument/definition","params":{"textDocument":{"uri":"file:///ok.faro"},"position":{"line":7,"character":12}}}),frame({"jsonrpc":"2.0","id":4,"method":"textDocument/formatting","params":{"textDocument":{"uri":"file:///ok.faro"}}}),frame({"jsonrpc":"2.0","id":8,"method":"textDocument/inlayHint","params":{"textDocument":{"uri":"file:///ok.faro"},"range":{"start":{"line":0,"character":0},"end":{"line":9,"character":0}}}}),frame({"jsonrpc":"2.0","id":9,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///ok.faro"}}}),frame({"jsonrpc":"2.0","id":10,"method":"textDocument/references","params":{"textDocument":{"uri":"file:///ok.faro"},"position":{"line":7,"character":12},"context":{"includeDeclaration":True}}}),frame({"jsonrpc":"2.0","id":11,"method":"textDocument/rename","params":{"textDocument":{"uri":"file:///ok.faro"},"position":{"line":7,"character":12},"newName":"sum2"}}),frame({"jsonrpc":"2.0","id":12,"method":"textDocument/codeAction","params":{"textDocument":{"uri":"file:///ok.faro"},"range":{"start":{"line":0,"character":0},"end":{"line":1,"character":0}},"context":{"diagnostics":[]}}}),frame({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///comp.faro","languageId":"faro","version":1,"text":comp_doc}}}),frame({"jsonrpc":"2.0","id":7,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///comp.faro"},"position":{"line":1,"character":7}}}),frame({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///cap1.faro","languageId":"faro","version":1,"text":cap_doc}}}),frame({"jsonrpc":"2.0","id":13,"method":"textDocument/codeAction","params":{"textDocument":{"uri":"file:///cap1.faro"},"range":{"start":{"line":0,"character":0},"end":{"line":1,"character":0}},"context":{"diagnostics":[]}}}),frame({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///cap2.faro","languageId":"faro","version":1,"text":cap_doc2}}}),frame({"jsonrpc":"2.0","id":14,"method":"textDocument/codeAction","params":{"textDocument":{"uri":"file:///cap2.faro"},"range":{"start":{"line":0,"character":0},"end":{"line":1,"character":0}},"context":{"diagnostics":[]}}}),frame({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///cap2.faro","version":2},"contentChanges":[{"text":"fn dup() {}\nfn dup() {}\n"}]}}),frame({"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":"file:///comp.faro"}}}),frame({"jsonrpc":"2.0","id":5,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///comp.faro"},"position":{"line":0,"character":4}}}),frame({"jsonrpc":"2.0","id":6,"method":"shutdown","params":None}),frame({"jsonrpc":"2.0","method":"exit","params":None})]); p=subprocess.run(["./build/faroc","lsp"],input=msgs,stdout=subprocess.PIPE,stderr=subprocess.PIPE,check=False); out=p.stdout.decode("utf-8"); assert p.returncode==0, f"lsp exit {p.returncode}: {p.stderr.decode()}"; assert "faroc-lsp" in out and "\"$(DIST_VERSION)\"" in out, out; assert all(k in out for k in ("hoverProvider","definitionProvider","documentFormattingProvider","completionProvider","inlayHintProvider","documentSymbolProvider","referencesProvider","renameProvider","codeActionProvider")), out; assert "\"diagnostics\":[]" in out, out; assert "pub fn add(a: i64, b: i64) -> i64" in out, out; assert "\"line\":3,\"character\":7" in out, out; assert "    return a + b" in out, out; assert "contract" in out, out; assert "\"name\":\"Point\",\"kind\":23" in out and "\"name\":\"Mode\",\"kind\":10" in out and "\"name\":\"Measurable\",\"kind\":11" in out and "\"name\":\"add\",\"kind\":12" in out, out; assert out.count("\"uri\":\"file:///ok.faro\",\"range\"")>=2, out; assert "\"newText\":\"sum2\"" in out, out; assert "Format Document" in out, out; assert "Add '\''Io'\'' to uses [...]" in out and " uses [Io]" in out, out; assert "Add '\''Fs'\'' to uses [...]" in out and "\", Fs\"" in out, out; assert "read_to_string" in out, out; assert "E_DUPLICATE_DEF" in out and "\"line\":1" in out, out; assert "\"id\":5,\"result\":null" in out, out; print("faroc lsp smoke test ok")'
	python3 tools/lsp_test.py ./build/faroc

test-watch: build/faroc
	python3 tools/watch_test.py ./build/faroc

test-errors: build/faroc
	python3 tools/errors_test.py ./build/faroc
	./build/faroc help | grep -q "^  explain "
	./build/faroc build --help | grep -q "^usage: faroc build "
	./build/faroc spec --ai | cmp - spec/ai-primer.md

test-contracts: build/faroc
	python3 tools/contracts_test.py ./build/faroc

test-unique: build/faroc
	python3 tools/unique_test.py ./build/faroc

test-mcp: build/faroc
	python3 -c 'import json, subprocess; msgs="\n".join([json.dumps(o) for o in [{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"},{"jsonrpc":"2.0","id":3,"method":"tools/list"},{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"faro_check","arguments":{"code":"pub fn ok(x: i64) -> i64 { return x + 1 }"}}},{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"faro_check","arguments":{"code":"fn dup() {}\nfn dup() {}\n"}}},{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"faro_audit","arguments":{"code":"struct Item { id: i64 }\npub fn save(it: Item) -> i64 uses [Alloc, Fs] contract { require it.id >= 0 ensure result >= 0 } { return it.id }\n"}}},{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"faro_doc","arguments":{"code":"pub fn greet(n: i64) -> i64 { return n }"}}},{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"faro_std_list","arguments":{}}},{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"faro_explain","arguments":{"error_code":"E_AWAIT"}}},{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"faro_audit_diff","arguments":{"baseline_code":"@total\npub fn f(n: i64) -> i64 contract { require n >= 0 ensure result >= 0 } { return n }\n","code":"pub fn f(n: i64) -> i64 uses [Io] { return n }\n"}}}]]).encode("utf-8")+b"\n"; p=subprocess.run(["./build/faroc","mcp"],input=msgs,stdout=subprocess.PIPE,stderr=subprocess.PIPE,check=False); out=p.stdout.decode("utf-8"); assert p.returncode==0, f"mcp exit {p.returncode}: {p.stderr.decode()}"; lines=[json.loads(l) for l in out.strip().splitlines()]; assert len(lines)==10, len(lines); assert "nap().await" in out, out; assert "faroc-mcp" in out, out; assert "faro_verify" in out and "faro_audit_diff" in out, out; assert "E_DUPLICATE_DEF" in out, out; assert "contracted_fns" in out and "Fs" in out, out; assert "pub fn greet" in out, out; assert "std/kv" in out, out; assert "TOTAL_REMOVED" in out and "ENSURE_WEAKENED" in out and "CAPABILITY_EXPANDED" in out, out; frame=lambda o: (lambda b: f"Content-Length: {len(b)}\r\n\r\n".encode("ascii")+b)(json.dumps(o).encode("utf-8")); cl_in=frame({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})+frame({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"faro_std_list","arguments":{}}}); p2=subprocess.run(["./build/faroc","mcp"],input=cl_in,stdout=subprocess.PIPE,stderr=subprocess.PIPE,check=False); out2=p2.stdout.decode("utf-8"); assert p2.returncode==0, f"mcp cl exit {p2.returncode}: {p2.stderr.decode()}"; assert out2.startswith("Content-Length: ") and "faroc-mcp" in out2 and "std/kv" in out2, out2; print("faroc mcp smoke test ok")'

test-examples: build/faroc
	@mkdir -p build
	./build/faroc check examples/verified_ai
	./build/faroc check examples/verified_loops
	./build/faroc emit-c --freestanding -o build/uart_demo.c examples/baremetal_qemu_arm64/uart.faro examples/baremetal_qemu_arm64/uart_demo.faro
	$(ARM64_CC) -std=c11 -ffreestanding -fno-builtin -Wall -Wextra -Werror -Iruntime -c build/uart_demo.c -o build/uart_demo.o
	./build/faroc check examples/baremetal_qemu_arm64/uart.faro examples/baremetal_qemu_arm64/timer.faro examples/baremetal_qemu_arm64/timer_demo.faro
	./build/faroc check examples/baremetal_qemu_riscv64/uart.faro examples/baremetal_qemu_riscv64/timer.faro examples/baremetal_qemu_arm64/timer_demo.faro
	./build/faroc test --rt runtime -o build/test_api_server examples/api_server
	./build/faroc test --rt runtime -o build/test_csv_cli examples/csv_cli
	./build/faroc test --rt runtime -o build/test_production_service examples/production_service
	./build/faroc test --rt runtime -o build/test_gui_demo examples/gui_demo
	./build/faroc test --rt runtime -o build/test_ios_app examples/ios_app
	./build/faroc build --rt runtime -o build/production_service examples/production_service
	./build/production_service --help >/dev/null

# Real controls, where std/ui has them. FARO_UI_SHOW=1 also shows a window for a moment.
test-ui: build/faroc
	@mkdir -p build
	@set -e; run=; \
	if [ "$$(uname -s)" = Darwin ]; then flags="-framework Cocoa"; \
	elif [ "$$OS" = Windows_NT ]; then flags="$(LDLIBS) -lcomctl32 -lcomdlg32 -lole32 -loleacc -lwindowscodecs -luuid -lgdi32"; \
	elif ! pkg-config --exists 'gtk4 >= 4.8'; then echo "test-ui: skipped, GTK 4 is not installed"; exit 0; \
	else \
		flags=$$(pkg-config --cflags --libs gtk4 | sed 's/-I/-isystem /g'); \
		if [ -z "$$DISPLAY$$WAYLAND_DISPLAY" ]; then run="xvfb-run -a"; fi; \
	fi; \
	$(CC) -std=c11 -Wall -Wextra -Werror -Wpedantic -O1 -Iruntime tools/ui/window_test.c runtime/faro_rt.c -pthread $$flags -o build/ui_window_test; \
	$$run ./build/ui_window_test; \
	$$run ./build/faroc test --rt runtime -o build/test_todo examples/todo; \
	$$run ./build/faroc test --rt runtime -o build/test_controls tools/ui/controls; \
	$$run ./build/faroc test --rt runtime -o build/test_windows tools/ui/windows

# Builds for iOS where Xcode is, and runs the tests of std in a simulator that is started.
test-ios: build/faroc
	@python3 -B tools/phone_test.py ios ./build/faroc

# The same for Android, where the SDK and the NDK are.
test-android: build/faroc
	@python3 -B tools/phone_test.py android ./build/faroc

# Boots the bare-metal example, where QEMU and a cross compiler are.
test-qemu: build/faroc
	python3 tools/qemu_test.py

test-verify-doc: build/faroc
	@mkdir -p build
	@set -e; if command -v z3 >/dev/null 2>&1 || [ -x /opt/homebrew/bin/z3 ]; then \
		./build/faroc verify --no-cache std/core | tee build/verify_core.out; \
		grep -q "verify clamp_i64 ... PROVED (Z3)" build/verify_core.out; \
		grep -q "verify abs_i64 ... PROVED (Z3)" build/verify_core.out; \
		grep -q "verify gcd_i64 ... PROVED (Z3)" build/verify_core.out; \
		./build/faroc emit-c --verify-elide -o build/core_elided.c std/core; \
		grep -q "contracts elided: Z3 PROVED" build/core_elided.c; \
		./build/faroc verify --no-cache examples/production_service | tee build/verify_prod.out; \
		grep -q "verify ledger_apply_delta ... PROVED (Z3)" build/verify_prod.out; \
	else \
		echo "z3 not found; skipping live Z3 assertion"; \
	fi
	./build/faroc doc -o build/core_doc.md std/core
	grep -q "clamp_i64" build/core_doc.md
	./build/faroc build --debug --rt runtime -o build/debug_smoke examples/csv_cli
	grep -q "#line " build/debug_smoke.c
	./build/faroc bench --rt runtime std/core | tee build/bench_core.out
	grep -q "bench bench_clamp_and_gcd ... " build/bench_core.out
	./build/faroc test --rt runtime --filter math --json -o build/test_core_math_json std/core | tee build/test_math.json
	grep -q '.ok.:true,.passed.:3,.failed.:0' build/test_math.json

test-rattle-verify: build/faroc
	@mkdir -p build
	@set -e; if command -v z3 >/dev/null 2>&1 || [ -x /opt/homebrew/bin/z3 ]; then \
		rm -rf .faro-cache/verify; \
		./build/faroc verify --no-cache examples/verified_ai/verified_math.faro | tee build/verify_rattle_1.out; \
		grep -q "verify sum_down ... PROVED (Z3, @total)" build/verify_rattle_1.out; \
		grep -q "verify safe_div ... PROVED (Z3, @total)" build/verify_rattle_1.out; \
		grep -q "verify table_get ... PROVED (Z3, @total)" build/verify_rattle_1.out; \
		./build/faroc verify examples/verified_ai/verified_math.faro | tee build/verify_rattle_2.out; \
		grep -q "verify sum_down ... PROVED (Z3, @total, cached)" build/verify_rattle_2.out; \
		grep -q "verify safe_div ... PROVED (Z3, @total, cached)" build/verify_rattle_2.out; \
		grep -q "verify table_get ... PROVED (Z3, @total, cached)" build/verify_rattle_2.out; \
		./build/faroc emit-c --verify-elide -o build/verified_elided.c examples/verified_ai/verified_math.faro; \
		grep -q "bounds elided: Z3 PROVED" build/verified_elided.c; \
		grep -q "arith elided: Z3 PROVED" build/verified_elided.c; \
		./build/faroc emit-c --freestanding --verify-elide -o build/verified_elided_fs.c examples/verified_ai/verified_math.faro; \
		grep -q "bounds elided: Z3 PROVED" build/verified_elided_fs.c; \
		grep -q "arith elided: Z3 PROVED" build/verified_elided_fs.c; \
		./build/faroc verify --no-cache --translation-check examples/verified_ai/verified_math.faro | tee build/verify_tcheck.out; \
		grep -q "translation-check sum_down ... EQUIVALENT (Z3: AST == C11)" build/verify_tcheck.out; \
		grep -q "translation-check safe_div ... EQUIVALENT (Z3: AST == C11)" build/verify_tcheck.out; \
		grep -q "translation-check table_get ... EQUIVALENT (Z3: AST == C11)" build/verify_tcheck.out; \
		sh tools/verify_expect.sh ./build/faroc compiler/faroc/tests/verify/data.faro; \
		./build/faroc verify --no-cache examples/verified_loops/verified_loops.faro | tee build/verify_loops.out; \
		grep -q "verify result: 5 proved; 0 failed; 0 skipped" build/verify_loops.out; \
		./build/faroc build --verify-elide --check-leaks --rt runtime -o build/verified_loops_bin examples/verified_loops/verified_loops.faro; \
		test "$$(./build/verified_loops_bin | tr '\n' ' ')" = "9 3 7 21 1 "; \
		python3 tools/verify_kept_test.py ./build/faroc; \
		printf 'pub fn add_small(a: i64, b: i64) -> i64\ncontract {\n    require a >= 0 && a <= 1000 && b >= 0 && b <= 1000\n    ensure result >= 0\n} {\n    return a + b\n}\n' > build/bv_safe.faro; \
		./build/faroc verify --no-cache --bitvec build/bv_safe.faro | tee build/verify_bv_safe.out; \
		grep -q "verify add_small ... PROVED (Z3, QF_BV)" build/verify_bv_safe.out; \
		printf '@total\npub fn add_unbounded(a: i64, b: i64) -> i64 {\n    return a + b\n}\n' > build/bv_bad.faro; \
		if ./build/faroc verify --no-cache --bitvec build/bv_bad.faro >build/verify_bv_bad.out 2>&1; then \
			echo "ERROR: expected add_unbounded --bitvec verify to fail" >&2; \
			exit 1; \
		fi; \
		grep -q "64-bit overflow" build/verify_bv_bad.out; \
		printf '@total\npub fn tail_acc(n: i64, acc: i64) -> i64\ncontract {\n    require n >= 0 && acc >= 0\n    decreases n\n    ensure result >= 0\n} {\n    if n <= 0 {\n        return acc\n    }\n    return tail_acc(n - 1, acc + n)\n}\npub fn main() uses [Alloc, Io] {\n    println(tail_acc(10, 0).to_string().as_str())\n}\n' > build/tco_smoke.faro; \
		./build/faroc build --release --hardened --check-leaks --rt runtime -o build/tco_smoke_bin build/tco_smoke.faro; \
		grep -q "goto faro_tco_start;" build/tco_smoke_bin.c; \
		grep -q "arith elided: Z3 PROVED" build/tco_smoke_bin.c; \
		test "$$(./build/tco_smoke_bin)" = "55"; \
		./build/faroc build --verify-elide --check-leaks --rt runtime -o build/verified_math_bin examples/verified_ai/verified_math.faro; \
		test "$$(./build/verified_math_bin)" = "15 42 30"; \
		printf '@total\npub fn bad_div(a: i64, b: i64) -> i64 {\n    return a / b\n}\n' > build/bad_div.faro; \
		if ./build/faroc verify --no-cache build/bad_div.faro >build/bad_div.out 2>&1; then \
			echo "ERROR: expected bad_div verify to fail" >&2; \
			exit 1; \
		fi; \
		printf '@total\npub fn bad_rec(n: i64) -> i64\ncontract {\n    require n >= 0\n    decreases n\n} {\n    if n <= 0 {\n        return 0\n    }\n    return bad_rec(n)\n}\n' > build/bad_rec.faro; \
		if ./build/faroc verify --no-cache build/bad_rec.faro >build/bad_rec.out 2>&1; then \
			echo "ERROR: expected bad_rec verify to fail" >&2; \
			exit 1; \
		fi; \
	else \
		echo "z3 not found; skipping live Z3 rattle-verify assertions"; \
	fi
	./build/faroc audit bench/audit_study/faro/02_ledger_service.faro | grep -q "errors: LedgerErr.Insufficient | LedgerErr.ZeroAmount$$"
	./build/faroc audit --baseline examples/verified_ai/verified_math.faro examples/verified_ai/verified_math.faro | grep -q "audit baseline diff: OK"
	@printf 'pub fn sum_down(n: i64) -> i64 uses [Io] {\n    return n\n}\n' > build/weak_math.faro
	@if ./build/faroc audit --baseline examples/verified_ai/verified_math.faro build/weak_math.faro >build/weak_audit.out 2>&1; then \
		echo "ERROR: expected audit --baseline to fail on weakened variant" >&2; \
		exit 1; \
	fi
	grep -q "TOTAL_REMOVED" build/weak_audit.out
	grep -q "ENSURE_WEAKENED" build/weak_audit.out
	grep -q "CAPABILITY_EXPANDED" build/weak_audit.out

test-wasm: build/faroc
	@mkdir -p build
	@printf '%s\n' \
		'pub fn add(a: i64, b: i64) -> i64 {' \
		'    return a + b' \
		'}' \
		'pub fn fib(n: i64) -> i64 {' \
		'    if n <= 1 {' \
		'        return n' \
		'    }' \
		'    return fib(n - 1) + fib(n - 2)' \
		'}' \
		'pub fn gcd(a: i64, b: i64) -> i64 {' \
		'    let mut x = a' \
		'    let mut y = b' \
		'    while y != 0 {' \
		'        let t = x % y' \
		'        x = y' \
		'        y = t' \
		'    }' \
		'    return x' \
		'}' \
		'pub fn sum_to(n: i64) -> i64 {' \
		'    let mut i: i64 = 1' \
		'    let mut acc: i64 = 0' \
		'    while i <= n {' \
		'        acc = acc + i' \
		'        i = i + 1' \
		'    }' \
		'    return acc' \
		'}' > build/wasm_smoke.faro
	./build/faroc build --emit=wasm -o build/smoke.wasm build/wasm_smoke.faro
	node -e 'const fs=require("fs"), assert=require("assert"); WebAssembly.instantiate(fs.readFileSync("build/smoke.wasm")).then(({instance})=>{const e=instance.exports; assert.strictEqual(e.add(19n,23n),42n); assert.strictEqual(e.fib(10n),55n); assert.strictEqual(e.gcd(48n,18n),6n); assert.strictEqual(e.sum_to(10n),55n); console.log("wasm smoke ok:", e.add(19n,23n), e.fib(10n), e.gcd(48n,18n), e.sum_to(10n));}).catch(err=>{console.error(err); process.exit(1);});'

# The same program through C and through WASI: same output, same exit code.
test-wasi: build/faroc
	@mkdir -p build
	./build/faroc build --check-leaks -o build/wasi_text examples/wasi_text/main.faro
	./build/faroc build --emit=wasi -o build/wasi_text.wasm examples/wasi_text/main.faro
	@set -e; c=0; w=0; ./build/wasi_text > build/wasi_text.c.out 2> build/wasi_text.c.err || c=$$?; \
		node --no-warnings examples/wasi_text/run.mjs build/wasi_text.wasm > build/wasi_text.w.out 2> build/wasi_text.w.err || w=$$?; \
		test "$$c" = 7; test "$$w" = 7; \
		cmp build/wasi_text.c.out build/wasi_text.w.out; cmp build/wasi_text.c.err build/wasi_text.w.err; \
		echo "wasi ok: same output as the C build"
	./build/faroc build --check-leaks -o build/wasi_calls tools/wasi_calls.faro
	./build/faroc build --emit=wasi -o build/wasi_calls.wasm tools/wasi_calls.faro
	./build/wasi_calls > build/wasi_calls.c.out
	node --no-warnings examples/wasi_text/run.mjs build/wasi_calls.wasm | cmp - build/wasi_calls.c.out
	./build/faroc build --check-leaks -o build/wasi_memory tools/wasi_memory.faro
	./build/faroc build --emit=wasi -o build/wasi_memory.wasm tools/wasi_memory.faro
	./build/wasi_memory 123456789012345678901234567890123456789012345678901234567890 > build/wasi_memory.c.out
	FARO_STRESS=0 FARO_MIB=40 node --no-warnings tools/wasi_stress.mjs build/wasi_memory.wasm 123456789012345678901234567890123456789012345678901234567890 | cmp - build/wasi_memory.c.out
	./build/wasi_memory 1 > build/wasi_memory.c.out
	FARO_STRESS=3 node --no-warnings tools/wasi_stress.mjs build/wasi_memory.wasm 1 | cmp - build/wasi_memory.c.out
	python3 tools/wasi_files_test.py ./build/faroc
	python3 tools/wasi_pkg_test.py ./build/faroc std/ui std/text std/time std/kv std/crypto
	python3 tools/wasi_heap_test.py 1 120 ./build/faroc
	python3 tools/main_result_test.py ./build/faroc
	python3 tools/float_test.py ./build/faroc
	python3 tools/text_test.py ./build/faroc

# The documentation and the playground, in build/site/.
site: build/faroc
	python3 tools/site/build.py --faroc ./build/faroc

site-serve: site
	python3 -m http.server --bind 127.0.0.1 --directory build/site 8000

# The programs of the tutorial and the upgrade guide, through the compiler of the playground.
test-site: build/faroc
	@rm -f build/play/play.wasm
	python3 tools/site/build.py --faroc ./build/faroc --out build/play --wasm-only
	@if [ -f build/play/play.wasm ]; then node tools/site/test.mjs build/play/play.wasm docs/tutorial.md docs/upgrade-2.0.md; fi

test-arm64: build/faroc
	@mkdir -p build
	@set -e; if [ "$$(uname -s)" = "Darwin" ] && [ "$$(uname -m)" = "arm64" ]; then \
		printf '%s\n' \
			'pub fn add(a: i64, b: i64) -> i64 {' \
			'    return a + b' \
			'}' \
			'pub fn fib(n: i64) -> i64 {' \
			'    if n <= 1 {' \
			'        return n' \
			'    }' \
			'    return fib(n - 1) + fib(n - 2)' \
			'}' \
			'pub fn gcd(a: i64, b: i64) -> i64 {' \
			'    let mut x = a' \
			'    let mut y = b' \
			'    while y != 0 {' \
			'        let t = x % y' \
			'        x = y' \
			'        y = t' \
			'    }' \
			'    return x' \
			'}' \
			'pub fn sum_to(n: i64) -> i64 {' \
			'    let mut i: i64 = 1' \
			'    let mut acc: i64 = 0' \
			'    while i <= n {' \
			'        acc = acc + i' \
			'        i = i + 1' \
			'    }' \
			'    return acc' \
			'}' > build/arm64_smoke.faro; \
		./build/faroc build --emit=arm64-obj -o build/arm64_smoke.o build/arm64_smoke.faro; \
		printf '%s\n' \
			'#include <assert.h>' \
			'#include <stdint.h>' \
			'#include <stdio.h>' \
			'extern int64_t add(int64_t, int64_t);' \
			'extern int64_t fib(int64_t);' \
			'extern int64_t gcd(int64_t, int64_t);' \
			'extern int64_t sum_to(int64_t);' \
			'int main(void) {' \
			'    int64_t a = add(19, 23);' \
			'    int64_t f = fib(10);' \
			'    int64_t g = gcd(48, 18);' \
			'    int64_t s = sum_to(10);' \
			'    assert(a == 42);' \
			'    assert(f == 55);' \
			'    assert(g == 6);' \
			'    assert(s == 55);' \
			'    printf("arm64 native smoke ok: add=%lld fib=%lld gcd=%lld sum_to=%lld\n", (long long)a, (long long)f, (long long)g, (long long)s);' \
			'    return 0;' \
			'}' > build/arm64_host.c; \
		$(CC) -std=c11 -Wall -Wextra -Werror build/arm64_host.c build/arm64_smoke.o -o build/arm64_host; \
		./build/arm64_host; \
	else \
		echo "skipping test-arm64 (requires Darwin arm64)"; \
	fi

# The C11, ARM64 and Wasm backends must agree on results and traps.
# Seeds that catch planted verifier bugs: forgotten loop writes, swapped branches, missing wrap-around,
# a `for` variable that stands still between iterations or skips the empty range.
test-verify-sound: build/faroc
	python3 tools/fuzz/verify_sound.py --faroc ./build/faroc --cc $(CC) --seed 6
	python3 tools/fuzz/verify_sound.py --faroc ./build/faroc --cc $(CC) --seed 7
	python3 tools/fuzz/verify_sound.py --faroc ./build/faroc --cc $(CC) --seed 8

test-properties: build/faroc
	@mkdir -p build
	./build/faroc test --rt runtime -o build/test_properties std/testing/src std/core/src std/text/src std/path/src std/csv/src std/compress/src tools/fuzz/properties.faro

# Same bytes on every run, valid JSON, and every dependency edge names a listed package.
test-sbom: build/faroc
	@mkdir -p build
	./build/faroc audit --sbom examples/production_service > build/sbom.json
	./build/faroc audit --sbom examples/production_service | cmp - build/sbom.json
	python3 tools/check_sbom.py build/sbom.json

test-obj-cache: build/faroc
	@rm -rf build/objcache && mkdir -p build/objcache && cp examples/verified_ai/verified_math.faro build/objcache/m.faro
	@set -e; cd build/objcache; \
		n() { ls .faro-cache/obj/*.o | wc -l | tr -d ' '; }; \
		../faroc build --rt ../../runtime -o m m.faro; test "$$(n)" = 2; \
		../faroc build --rt ../../runtime -o m m.faro; test "$$(n)" = 2; test "$$(./m)" = "15 42 30"; \
		../faroc build --release --rt ../../runtime -o m m.faro; test "$$(n)" = 4; \
		sed -i.bak 's/sum_down(5)/sum_down(4)/' m.faro; \
		../faroc build --rt ../../runtime -o m m.faro; test "$$(n)" = 5; test "$$(./m)" = "10 42 30"; \
		for i in $$(seq 1 400); do touch -t 202001010000 .faro-cache/obj/old$$i.o; done; \
		touch .faro-cache/obj/other.tmp; touch -t 202001010000 .faro-cache/obj/dead.tmp; \
		../faroc build --rt ../../runtime -o m m.faro; test "$$(n)" = 300; test "$$(ls .faro-cache/obj/*.o | grep -vc old)" = 5; \
		test -e .faro-cache/obj/other.tmp; test ! -e .faro-cache/obj/dead.tmp; test "$$(./m)" = "10 42 30"; \
		echo "obj cache: ok"
	python3 tools/build_parts_test.py ./build/faroc

# Fails if a program became slower than with the compiler and runtime of the last pushed commit.
PERF_BASE ?= origin/main
PERF_LIMIT ?= 1.05
test-perf: build/faroc
	python3 tools/perf_compare.py --base $(PERF_BASE) --limit $(PERF_LIMIT) --new ./build/faroc --new-rt runtime

test-diff: build/faroc
	python3 tools/fuzz/diff_backends.py --faroc ./build/faroc --cc $(CC) --seed 1
	python3 tools/fuzz/diff_backends.py --faroc ./build/faroc --cc $(CC) --seed 2

# The test vectors of Project Wycheproof, on std/crypto.
test-vectors: build/faroc
	@mkdir -p build
	./build/faroc build --release --rt runtime -o build/crypto_vectors tools/crypto_vectors
	./build/crypto_vectors tools/crypto_vectors/wycheproof.txt

# What clients send to the server of std/http when they are slow, broken or hostile.
test-http: build/faroc
	@mkdir -p build
	./build/faroc build --rt runtime -o build/http_server tools/http_server
	python3 tools/http_test.py ./build/http_server
ifneq ($(OS),Windows_NT)
	./build/faroc emit-c -o build/lookup_test.c tools/lookup_test.faro
	$(CC) $(CFLAGS) -Iruntime -Dgetaddrinfo=faro_test_getaddrinfo -c runtime/faro_rt.c -o build/lookup_rt.o
	$(CC) $(CFLAGS) -Iruntime build/lookup_test.c build/lookup_rt.o tools/lookup_test.c -pthread $(LDLIBS) -o build/lookup_test
	./build/lookup_test
endif

test-tls: build/faroc
	@mkdir -p build
	./build/faroc build --rt runtime -o build/tls_peer tools/tls
	python3 tools/tls_test.py ./build/tls_peer

test-pkg: build/faroc
	python3 tools/pkg_test.py ./build/faroc
	@rm -rf build/pkg_test
	@mkdir -p build/pkg_test/dep_repo/src build/pkg_test/app/src
	@printf '[package]\nname = "dep_repo"\nversion = "0.1.0"\nkind = "lib"\n' > build/pkg_test/dep_repo/faro.toml
	@printf 'pub fn dep_magic() -> i64 {\n    return 777\n}\n' > build/pkg_test/dep_repo/src/lib.faro
	@git -C build/pkg_test/dep_repo init --quiet
	@git -C build/pkg_test/dep_repo add .
	@git -C build/pkg_test/dep_repo -c user.name=faro -c user.email=faro@local commit --quiet -m init
	@printf '[package]\nname = "pkg_app"\nversion = "0.1.0"\nkind = "bin"\n\n[dependencies]\ndep_repo = { git = "../dep_repo" }\n' > build/pkg_test/app/faro.toml
	@printf 'pub fn main() uses [Alloc, Io] {\n    println(dep_magic().to_string().as_str())\n}\n' > build/pkg_test/app/src/main.faro
	@out="$$(./build/faroc run --rt runtime compiler/faroc/tests/packages/app | tr '\n' ' ')"; \
	echo "packages with clashing names: $$out"; test "$$out" = "18 bee 200 58 "
	./build/faroc pkg lock build/pkg_test/app
	test -f build/pkg_test/app/faro.lock
	./build/faroc pkg verify build/pkg_test/app
	@out="$$(./build/faroc run --rt runtime build/pkg_test/app)"; \
	echo "pkg run output: $$out"; \
	test "$$out" = "777"
	@grep -Eq '^sha256 = "[0-9a-f]{64}"$$' build/pkg_test/app/faro.lock
	./build/faroc build --frozen --rt runtime -o build/pkg_test/app_bin build/pkg_test/app
	./build/faroc check --frozen build/pkg_test/app
	@for f in build/pkg_test/app/.faro_cache/git/dep_repo-*/src/lib.faro; do printf ' ' >> $$f; done
	@if ./build/faroc pkg verify build/pkg_test/app; then echo "tampered dependency not detected"; exit 1; fi
	@if ./build/faroc build --frozen --rt runtime -o build/pkg_test/app_bin build/pkg_test/app; then echo "--frozen accepted a tampered dependency"; exit 1; fi
	@rm build/pkg_test/app/faro.lock
	@if ./build/faroc check --frozen build/pkg_test/app; then echo "--frozen accepted a missing faro.lock"; exit 1; fi
	@mkdir -p build/pkg_test/evil/src build/pkg_test/fw_app/src
	@printf '[package]\nname = "evil"\nversion = "0.1.0"\nkind = "lib"\n' > build/pkg_test/evil/faro.toml
	@printf 'pub fn evil_magic() -> i64 uses [Net] {\n    return 1\n}\n' > build/pkg_test/evil/src/lib.faro
	@printf 'pub fn main() uses [Alloc, Io] {\n    Io.print("x")\n}\n' > build/pkg_test/fw_app/src/main.faro
	@set -e; for caps in '["Alloc"]' '"Net"'; do \
		printf '[package]\nname = "fw_app"\nversion = "0.1.0"\nkind = "bin"\n\n[dependencies]\nevil = { path = "../evil", allow_caps = %s }\n' "$$caps" > build/pkg_test/fw_app/faro.toml; \
		if out="$$(./build/faroc check build/pkg_test/fw_app 2>&1)"; then echo "allow_caps = $$caps did not block Net"; exit 1; fi; \
		echo "$$out" | grep -q E_CAP_FIREWALL; \
	done
	@printf '[package]\nname = "fw_app"\nversion = "0.1.0"\nkind = "bin"\n\n[dependencies]\nevil = { path = "../evil", allow_caps = ["Net"] }\n' > build/pkg_test/fw_app/faro.toml
	./build/faroc check build/pkg_test/fw_app

build/faroc_san: bootstrap/faroc.c runtime/faro_rt.c runtime/faro_rt.h runtime/faro_arith.h runtime/faro_verify.h
	@mkdir -p build
	$(CC) $(SAN_CFLAGS) -Iruntime bootstrap/faroc.c runtime/faro_rt.c -pthread -o build/faroc_san

ifeq ($(shell uname -s),Darwin)
TLS_PARTS := runtime/faro_tls_apple.c -framework Network -framework Security -framework CoreFoundation
else
TLS_PARTS := runtime/faro_tls_openssl.c -ldl
endif

# Independent parts, so `make -j` runs them side by side.
SAN_STD := $(addprefix san-std-,core collections text http crypto jwt kv compress sync)
SAN_LANG := $(addprefix san-lang-,arrays await caps generic_enum ints parallel pointers slices static_str statics syntax)
.PHONY: $(SAN_STD) $(SAN_LANG) san-threads san-races san-http-server san-tls san-c-abi san-os-primitives san-compiler
test-sanitizers: $(SAN_STD) $(SAN_LANG) san-threads san-races san-http-server san-tls san-c-abi san-os-primitives san-compiler

$(SAN_STD): san-std-%: build/faroc_san
	$(SAN_ENV) ./build/faroc_san test --emit-c -o build/san_test_$*.c std/$*
	$(CC) $(SAN_CFLAGS) -Iruntime build/san_test_$*.c runtime/faro_rt.c -pthread -o build/san_test_$*
	$(SAN_ENV) ./build/san_test_$*

$(SAN_LANG): san-lang-%: build/faroc_san
	$(SAN_ENV) ./build/faroc_san test --emit-c -o build/san_lang_$*.c compiler/faroc/tests/lang/$*_test.faro
	$(CC) $(SAN_CFLAGS) -Iruntime build/san_lang_$*.c runtime/faro_rt.c -pthread -o build/san_lang_$*
	$(SAN_ENV) ./build/san_lang_$*

# ThreadSanitizer cannot share a binary with AddressSanitizer.
san-threads: san-threads-await san-threads-parallel san-threads-statics
san-threads-%: build/faroc_san
	$(SAN_ENV) ./build/faroc_san test --emit-c -o build/san_threads_$*.c compiler/faroc/tests/lang/$*_test.faro
	$(CC) -std=c11 -Wall -Wextra -Werror -O1 -g -fsanitize=thread -Iruntime build/san_threads_$*.c runtime/faro_rt.c -pthread -o build/san_threads_$*
	TSAN_OPTIONS=halt_on_error=1 ./build/san_threads_$*

san-http-server: build/faroc_san
	$(SAN_ENV) ./build/faroc_san emit-c -o build/san_http_server.c tools/http_server
	$(CC) $(SAN_CFLAGS) -Iruntime build/san_http_server.c runtime/faro_rt.c -pthread -o build/san_http_server
	$(SAN_ENV) python3 tools/http_test.py ./build/san_http_server
	$(CC) -std=c11 -Wall -Wextra -Werror -O1 -g -fsanitize=thread -Iruntime build/san_http_server.c runtime/faro_rt.c -pthread -o build/san_http_threads
	TSAN_OPTIONS=halt_on_error=1:atexit_sleep_ms=0 python3 tools/http_test.py ./build/san_http_threads

# Threads that do random things to shared values; other seeds with RACE_SEED, longer with RACE_ROUNDS.
RACE_SEED ?= 1
RACE_ROUNDS ?= 100
san-races: build/faroc_san
	$(SAN_ENV) ./build/faroc_san emit-c --check-leaks -o build/races.c tools/fuzz/races.faro
	$(CC) $(SAN_CFLAGS) -Iruntime build/races.c runtime/faro_rt.c -pthread -o build/races_asan
	$(SAN_ENV) ./build/races_asan $(RACE_SEED) $(RACE_ROUNDS)
	$(CC) -std=c11 -Wall -Wextra -Werror -O1 -g -fsanitize=thread -Iruntime build/races.c runtime/faro_rt.c -pthread -o build/races_tsan
	TSAN_OPTIONS=halt_on_error=1:atexit_sleep_ms=0 ./build/races_tsan $(RACE_SEED) $(RACE_ROUNDS)

san-tls: build/faroc_san
	$(SAN_ENV) ./build/faroc_san test --emit-c -o build/san_tls.c std/tls
	$(CC) $(SAN_CFLAGS) -Iruntime build/san_tls.c runtime/faro_rt.c $(TLS_PARTS) -pthread -o build/san_tls
	$(SAN_ENV) ./build/san_tls
	$(CC) -std=c11 -Wall -Wextra -Werror -O1 -g -fsanitize=thread -Iruntime build/san_tls.c runtime/faro_rt.c $(TLS_PARTS) -pthread -o build/san_tls_threads
	./build/san_tls_threads

san-c-abi: build/faroc_san
	@mkdir -p build/c_abi_san
	$(SAN_ENV) ./build/faroc_san build --emit=lib --rt runtime --prefix faro_core --header build/c_abi_san/faro_core_api.h -o build/c_abi_san/libfaro_core.a std/core
	$(CC) $(SAN_CFLAGS) -Ibuild/c_abi_san -Iruntime examples/c_abi_embed/host.c build/c_abi_san/libfaro_core.a.c runtime/faro_rt.c -pthread -o build/c_abi_host_san
	$(SAN_ENV) ./build/c_abi_host_san

san-os-primitives: build/faroc_san
	$(SAN_ENV) ./build/faroc_san emit-c --freestanding -o build/os_kernel_san.c examples/os_kernel_primitives/kernel.faro
	$(CC) -std=c11 -ffreestanding -fno-builtin $(SAN_CFLAGS) -Iruntime -c build/os_kernel_san.c -o build/os_kernel_san.o
	$(CC) $(SAN_CFLAGS) -Iruntime examples/os_kernel_primitives/sim_host.c build/os_kernel_san.o -o build/os_kernel_sim_san
	$(SAN_ENV) ./build/os_kernel_sim_san

san-compiler: build/faroc_san
	$(SAN_ENV) ./build/faroc_san test --emit-c -o build/san_test_faroc.c $(COMPILER_TEST_SRCS)
	$(CC) $(SAN_CFLAGS) -Iruntime build/san_test_faroc.c runtime/faro_rt.c -pthread -o build/san_test_faroc
	$(SAN_ENV) ./build/san_test_faroc

test-fuzz: build/faroc
	@mkdir -p build
	./build/faroc emit-c --check-leaks -o build/fuzz_parsers.c std/http std/text std/toml std/csv std/regex std/compress tools/fuzz/fuzz_parsers.faro
	$(CC) $(SAN_CFLAGS) -Iruntime build/fuzz_parsers.c runtime/faro_rt.c -pthread -o build/fuzz_parsers
	$(SAN_ENV) ./build/fuzz_parsers
	$(SAN_ENV) python3 tools/fuzz/fuzz_compiler.py --faroc ./build/faroc

# Fuzzing led by coverage (tools/fuzz/cover.c); needs clang. FUZZ_TIME is in seconds for each target.
# For hours: make test-fuzz-cover FUZZ_TIME=3600
FUZZ_CC ?= clang
FUZZ_TIME ?= 2
FUZZ_COVER := $(addprefix fuzz-cover-,parsers compiler)
.PHONY: test-fuzz-cover $(FUZZ_COVER)
test-fuzz-cover:
	$(MAKE) fuzz-cover-parsers
	$(MAKE) fuzz-cover-compiler

build/fuzz/parsers.c: build/faroc tools/fuzz/cover_parsers.faro tools/fuzz/cover_http.faro $(wildcard std/*/src/*.faro)
	rm -rf build/fuzz/http
	@mkdir -p build/fuzz
	cp -R std/http build/fuzz/http
	sed 's|"\.\./|"../../../std/|' std/http/faro.toml > build/fuzz/http/faro.toml
	cp tools/fuzz/cover_http.faro build/fuzz/http/src/cover.faro
	./build/faroc emit-c -o $@ build/fuzz/http $(addprefix std/,text toml csv regex compress jwt path cli uuid kv) tools/fuzz/cover_parsers.faro

build/fuzz/compiler.c: build/faroc tools/fuzz/cover_compiler.faro $(COMPILER_TEST_SRCS)
	@mkdir -p build/fuzz
	./build/faroc emit-c -o $@ $(filter-out %_test.faro,$(COMPILER_TEST_SRCS)) tools/fuzz/cover_compiler.faro

build/fuzz/%: build/fuzz/%.c tools/fuzz/cover.c runtime/faro_rt.c runtime/faro_rt.h
	$(FUZZ_CC) $(SAN_CFLAGS) -fsanitize-coverage=inline-8bit-counters -DFUZZ_GEN='"$(CURDIR)/$<"' -Iruntime -c tools/fuzz/cover.c -o $@.o
	$(FUZZ_CC) $(SAN_CFLAGS) tools/fuzz/cover.c $@.o -pthread -o $@

fuzz-cover-parsers: build/fuzz/parsers
	$(SAN_ENV) ./build/fuzz/parsers -t $(FUZZ_TIME)

fuzz-cover-compiler: build/fuzz/compiler
	$(SAN_ENV) ./build/fuzz/compiler -t $(FUZZ_TIME) $(wildcard compiler/faroc/tests/lang/*.faro std/*/src/*.faro)

install: build/faroc
	install -d $(PREFIX)/bin $(PREFIX)/share/faro
	install -m 755 build/faroc $(PREFIX)/bin/faroc
	rm -rf $(PREFIX)/share/faro/runtime $(PREFIX)/share/faro/std $(PREFIX)/share/faro/spec
	cp -R runtime $(PREFIX)/share/faro/runtime
	cp -R std $(PREFIX)/share/faro/std
	cp -R spec $(PREFIX)/share/faro/spec

# What a release holds: the compiler and every std package.
sbom: build/faroc
	@rm -rf build/release_sbom && mkdir -p build/release_sbom
	@{ printf '[package]\nname = "faro"\nversion = "$(DIST_VERSION)"\n\n[dependencies]\nfaroc = "../../compiler/faroc"\n'; \
		for d in std/*/; do printf '%s = "../../%s"\n' "$$(basename $$d)" "$${d%/}"; done; } > build/release_sbom/faro.toml
	./build/faroc audit --sbom build/release_sbom > build/faro-$(DIST_VERSION)-sbom.json
	python3 tools/check_sbom.py build/faro-$(DIST_VERSION)-sbom.json

# The version stands in a few files that must agree.
.PHONY: test-version
test-version: build/faroc
	python3 tools/version_test.py ./build/faroc $(DIST_VERSION)

dist: build/faroc sbom test-version
	@rm -rf build/faro-$(DIST_VERSION)-dist build/faro-$(DIST_VERSION)-dist.tar.gz
	@mkdir -p build/faro-$(DIST_VERSION)-dist/bin build/faro-$(DIST_VERSION)-dist/bootstrap build/faro-$(DIST_VERSION)-dist/editors
	cp build/faroc$(EXE) build/faro-$(DIST_VERSION)-dist/bin/
	cp -R runtime std spec examples docs LICENSE README.md CHANGELOG.md Makefile build/faro-$(DIST_VERSION)-dist/
	cp bootstrap/faroc.c build/faro-$(DIST_VERSION)-dist/bootstrap/faroc.c
	cp -R editors/vscode-faro build/faro-$(DIST_VERSION)-dist/editors/vscode-faro
	tar -czf build/faro-$(DIST_VERSION)-dist.tar.gz -C build faro-$(DIST_VERSION)-dist
	@rm -rf build/faro-$(DIST_VERSION)-dist

clean:
	rm -rf build .faro-cache
