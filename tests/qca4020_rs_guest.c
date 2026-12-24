#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define PL011_DR (*(volatile uint32_t *)0x09000000u)

#define QCA_UART0_BASE 0x40004000u
#define QCA_UART0_DATA (*(volatile uint32_t *)(QCA_UART0_BASE + 0x00u))
#define QCA_UART0_STATUS (*(volatile uint32_t *)(QCA_UART0_BASE + 0x04u))
#define QCA_UART0_RX_READY (1u << 1)

#define WLAN_BASE 0x40020000u
#define WLAN_CTRL (*(volatile uint32_t *)(WLAN_BASE + 0x00u))
#define WLAN_TX_DESC (*(volatile uint32_t *)(WLAN_BASE + 0x08u))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static uint32_t g_tx_buf[8];
static uint32_t g_tx_desc[4];

static void relay_task(void *arg) {
  (void)arg;
  char buf[32];
  uint32_t len = 0u;
  int got_uart = 0;

  while (!got_uart) {
    while ((QCA_UART0_STATUS & QCA_UART0_RX_READY) != 0u) {
      char ch = (char)(QCA_UART0_DATA & 0xFFu);
      if (ch == '\n') {
        const char *expected = "RF:CC1354";
        int match = (len == 9u);
        for (uint32_t i = 0u; match && i < 9u; i++) {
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
      taskYIELD();
    }
  }
  *(volatile uint32_t *)0x20008000u = 0x51434130u; /* "QCA0" */

  g_tx_buf[0] = 0x00000008u;
  g_tx_buf[1] = 0x02010203u;
  g_tx_buf[2] = 0x05040201u;
  g_tx_buf[3] = 0x06050403u;
  g_tx_buf[4] = 0x01020304u;
  g_tx_buf[5] = 0x00000506u;
  g_tx_buf[6] = 0x51434130u; /* "QCA0" */

  g_tx_desc[0] = (uint32_t)(uintptr_t)&g_tx_buf[0];
  g_tx_desc[1] = 28u;
  g_tx_desc[2] = 0x80000000u;
  g_tx_desc[3] = 0u;

  WLAN_TX_DESC = (uint32_t)(uintptr_t)&g_tx_desc[0];
  WLAN_CTRL = 0x09u; /* ENABLE | TX_START */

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

  (void)xTaskCreate(relay_task, "qca_relay", 256, NULL, 2, NULL);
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
