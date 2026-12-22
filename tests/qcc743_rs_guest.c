#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define PL011_DR (*(volatile uint32_t *)0x09000000u)
#define QCC743_UART0_WDATA (*(volatile uint32_t *)(0x2000A000u + 0x88u))

#define WIFI_BASE 0x18020000u
#define WIFI_CTRL (*(volatile uint32_t *)(WIFI_BASE + 0x00u))
#define WIFI_RX_CTRL (*(volatile uint32_t *)(WIFI_BASE + 0x0Cu))
#define WIFI_INT_STATUS (*(volatile uint32_t *)(WIFI_BASE + 0x10u))

static void console_puts(const char *s) {
  while (*s) {
    PL011_DR = (uint32_t)(uint8_t)*s++;
  }
}

static void uart0_puts(const char *s) {
  while (*s) {
    QCC743_UART0_WDATA = (uint32_t)(uint8_t)*s++;
  }
}

static uint32_t g_wifi_rx_frame[16];
static uint32_t g_wifi_rx_desc[4];

static void wifi_rx_task(void *arg) {
  (void)arg;
  g_wifi_rx_desc[0] = (uint32_t)(uintptr_t)&g_wifi_rx_frame[0];
  g_wifi_rx_desc[1] = 64u;
  g_wifi_rx_desc[2] = 0x80000000u;
  g_wifi_rx_desc[3] = 0u;

  WIFI_RX_CTRL = (uint32_t)(uintptr_t)&g_wifi_rx_desc[0];
  WIFI_CTRL = 3u; /* ENABLE | RX_STANDBY */

  while ((WIFI_INT_STATUS & 2u) == 0u) {
    taskYIELD();
  }

  if (g_wifi_rx_frame[6] == 0x51434130u) {
    *(volatile uint32_t *)0x80100000u = g_wifi_rx_frame[6];
  }

  for (;;) {
    taskYIELD();
  }
}

extern char _bss_start[], _bss_end[], _stack_top[];

int main(void) {
  console_puts("QCC743_FRUSTOS_BOOT\n");
  (void)xTaskCreate(wifi_rx_task, "qcc_wifi_rx", 256, NULL, 2, NULL);
  vTaskStartScheduler();
  for (;;) {
  }
}

__attribute__((section(".text.entry"), naked)) void _start(void) {
  __asm__ volatile("la sp, _stack_top\n"
                   "la t0, _bss_start\n"
                   "la t1, _bss_end\n"
                   "1:\n"
                   "bgeu t0, t1, 2f\n"
                   "sw zero, 0(t0)\n"
                   "addi t0, t0, 4\n"
                   "j 1b\n"
                   "2:\n"
                   "j main\n");
}
