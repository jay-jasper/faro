ENTRY(_start)

SECTIONS {
    . = 0x40000000;

    .text.boot : {
        KEEP(*(.text.boot))
    }

    .text : {
        *(.text .text.*)
    }

    .rodata : ALIGN(8) {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(8) {
        *(.data .data.*)
    }

    .bss : ALIGN(8) {
        __bss_start = .;
        *(.bss .bss.* COMMON)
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
