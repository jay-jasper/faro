ENTRY(_start)

SECTIONS {
    . = 0x80000000;

    .text : {
        KEEP(*(.text.boot))
        *(.text .text.*)
    }

    .rodata : ALIGN(8) {
        *(.rodata .rodata.* .srodata .srodata.*)
    }

    .data : ALIGN(8) {
        *(.data .data.* .sdata .sdata.*)
    }

    .bss : ALIGN(8) {
        __bss_start = .;
        *(.sbss .sbss.* .bss .bss.* COMMON)
        . = ALIGN(8);
        __bss_end = .;
    }

    . = ALIGN(16);
    . += 0x10000; /* 64 KiB kernel stack */
    __stack_top = .;

    /DISCARD/ : {
        *(.comment)
        *(.note.*)
    }
}
