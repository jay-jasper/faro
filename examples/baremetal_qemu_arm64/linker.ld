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

    /* What each processor has for itself; faro_bare.c makes a copy for each. */
    .tbss : ALIGN(16) {
        *(.tbss .tbss.*)
    }
    __tbss_size = SIZEOF(.tbss);

    .bss : ALIGN(8) {
        __bss_start = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(8);
        __bss_end = .;
    }

    . = ALIGN(16);
    . += 0x10000; /* 64 KiB kernel stack */
    __stack_top = .;
    . += 0x10000; /* and one for a second processor */
    __second_stack_top = .;

    /DISCARD/ : {
        *(.comment)
        *(.note.*)
    }
}
