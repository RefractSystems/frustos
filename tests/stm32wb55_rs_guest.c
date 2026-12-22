#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define USART1_BASE 0x40013800u
#define USART_CR1_OFF 0x00u
#define USART_ISR_OFF 0x1Cu
#define USART_RDR_OFF 0x24u
#define USART_TDR_OFF 0x28u
#define USART_ISR_RXNE (1u << 5)
#define USART_ISR_TXE (1u << 7)

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void usart_putc(uint8_t ch) {
  while ((mmio_read(USART1_BASE + USART_ISR_OFF) & USART_ISR_TXE) == 0u) {
  }
  mmio_write(USART1_BASE + USART_TDR_OFF, ch);
}

static void usart_puts(const char *s) {
  while (*s) {
    usart_putc((uint8_t)*s++);
  }
}

static volatile uint32_t g_wb_rx_ok = 0u;

static void uart_bridge_task(void *arg) {
  (void)arg;
  char buf[32];
  uint32_t len = 0u;

  for (;;) {
    while ((mmio_read(USART1_BASE + USART_ISR_OFF) & USART_ISR_RXNE) != 0u) {
      char ch = (char)(mmio_read(USART1_BASE + USART_RDR_OFF) & 0xFFu);
      if (ch == '\n') {
        const char *expected = "CC3235:PING";
        int match = (len == 11u);
        for (uint32_t i = 0u; match && i < 11u; i++) {
          if (buf[i] != expected[i]) {
            match = 0;
          }
        }
        if (match) {
          g_wb_rx_ok = 0x57424F4Bu; /* "WBOK" */
          *(volatile uint32_t *)0x20010000u = 0x57424F4Bu;
        }
        len = 0u;
      } else if (len < (uint32_t)(sizeof(buf) - 1u)) {
        buf[len++] = ch;
      } else {
        len = 0u;
      }
    }
    taskYIELD();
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

  mmio_write(USART1_BASE + USART_CR1_OFF, (1u << 0) | (1u << 2) | (1u << 3));

  (void)xTaskCreate(uart_bridge_task, "wb_bridge", 256, NULL, 2, NULL);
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
