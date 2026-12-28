FAROC ?= ../../build/faroc
RUNTIME ?= ../../runtime
ifeq ($(origin CC),default)
CC = aarch64-linux-gnu-gcc
endif
QEMU ?= qemu-system-aarch64

BUILD_DIR ?= build
CFLAGS = -std=c11 -ffreestanding -fno-builtin -nostdlib -mgeneral-regs-only -O2 -Wall -Wextra -Werror -I$(RUNTIME)
# Without an MMU an access must be aligned, and calls of libgcc for atomic operations need a system.
HEAP_CFLAGS = -std=c11 -ffreestanding -fno-stack-protector -mstrict-align -mno-outline-atomics -O2 -Wall -Wextra -Werror -I$(RUNTIME)/bare -I$(RUNTIME)
LDFLAGS = -nostdlib -ffreestanding -static -Wl,-T,linker.ld -Wl,--build-id=none

.PHONY: all check run run-heap run-timer run-cores clean

all: $(BUILD_DIR)/kernel.elf $(BUILD_DIR)/heap.elf $(BUILD_DIR)/timer.elf $(BUILD_DIR)/cores.elf

check:
	$(FAROC) check uart.faro uart_demo.faro
	$(FAROC) check uart.faro heap_demo.faro
	$(FAROC) check uart.faro cores_demo.faro
	$(FAROC) check uart.faro timer.faro timer_demo.faro

$(BUILD_DIR)/uart_demo.c: uart.faro uart_demo.faro
	@mkdir -p $(BUILD_DIR)
	$(FAROC) emit-c --freestanding -o $(BUILD_DIR)/uart_demo.c uart.faro uart_demo.faro

$(BUILD_DIR)/kernel.elf: $(BUILD_DIR)/uart_demo.c boot.S linker.ld
	$(CC) -c boot.S -o $(BUILD_DIR)/boot.o
	$(CC) $(CFLAGS) -c $(BUILD_DIR)/uart_demo.c -o $(BUILD_DIR)/uart_demo.o
	$(CC) $(LDFLAGS) $(BUILD_DIR)/boot.o $(BUILD_DIR)/uart_demo.o -o $(BUILD_DIR)/kernel.elf

$(BUILD_DIR)/cores.elf: HEAP_CFLAGS += -DFARO_BARE_CORES=2

$(BUILD_DIR)/heap.elf $(BUILD_DIR)/timer.elf $(BUILD_DIR)/cores.elf: $(BUILD_DIR)/%.elf: %_demo.faro uart.faro timer.faro boot.S linker.ld
	@mkdir -p $(BUILD_DIR)
	$(FAROC) emit-c --freestanding --heap=64K -o $(BUILD_DIR)/$*_demo.c uart.faro timer.faro $<
	$(CC) $(HEAP_CFLAGS) $(LDFLAGS) boot.S $(BUILD_DIR)/$*_demo.c $(RUNTIME)/bare/faro_bare.c -lgcc -o $@

run: $(BUILD_DIR)/kernel.elf
	$(QEMU) -M virt -cpu cortex-a57 -nographic -kernel $(BUILD_DIR)/kernel.elf

run-heap run-timer run-cores: run-%: $(BUILD_DIR)/%.elf
	$(QEMU) -M virt -smp 2 -cpu cortex-a57 -nographic -kernel $<

clean:
	rm -rf $(BUILD_DIR)
