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

#define ETH_BASE 0x40028000u
#define ETH_MACCR (*(volatile uint32_t *)(ETH_BASE + 0x0000u))
#define ETH_DMACTXCR (*(volatile uint32_t *)(ETH_BASE + 0x1104u))
#define ETH_DMACTXDLAR (*(volatile uint32_t *)(ETH_BASE + 0x1114u))
#define ETH_DMACTXDTPR (*(volatile uint32_t *)(ETH_BASE + 0x1120u))
#define ETH_DMACTXRLR (*(volatile uint32_t *)(ETH_BASE + 0x112Cu))

#define DES3_OWN (1u << 31)
#define DES3_FD (1u << 29)
#define DES3_LD (1u << 28)

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static volatile uint32_t g_tx_ring[4 * 4] __attribute__((aligned(16)));
static volatile uint8_t g_tx_buf[64] __attribute__((aligned(16)));

static inline void mmio_write(uint32_t addr, uint32_t val) {
  *(volatile uint32_t *)(uintptr_t)addr = val;
}

static inline uint32_t mmio_read(uint32_t addr) {
  return *(volatile uint32_t *)(uintptr_t)addr;
}

static void usart_init(uint32_t base) {
  mmio_write(base + USART_CR1_OFF, (1u << 0) | (1u << 2) | (1u << 3));
}

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  while (*s) {
    while ((mmio_read(USART1_BASE + USART_ISR_OFF) & USART_ISR_TXE) == 0u) {
    }
    mmio_write(USART1_BASE + USART_TDR_OFF, (uint32_t)(uint8_t)*s++);
  }
  taskEXIT_CRITICAL();
}

static void relay_task(void *arg) {
  (void)arg;
  char buf[32];
  uint32_t len = 0u;
  int got_uart = 0;

  while (!got_uart) {
    while ((mmio_read(USART2_BASE + USART_ISR_OFF) & USART_ISR_RXNE) != 0u) {
      char ch = (char)(mmio_read(USART2_BASE + USART_RDR_OFF) & 0xFFu);
      if (ch == '\n') {
        const char *expected = "H7:F439";
        int match = (len == 7u);
        for (uint32_t i = 0u; match && i < 7u; i++) {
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
  console_puts("STM32H743_UART_RX_OK\n");

  for (uint32_t i = 0u; i < 5u; i++) {
    g_tx_buf[i] = (uint8_t)(i == 0u ? 0x02u : 0x00u);
    g_tx_buf[6u + i] = (uint8_t)(i == 0u ? 0x02u : 0x00u);
  }
  g_tx_buf[5] = 0x02u;
  g_tx_buf[11] = 0x01u;
  g_tx_buf[12] = 0x88u;
  g_tx_buf[13] = 0xB5u;
  g_tx_buf[14] = 'H';
  g_tx_buf[15] = '7';
  g_tx_buf[16] = '4';
  g_tx_buf[17] = '3';

  ETH_DMACTXDLAR = (uint32_t)(uintptr_t)&g_tx_ring[0];
  ETH_DMACTXRLR = 3u;
  ETH_DMACTXCR = 1u;
  ETH_MACCR = 3u;

  for (uint32_t idx = 0u; idx < 2u; idx++) {
    g_tx_ring[idx * 4u + 0u] = (uint32_t)(uintptr_t)&g_tx_buf[0];
    g_tx_ring[idx * 4u + 1u] = 0u;
    g_tx_ring[idx * 4u + 2u] = 30u;
    g_tx_ring[idx * 4u + 3u] = DES3_OWN | DES3_FD | DES3_LD;
    ETH_DMACTXDTPR = (uint32_t)(uintptr_t)&g_tx_ring[((idx + 1u) % 4u) * 4u];
    console_puts("STM32H743_ETH_TX_OK\n");
    vTaskDelay(1);
  }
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
  console_puts("STM32H743_FRUSTOS_BOOT\n");

  (void)xTaskCreate(relay_task, "h743_relay", 256, NULL, 2, NULL);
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
