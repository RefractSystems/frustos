#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define PORTB_PCR0 (*(volatile uint32_t *)0x4004A000u)
#define PORTB_PCR1 (*(volatile uint32_t *)0x4004A004u)
#define PORTC_PCR6 (*(volatile uint32_t *)0x4004B018u)
#define PORTC_PCR7 (*(volatile uint32_t *)0x4004B01Cu)
#define LPUART0_BASE 0x4006A000u
#define LPUART1_BASE 0x4006B000u
#define LPUART_STAT_OFF 0x14u
#define LPUART_CTRL_OFF 0x18u
#define LPUART_DATA_OFF 0x1Cu

#define LPUART_STAT_TDRE (1u << 23)
#define LPUART_CTRL_TE (1u << 19)
#define LPUART_CTRL_RE (1u << 18)

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void lpuart_init(uint32_t base) {
  mmio_write(base + LPUART_CTRL_OFF, LPUART_CTRL_TE | LPUART_CTRL_RE);
}

static void lpuart_putc(uint32_t base, uint8_t byte) {
  while ((mmio_read(base + LPUART_STAT_OFF) & LPUART_STAT_TDRE) == 0u) {
  }
  mmio_write(base + LPUART_DATA_OFF, byte);
}

static void lpuart_puts(uint32_t base, const char *str) {
  while (*str) {
    lpuart_putc(base, (uint8_t)*str++);
  }
}

static void console_puts(const char *str) {
  taskENTER_CRITICAL();
  while (*str) {
    lpuart_putc(LPUART0_BASE, (uint8_t)*str++);
  }
  taskEXIT_CRITICAL();
}

static void uart_tx_task(void *arg) {
  (void)arg;
  vTaskDelay(10);
  lpuart_puts(LPUART1_BASE, "GW:S32K144\n");
  console_puts("[s32k144] LPUART1 -> STM32G474: sent trigger \"GW:S32K144\" "
               "(11 bytes)\n");
  console_puts("S32K144_UART_TX_OK\n");
  for (;;) {
    vTaskDelay(100);
  }
}

extern uint32_t __stack_top;
extern uint32_t __data_load__[], __data_start__[], __data_end__[];
extern uint32_t __bss_start__[], __bss_end__[];

extern void SVC_Handler(void);
extern void PendSV_Handler(void);
extern void SysTick_Handler(void);

static void default_handler(void) {
  for (;;) {
  }
}

void Reset_Handler(void) {
  uint32_t *src = __data_load__;
  uint32_t *dst = __data_start__;
  while (dst < __data_end__) {
    *dst++ = *src++;
  }
  for (dst = __bss_start__; dst < __bss_end__; ++dst) {
    *dst = 0u;
  }

  SCB_CPACR |= (0xFu << 20);
  __asm volatile("dsb");
  __asm volatile("isb");

  PORTB_PCR0 = 0x200u;
  PORTB_PCR1 = 0x200u;
  PORTC_PCR6 = 0x200u;
  PORTC_PCR7 = 0x200u;
  lpuart_init(LPUART0_BASE);
  lpuart_init(LPUART1_BASE);
  console_puts("[s32k144] Booting UART trigger node (NXP S32K144, Cortex-M4F, "
               "48 MHz)\n");
  console_puts("S32K144_FRUSTOS_BOOT\n");

  (void)xTaskCreate(uart_tx_task, "s32k_tx", 256, NULL, 2, NULL);
  vTaskStartScheduler();
  for (;;) {
  }
}

__attribute__((section(".vectors"), used)) void (*const vectors[16])(void) = {
    (void (*)(void))(&__stack_top),
    Reset_Handler,
    default_handler,
    default_handler,
    default_handler,
    default_handler,
    default_handler,
    0,
    0,
    0,
    0,
    SVC_Handler,
    default_handler,
    0,
    PendSV_Handler,
    SysTick_Handler,
};
