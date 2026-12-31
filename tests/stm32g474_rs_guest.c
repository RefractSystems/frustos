#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define USART1_BASE 0x40013800u
#define USART2_BASE 0x40004400u
#define USART_CR1_OFF 0x00u
#define USART_ISR_OFF 0x1Cu
#define USART_RDR_OFF 0x24u
#define USART_TDR_OFF 0x28u

#define USART_ISR_RXNE (1u << 5)
#define USART_ISR_TXE (1u << 7)

#define RCC_APB1ENR1 (*(volatile uint32_t *)0x40021058u)
#define FDCAN1_BASE 0x40006400u
#define FDCAN_CCCR (*(volatile uint32_t *)(FDCAN1_BASE + 0x018u))
/* RM0440 §44.4.30: FDCAN_TXBAR is at offset 0x0CC (0x0D0 is FDCAN_TXBCR). */
#define FDCAN_TXBAR (*(volatile uint32_t *)(FDCAN1_BASE + 0x0CCu))
#define SRAMCAN_BASE 0x4000A400u
/* RM0440 §44.3.3: TX buffer 0 starts at word 158 (byte offset 0x278). */
#define TXBUF0 ((volatile uint32_t *)(SRAMCAN_BASE + 0x278u))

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

static void console_puts(const char *str) {
  taskENTER_CRITICAL();
  while (*str) {
    usart_putc(USART2_BASE, (uint8_t)*str++);
  }
  taskEXIT_CRITICAL();
}

static void relay_task(void *arg) {
  (void)arg;
  char buf[32];
  uint32_t len = 0u;
  int got_uart = 0;

  RCC_APB1ENR1 |= (1u << 25); /* FDCANEN */
  FDCAN_CCCR = 0u;

  while (!got_uart) {
    while ((mmio_read(USART1_BASE + USART_ISR_OFF) & USART_ISR_RXNE) != 0u) {
      char ch = (char)(mmio_read(USART1_BASE + USART_RDR_OFF) & 0xFFu);
      if (ch == '\n') {
        const char *expected = "GW:S32K144";
        int match = (len == 10u);
        for (uint32_t i = 0u; match && i < 10u; i++) {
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

  console_puts("[stm32g474] USART1 RX: received authorized frame \"GW:S32K144\" from S32K144\n");
  console_puts("STM32G474_UART_RX_OK\n");

  for (;;) {
    TXBUF0[0] = 0x123u << 18;
    TXBUF0[1] = 4u << 16;
    TXBUF0[2] = 0x47344644u; /* "G4FD" */
    FDCAN_TXBAR = 1u;
    console_puts("[stm32g474] FDCAN1 -> RA6M5: authorized CAN-FD frame 0x47344644 transmitted\n");
    console_puts("STM32G474_FDCAN_TX_OK\n");
    vTaskDelay(1);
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
  console_puts("STM32G474_FRUSTOS_BOOT\n");

  (void)xTaskCreate(relay_task, "g4_relay", 256, NULL, 2, NULL);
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
