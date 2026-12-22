#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define RCC_APB1HENR (*(volatile uint32_t *)0x580244ECu)

#define USART1_BASE 0x40011000u
#define USART_CR1_OFF 0x00u
#define USART_ISR_OFF 0x1Cu
#define USART_TDR_OFF 0x28u
#define USART_ISR_TXE (1u << 7)

#define ETH_BASE 0x40028000u
#define ETH_MACCR (*(volatile uint32_t *)(ETH_BASE + 0x0000u))
#define ETH_DMACRXCR (*(volatile uint32_t *)(ETH_BASE + 0x1108u))
#define ETH_DMACRXDLAR (*(volatile uint32_t *)(ETH_BASE + 0x111Cu))
#define ETH_DMACRXDTPR (*(volatile uint32_t *)(ETH_BASE + 0x1128u))
#define ETH_DMACRXRLR (*(volatile uint32_t *)(ETH_BASE + 0x1130u))

#define DES3_OWN (1u << 31)
#define RDES3_PL_MASK 0x7FFFu

#define FDCAN1_BASE 0x4000A000u
#define FDCAN_CCCR (*(volatile uint32_t *)(FDCAN1_BASE + 0x018u))
#define FDCAN_TXBAR (*(volatile uint32_t *)(FDCAN1_BASE + 0x0D0u))
#define SRAMCAN_BASE 0x4000AC00u
#define TXBUF0 ((volatile uint32_t *)(SRAMCAN_BASE + 0x000u))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static volatile uint32_t g_rx_ring[4 * 4] __attribute__((aligned(16)));
static volatile uint8_t g_rx_buf[4][0x600] __attribute__((aligned(16)));

static void console_puts(const char *s) {
  taskENTER_CRITICAL();
  while (*s) {
    while ((*(volatile uint32_t *)(USART1_BASE + USART_ISR_OFF) &
            USART_ISR_TXE) == 0u) {
    }
    *(volatile uint32_t *)(USART1_BASE + USART_TDR_OFF) =
        (uint32_t)(uint8_t)*s++;
  }
  taskEXIT_CRITICAL();
}

static void relay_task(void *arg) {
  (void)arg;
  for (uint32_t i = 0u; i < 4u; i++) {
    g_rx_ring[i * 4u + 0u] = (uint32_t)(uintptr_t)&g_rx_buf[i][0];
    g_rx_ring[i * 4u + 1u] = 0u;
    g_rx_ring[i * 4u + 2u] = 0u;
    g_rx_ring[i * 4u + 3u] = DES3_OWN;
  }
  ETH_DMACRXDLAR = (uint32_t)(uintptr_t)&g_rx_ring[0];
  ETH_DMACRXRLR = 3u;
  ETH_DMACRXDTPR = (uint32_t)(uintptr_t)&g_rx_ring[4u * 4u];
  ETH_DMACRXCR = 1u | (0x600u << 1);
  ETH_MACCR = 3u;

  int got_eth = 0;
  while (!got_eth) {
    for (uint32_t i = 0u; i < 4u; i++) {
      uint32_t d3 = g_rx_ring[i * 4u + 3u];
      if ((d3 & DES3_OWN) == 0u && (d3 & RDES3_PL_MASK) != 0u) {
        if (g_rx_buf[i][14] == 'H' && g_rx_buf[i][15] == '7' &&
            g_rx_buf[i][16] == '4' && g_rx_buf[i][17] == '3') {
          got_eth = 1;
          break;
        }
      }
    }
    if (!got_eth) {
      vTaskDelay(1);
    }
  }
  console_puts("STM32H753_ETH_RX_OK\n");

  *(volatile uint32_t *)0x58024400u |= (1u << 16); /* HSEON */
  RCC_APB1HENR |= (1u << 8); /* FDCANEN */
  FDCAN_CCCR = 0u;
  for (uint32_t i = 0u; i < 2u; i++) {
    TXBUF0[0] = 0x123u << 18;
    TXBUF0[1] = 4u << 16;
    TXBUF0[2] = 0x48373533u; /* "H753" */
    FDCAN_TXBAR = 1u;
    console_puts("STM32H753_FDCAN_TX_OK\n");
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

  *(volatile uint32_t *)(USART1_BASE + USART_CR1_OFF) =
      (1u << 0) | (1u << 2) | (1u << 3);
  console_puts("STM32H753_FRUSTOS_BOOT\n");

  (void)xTaskCreate(relay_task, "h753_relay", 256, NULL, 2, NULL);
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
