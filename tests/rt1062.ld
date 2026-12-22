ENTRY(Reset_Handler)

MEMORY {
  ITCM (rx)  : ORIGIN = 0x00000000, LENGTH = 128K
  DTCM (rwx) : ORIGIN = 0x20000000, LENGTH = 128K
}

SECTIONS {
  .vectors 0x00000000 : {
    KEEP(*(.vectors))
  } > ITCM

  .text : {
    *(.text*)
    *(.rodata*)
  } > ITCM

  __data_load__ = LOADADDR(.data);
  .data : {
    . = ALIGN(4);
    __data_start__ = .;
    *(.data*)
    . = ALIGN(4);
    __data_end__ = .;
  } > DTCM AT > ITCM

  .bss : {
    . = ALIGN(4);
    __bss_start__ = .;
    *(.bss*)
    *(COMMON)
    . = ALIGN(4);
    __bss_end__ = .;
  } > DTCM

  __stack_top = ORIGIN(DTCM) + LENGTH(DTCM);
}
