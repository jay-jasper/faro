FAROC ?= ../../build/faroc
RUNTIME ?= ../../runtime
CC ?= aarch64-linux-gnu-gcc
QEMU ?= qemu-system-aarch64

BUILD_DIR ?= build
CFLAGS = -std=c11 -ffreestanding -fno-builtin -nostdlib -mgeneral-regs-only -O2 -Wall -Wextra -Werror -I$(RUNTIME)
# Without an MMU an access must be aligned, and calls of libgcc for atomic operations need a system.
HEAP_CFLAGS = -std=c11 -ffreestanding -mstrict-align -mno-outline-atomics -O2 -Wall -Wextra -Werror -I$(RUNTIME)/bare -I$(RUNTIME)
LDFLAGS = -nostdlib -ffreestanding -static -Wl,-T,linker.ld -Wl,--build-id=none

.PHONY: all check run run-heap clean

all: $(BUILD_DIR)/kernel.elf $(BUILD_DIR)/heap.elf

check:
	$(FAROC) check uart.faro uart_demo.faro
	$(FAROC) check uart.faro heap_demo.faro

$(BUILD_DIR)/uart_demo.c: uart.faro uart_demo.faro
	@mkdir -p $(BUILD_DIR)
	$(FAROC) emit-c --freestanding -o $(BUILD_DIR)/uart_demo.c uart.faro uart_demo.faro

$(BUILD_DIR)/kernel.elf: $(BUILD_DIR)/uart_demo.c boot.S linker.ld
	$(CC) $(CFLAGS) -c boot.S -o $(BUILD_DIR)/boot.o
	$(CC) $(CFLAGS) -c $(BUILD_DIR)/uart_demo.c -o $(BUILD_DIR)/uart_demo.o
	$(CC) $(LDFLAGS) $(BUILD_DIR)/boot.o $(BUILD_DIR)/uart_demo.o -o $(BUILD_DIR)/kernel.elf

$(BUILD_DIR)/heap.elf: uart.faro heap_demo.faro boot.S linker.ld
	@mkdir -p $(BUILD_DIR)
	$(FAROC) emit-c --freestanding --heap=64K -o $(BUILD_DIR)/heap_demo.c uart.faro heap_demo.faro
	$(CC) $(HEAP_CFLAGS) $(LDFLAGS) boot.S $(BUILD_DIR)/heap_demo.c $(RUNTIME)/bare/faro_bare.c -lgcc -o $(BUILD_DIR)/heap.elf

run: $(BUILD_DIR)/kernel.elf
	$(QEMU) -M virt -cpu cortex-a57 -nographic -kernel $(BUILD_DIR)/kernel.elf

run-heap: $(BUILD_DIR)/heap.elf
	$(QEMU) -M virt -cpu cortex-a57 -nographic -kernel $(BUILD_DIR)/heap.elf

clean:
	rm -rf $(BUILD_DIR)
