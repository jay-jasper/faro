FARO ?= cargo run --manifest-path ../../Cargo.toml -p faro-cli --
CC ?= aarch64-linux-gnu-gcc
QEMU ?= qemu-system-aarch64

BUILD_DIR ?= build
CFLAGS = -std=c11 -ffreestanding -fno-builtin -nostdlib -mgeneral-regs-only -O2 -Wall -Wextra -Werror -I$(BUILD_DIR)
LDFLAGS = -nostdlib -ffreestanding -static -Wl,-T,linker.ld -Wl,--build-id=none

.PHONY: all c check run clean

all: $(BUILD_DIR)/kernel.elf

check:
	$(FARO) check uart_demo.faro

$(BUILD_DIR)/uart_demo.c: uart_demo.faro
	@mkdir -p $(BUILD_DIR)
	$(FARO) build --freestanding --emit=c uart_demo.faro -o $(BUILD_DIR)/uart_demo.c

$(BUILD_DIR)/kernel.elf: $(BUILD_DIR)/uart_demo.c boot.S linker.ld
	$(CC) $(CFLAGS) -c boot.S -o $(BUILD_DIR)/boot.o
	$(CC) $(CFLAGS) -c $(BUILD_DIR)/uart_demo.c -o $(BUILD_DIR)/uart_demo.o
	$(CC) $(LDFLAGS) $(BUILD_DIR)/boot.o $(BUILD_DIR)/uart_demo.o -o $(BUILD_DIR)/kernel.elf

run: $(BUILD_DIR)/kernel.elf
	$(QEMU) -M virt -cpu cortex-a57 -nographic -kernel $(BUILD_DIR)/kernel.elf

clean:
	rm -rf $(BUILD_DIR)
