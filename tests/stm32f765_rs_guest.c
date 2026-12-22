#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define USART1_BASE 0x40011000u
#define USART2_BASE 0x40004400u
#define USART_CR1_OFF 0x00u
#define USART_ISR_OFF 0x1Cu
#define USART_RDR_OFF 0x24u
#define USART_TDR_OFF 0x28u
#define USART_ISR_RXNE (1u << 5)
#define USART_ISR_TXE (1u << 7)

#define CAN1_BASE 0x40006400u
#define CAN1_MCR (*(volatile uint32_t *)(CAN1_BASE + 0x00u))
#define CAN1_TI0R (*(volatile uint32_t *)(CAN1_BASE + 0x180u))
#define CAN1_TDT0R (*(volatile uint32_t *)(CAN1_BASE + 0x184u))
#define CAN1_TDL0R (*(volatile uint32_t *)(CAN1_BASE + 0x188u))
#define CAN1_TDH0R (*(volatile uint32_t *)(CAN1_BASE + 0x18Cu))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void usart_init(uint32_t base) {
  mmio_write(base + USART_CR1_OFF, (1u << 0) | (1u << 2) | (1u << 3));
}

static void usart_putc(uint32_t base, uint8_t ch) {
  while ((mmio_read(base + USART_ISR_OFF) & USART_ISR_TXE) == 0u) {
  }
  mmio_write(base + USART_TDR_OFF, ch);
}

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  while (*s) {
    usart_putc(USART1_BASE, (uint8_t)*s++);
  }
  taskEXIT_CRITICAL();
}

static void relay_task(void *arg) {
  (void)arg;
  char buf[32];
  uint32_t len = 0u;
  int got_uart = 0;

  CAN1_MCR = 0u;

  while (!got_uart) {
    while ((mmio_read(USART2_BASE + USART_ISR_OFF) & USART_ISR_RXNE) != 0u) {
      char ch = (char)(mmio_read(USART2_BASE + USART_RDR_OFF) & 0xFFu);
      if (ch == '\n') {
        const char *expected = "CAN:F427";
        int match = (len == 8u);
        for (uint32_t i = 0u; match && i < 8u; i++) {
          if (buf[i] != expected[i]) {
            match = 0;
          }
        }
        if (match) {
          got_uart = 1;
          break;
        }
        len = 0u;
      } else if (len < (uint32_t)(sizeof(buf) - 1u)) {
        buf[len++] = ch;
      } else {
        len = 0u;
      }
    }
    if (!got_uart) {
      vTaskDelay(1);
    }
  }
  console_puts("STM32F765_UART_RX_OK\n");

  CAN1_TDT0R = 4u;
  CAN1_TDL0R = 0x46373635u; /* "F765" */
  CAN1_TDH0R = 0u;
  CAN1_TI0R = (0x234u << 21) | 1u;
  console_puts("STM32F765_CAN_TX_OK\n");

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

  usart_init(USART1_BASE);
  usart_init(USART2_BASE);
  console_puts("STM32F765_FRUSTOS_BOOT\n");

  (void)xTaskCreate(relay_task, "f765_relay", 256, NULL, 2, NULL);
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
