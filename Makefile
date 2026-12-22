CC ?= cc
CFLAGS ?= -std=c11 -Wall -Wextra -Werror -O2

COMPILER_SRCS := \
	compiler/faroc/src/ast.faro \
	compiler/faroc/src/lexer.faro \
	compiler/faroc/src/parser.faro \
	compiler/faroc/src/codegen.faro \
	compiler/faroc/src/checker.faro \
	compiler/faroc/src/project.faro \
	compiler/faroc/src/main.faro

COMPILER_TEST_SRCS := \
	compiler/faroc/src/ast.faro \
	compiler/faroc/src/lexer.faro \
	compiler/faroc/src/parser.faro \
	compiler/faroc/src/codegen.faro \
	compiler/faroc/src/checker.faro \
	compiler/faroc/src/project.faro \
	compiler/faroc/tests/frontend_test.faro

.PHONY: check-all bootstrap verify-fixed-point test-std test-compiler test-c-abi clean

check-all: bootstrap verify-fixed-point test-std test-compiler test-c-abi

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

clean:
	rm -rf build
