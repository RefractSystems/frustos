#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define IEEE802154_BASE 0x60047000u
#define IEEE802154_COMMAND (*(volatile uint32_t *)(IEEE802154_BASE + 0x00u))
#define IEEE802154_TXDMA_ADDR (*(volatile uint32_t *)(IEEE802154_BASE + 0xD0u))
#define CMD_TX_START 1u

static uint8_t g_tx_frame[32];

static void ieee802154_tx_task(void *arg) {
  (void)arg;
  for (int i = 0; i < 64; i++) {
    taskYIELD();
  }

  const uint8_t psdu[] = {0x61, 0x88, 0x01, 0x34, 0x12, 0x01, 0x00,
                          0x02, 0x00, 'H',  '2',  'R',  'F'};
  g_tx_frame[0] = (uint8_t)sizeof(psdu);
  for (uint32_t i = 0u; i < (uint32_t)sizeof(psdu); i++) {
    g_tx_frame[1u + i] = psdu[i];
  }
  IEEE802154_TXDMA_ADDR = (uint32_t)(uintptr_t)&g_tx_frame[0];
  IEEE802154_COMMAND = CMD_TX_START;

  for (;;) {
    vTaskDelay(100);
  }
}

extern char _bss_start[], _bss_end[], _stack_top[];

int main(void) {
  (void)xTaskCreate(ieee802154_tx_task, "h2_rf_tx", 256, NULL, 2, NULL);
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
