ENTRY(Reset_Handler)

MEMORY {
  FLASH (rx)  : ORIGIN = 0x00000000, LENGTH = 2048K
  SRAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 512K
}

SECTIONS {
  .vectors 0x00000000 : {
    KEEP(*(.vectors))
  } > FLASH

  .text : {
    *(.text*)
    *(.rodata*)
  } > FLASH

  __data_load__ = LOADADDR(.data);
  .data : {
    . = ALIGN(4);
    __data_start__ = .;
    *(.data*)
    . = ALIGN(4);
    __data_end__ = .;
  } > SRAM AT > FLASH

  .bss : {
    . = ALIGN(4);
    __bss_start__ = .;
    *(.bss*)
    *(COMMON)
    . = ALIGN(4);
    __bss_end__ = .;
  } > SRAM

  __stack_top = ORIGIN(SRAM) + LENGTH(SRAM);
}
