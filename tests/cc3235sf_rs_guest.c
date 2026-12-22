#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define UART0_BASE 0x4000C000u
#define UART1_BASE 0x4000D000u
#define UART_DR_OFF 0x00u
#define UART_FR_OFF 0x18u
#define UART_FR_RXFE (1u << 4)
#define UART_FR_TXFF (1u << 5)

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void uart_putc(uint32_t base, uint8_t ch) {
  while ((mmio_read(base + UART_FR_OFF) & UART_FR_TXFF) != 0u) {
  }
  mmio_write(base + UART_DR_OFF, ch);
}

static void uart_puts(uint32_t base, const char *s) {
  while (*s) {
    uart_putc(base, (uint8_t)*s++);
  }
}

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  uart_puts(UART0_BASE, s);
  taskEXIT_CRITICAL();
}

static void uart_pong_task(void *arg) {
  (void)arg;
  for (volatile uint32_t d = 0u; d < 4000u; d++) {
  }
  uart_puts(UART1_BASE, "CC3235:PING\n");
  console_puts("CC3235SF_UART_TX_OK\n");
  for (;;) {
    vTaskDelay(10);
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

  console_puts("CC3235SF_FRUSTOS_BOOT\n");
  (void)xTaskCreate(uart_pong_task, "cc_pong", 256, NULL, 2, NULL);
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
