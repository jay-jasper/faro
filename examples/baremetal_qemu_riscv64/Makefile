FAROC ?= ../../build/faroc
RUNTIME ?= ../../runtime
ifeq ($(origin CC),default)
CC = riscv64-linux-gnu-gcc
endif
QEMU ?= qemu-system-riscv64

BUILD_DIR ?= build
# The kernels are those of the example for ARM64; only what belongs to the board is here.
KERNELS = ../baremetal_qemu_arm64
CFLAGS = -std=c11 -ffreestanding -fno-stack-protector -fno-pie -march=rv64gc -mabi=lp64d -mcmodel=medany -O2 -Wall -Wextra -Werror -I$(RUNTIME)/bare -I$(RUNTIME)
LDFLAGS = -nostdlib -static -Wl,-T,linker.ld -Wl,--build-id=none

.PHONY: all run-heap run-timer run-cores clean

all: $(BUILD_DIR)/heap.elf $(BUILD_DIR)/timer.elf $(BUILD_DIR)/cores.elf

$(BUILD_DIR)/cores.elf: CFLAGS += -DFARO_BARE_CORES=2

$(BUILD_DIR)/%.elf: $(KERNELS)/%_demo.faro uart.faro timer.faro boot.S linker.ld
	@mkdir -p $(BUILD_DIR)
	$(FAROC) emit-c --freestanding --heap=64K -o $(BUILD_DIR)/$*_demo.c uart.faro timer.faro $<
	$(CC) $(CFLAGS) $(LDFLAGS) boot.S $(BUILD_DIR)/$*_demo.c $(RUNTIME)/bare/faro_bare.c -lgcc -o $@

run-heap run-timer run-cores: run-%: $(BUILD_DIR)/%.elf
	$(QEMU) -M virt -smp 2 -bios none -nographic -kernel $<

clean:
	rm -rf $(BUILD_DIR)
