CC ?= cc
CFLAGS ?= -std=c11 -Wall -Wextra -Werror -O2
PREFIX ?= /usr/local

COMPILER_SRCS := \
	compiler/faroc/src/ast.faro \
	compiler/faroc/src/lexer.faro \
	compiler/faroc/src/parser.faro \
	compiler/faroc/src/codegen.faro \
	compiler/faroc/src/checker.faro \
	compiler/faroc/src/project.faro \
	compiler/faroc/src/lsp.faro \
	compiler/faroc/src/main.faro

COMPILER_TEST_SRCS := \
	compiler/faroc/src/ast.faro \
	compiler/faroc/src/lexer.faro \
	compiler/faroc/src/parser.faro \
	compiler/faroc/src/codegen.faro \
	compiler/faroc/src/checker.faro \
	compiler/faroc/src/project.faro \
	compiler/faroc/src/lsp.faro \
	compiler/faroc/tests/frontend_test.faro

.PHONY: check-all bootstrap verify-fixed-point test-std test-compiler test-c-abi test-lsp install dist clean

check-all: bootstrap verify-fixed-point test-std test-compiler test-c-abi test-lsp

build/faroc: bootstrap/faroc.c runtime/faro_rt.c runtime/faro_rt.h
	@mkdir -p build
	$(CC) $(CFLAGS) -Iruntime bootstrap/faroc.c runtime/faro_rt.c -pthread -o build/faroc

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
	./build/faroc emit-c --freestanding -o build/std_core_fs.c std/core
	$(CC) -std=c11 -ffreestanding -fno-builtin -Wall -Wextra -Werror -Iruntime -c build/std_core_fs.c -o build/std_core_fs.o

test-compiler: build/faroc
	@mkdir -p build
	./build/faroc test --rt runtime -o build/test_faroc $(COMPILER_TEST_SRCS)

test-c-abi: build/faroc
	@mkdir -p build
	./build/faroc build --emit=lib --rt runtime --prefix faro_core --header build/faro_core_api.h -o build/libfaro_core.a std/core
	$(CC) -std=c11 -Wall -Wextra -Werror -Ibuild examples/c_abi_embed/host.c build/libfaro_core.a -pthread -o build/c_abi_host
	./build/c_abi_host

test-lsp: build/faroc
	python3 -c 'import json, subprocess; frame=lambda o: (lambda b: f"Content-Length: {len(b)}\r\n\r\n".encode("ascii")+b)(json.dumps(o).encode("utf-8")); msgs=b"".join([frame({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),frame({"jsonrpc":"2.0","method":"initialized","params":{}}),frame({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///ok.faro","languageId":"faro","version":1,"text":"pub fn add(a: i64, b: i64) -> i64 {\n    return a + b\n}\n"}}}),frame({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///ok.faro","version":2},"contentChanges":[{"text":"fn dup() {}\nfn dup() {}\n"}]}}),frame({"jsonrpc":"2.0","id":2,"method":"shutdown","params":None}),frame({"jsonrpc":"2.0","method":"exit","params":None})]); p=subprocess.run(["./build/faroc","lsp"],input=msgs,stdout=subprocess.PIPE,stderr=subprocess.PIPE,check=False); out=p.stdout.decode("utf-8"); assert p.returncode==0, f"lsp exit {p.returncode}: {p.stderr.decode()}"; assert "faroc-lsp" in out, out; assert "\"diagnostics\":[]" in out, out; assert "E_DUPLICATE_DEF" in out, out; print("faroc lsp smoke test ok")'

install: build/faroc
	install -d $(PREFIX)/bin $(PREFIX)/share/faro
	install -m 755 build/faroc $(PREFIX)/bin/faroc
	rm -rf $(PREFIX)/share/faro/runtime $(PREFIX)/share/faro/std
	cp -R runtime $(PREFIX)/share/faro/runtime
	cp -R std $(PREFIX)/share/faro/std

dist: build/faroc
	@rm -rf build/faro-0.3.0-dist build/faro-0.3.0-dist.tar.gz
	@mkdir -p build/faro-0.3.0-dist/bin build/faro-0.3.0-dist/bootstrap build/faro-0.3.0-dist/editors
	cp build/faroc build/faro-0.3.0-dist/bin/faroc
	cp -R runtime std examples README.md Makefile build/faro-0.3.0-dist/
	cp bootstrap/faroc.c build/faro-0.3.0-dist/bootstrap/faroc.c
	cp -R editors/vscode-faro build/faro-0.3.0-dist/editors/vscode-faro
	tar -czf build/faro-0.3.0-dist.tar.gz -C build faro-0.3.0-dist
	@rm -rf build/faro-0.3.0-dist

clean:
	rm -rf build
