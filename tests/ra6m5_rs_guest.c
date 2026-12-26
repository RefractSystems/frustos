#include "FreeRTOS.h"
#include "task.h"

#include <stdint.h>

#define SCI0_BASE 0x40118000u
#define SCI0_SMR (*(volatile uint8_t *)(SCI0_BASE + 0x00u))
#define SCI0_BRR (*(volatile uint8_t *)(SCI0_BASE + 0x01u))
#define SCI0_SCR (*(volatile uint8_t *)(SCI0_BASE + 0x02u))
#define SCI0_TDR (*(volatile uint8_t *)(SCI0_BASE + 0x03u))

#define CANFD_BASE 0x400B0000u
#define CANFD_CFDC0CTR (*(volatile uint32_t *)(CANFD_BASE + 0x04u))
#define CANFD_CFDGCTR (*(volatile uint32_t *)(CANFD_BASE + 0x88u))
#define CANFD_CFDRFSTS0 (*(volatile uint32_t *)(CANFD_BASE + 0xE0u))
#define CANFD_RXF0_ID (*(volatile uint32_t *)(CANFD_BASE + 0x6000u))
#define CANFD_RXF0_DATA (*(volatile uint32_t *)(CANFD_BASE + 0x600Cu))

#define ETHERC0_BASE 0x40114100u
#define ETHERC0_ECMR (*(volatile uint32_t *)(ETHERC0_BASE + 0x00u))
#define ETHERC0_MPR (*(volatile uint32_t *)(ETHERC0_BASE + 0x58u))
#define ETHERC0_TX_BUF ((volatile uint32_t *)(ETHERC0_BASE + 0x200u))

#define SCB_CPACR (*(volatile uint32_t *)0xE000ED88u)

static void sci0_init(void) {
  SCI0_SCR = 0u;
  SCI0_SMR = 0u;
  SCI0_BRR = 25u;
  SCI0_SCR = 0x20u; /* TE = 1 */
}

static void console_puts(const char *str) {
  taskENTER_CRITICAL();
  while (*str) {
    SCI0_TDR = (uint8_t)*str++;
  }
  taskEXIT_CRITICAL();
}

static void relay_task(void *arg) {
  (void)arg;
  CANFD_CFDGCTR = 2u;
  CANFD_CFDC0CTR = 2u;
  ETHERC0_ECMR = 0x62u;

  while ((CANFD_CFDRFSTS0 & 1u) != 0u) {
    vTaskDelay(1);
  }

  uint32_t rx_id = CANFD_RXF0_ID & 0x7FFu;
  uint32_t rx_data = CANFD_RXF0_DATA;
  if (rx_id != 0x123u || rx_data != 0x47344644u) {
    console_puts("[ra6m5] CANFD0 RX: unexpected phantom frame! Dropping.\n");
    console_puts("RA6M5_CANFD_RX_BAD\n");
    for (;;) {
      vTaskDelay(100);
    }
  }
  console_puts("[ra6m5] CANFD0 RX: valid CAN-FD frame 0x47344644 -> forwarding to ETHERC0\n");
  console_puts("RA6M5_CANFD_RX_OK\n");

  /* Build 64-byte Ethernet frame in ETHERC0 TX buffer */
  ETHERC0_TX_BUF[0] = 0x03020102u;
  ETHERC0_TX_BUF[1] = 0x11020504u;
  ETHERC0_TX_BUF[2] = 0x55443322u;
  ETHERC0_TX_BUF[3] = 0xBBAAB588u;
  ETHERC0_TX_BUF[4] = 0x46364152u; /* "RA6F" */
  ETHERC0_TX_BUF[5] = rx_data;     /* "G4FD" */
  for (uint32_t i = 6u; i < 16u; i++) {
    ETHERC0_TX_BUF[i] = 0u;
  }
  ETHERC0_MPR = (64u << 16) | 1u;
  console_puts("[ra6m5] ETHERC0 -> RT1062: 64-byte Ethernet frame transmitted\n");
  console_puts("RA6M5_ETH_TX_OK\n");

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

  sci0_init();
  console_puts("[ra6m5] Booting CAN-FD -> Ethernet bridge (Renesas RA6M5)\n");
  console_puts("RA6M5_FRUSTOS_BOOT\n");

  (void)xTaskCreate(relay_task, "ra6_relay", 256, NULL, 2, NULL);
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
