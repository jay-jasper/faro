CC ?= cc
CFLAGS ?= -std=c11 -Wall -Wextra -Werror -O2

SELFHOST_SRCS := \
	selfhost/faroc/src/ast.faro \
	selfhost/faroc/src/lexer.faro \
	selfhost/faroc/src/parser.faro \
	selfhost/faroc/src/codegen.faro \
	selfhost/faroc/src/main.faro

SELFHOST_TEST_SRCS := \
	selfhost/faroc/src/ast.faro \
	selfhost/faroc/src/lexer.faro \
	selfhost/faroc/src/parser.faro \
	selfhost/faroc/src/codegen.faro \
	selfhost/faroc/tests/frontend_test.faro

STD_CORE_SRCS := \
	std/core/src/ascii.faro \
	std/core/src/math.faro \
	std/core/src/search.faro

STD_COLLECTIONS_SRCS := \
	std/collections/src/deque.faro \
	std/collections/src/ordered_map.faro \
	std/collections/src/set.faro \
	std/collections/src/sort.faro

STD_TEXT_SRCS := \
	std/text/src/encoding.faro \
	std/text/src/json.faro \
	std/text/src/str_ext.faro

.PHONY: check-all bootstrap verify-fixed-point test-std test-selfhost clean

check-all: bootstrap verify-fixed-point test-std test-selfhost

build/faroc: bootstrap/faroc.c runtime/faro_rt.c runtime/faro_rt.h
	@mkdir -p build
	$(CC) $(CFLAGS) -Iruntime bootstrap/faroc.c runtime/faro_rt.c -pthread -o build/faroc

bootstrap: build/faroc

verify-fixed-point: build/faroc
	@mkdir -p build
	./build/faroc --version
	./build/faroc emit-c --check-leaks -o build/faroc_next.c $(SELFHOST_SRCS)
	diff -u bootstrap/faroc.c build/faroc_next.c

test-std: build/faroc
	@mkdir -p build
	./build/faroc test --rt runtime -o build/test_core $(STD_CORE_SRCS) std/core/tests/core_test.faro
	./build/faroc test --rt runtime -o build/test_collections $(STD_COLLECTIONS_SRCS) std/collections/tests/collections_test.faro
	./build/faroc test --rt runtime -o build/test_text $(STD_TEXT_SRCS) std/text/tests/text_test.faro
	./build/faroc test --rt runtime -o build/test_path std/path/src/path.faro std/path/tests/path_test.faro
	./build/faroc test --rt runtime -o build/test_cli std/cli/src/cli.faro std/cli/tests/cli_test.faro
	./build/faroc test --rt runtime -o build/test_testing std/testing/src/assert.faro std/testing/tests/testing_test.faro
	./build/faroc emit-c --freestanding -o build/std_core_fs.c std/core/src/math.faro std/core/src/ascii.faro std/core/src/search.faro
	$(CC) -std=c11 -ffreestanding -fno-builtin -Wall -Wextra -Werror -Iruntime -c build/std_core_fs.c -o build/std_core_fs.o

test-selfhost: build/faroc
	@mkdir -p build
	./build/faroc test --rt runtime -o build/test_faroc $(SELFHOST_TEST_SRCS)

clean:
	rm -rf build
